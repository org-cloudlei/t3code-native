//! `WorkflowRunFeed.tsx`: one run as it went. Its head (title, state, Stop), the rail of steps
//! that took time or involved someone, and beside it what the picked step left: an agent's reply,
//! an answer, a pause to resume, a question to answer.

use super::parts::{self, Look, Size};
use super::runs::{ago, now_ms};
use super::{PageState, WorkflowsView};
use crate::environment::EnvId;
use crate::i18n::{t, t_ctx, t_text, t_with};
use crate::i18n::{t_jsx, t_jsx_ctx};
use crate::model::workflows::{
    self as model, Beat, FeedRow, Kind, Node, PaneTab, Question, QuickSteps, Reference, Run,
    RunStatus, StepStatus, Summary, ThreadTarget,
};
use crate::ui::dialog;
use crate::ui::widgets::{Typography, lucide, provider_logo};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

/// `@2xl/feed`: from this width the steps and what the picked one shows sit side by side.
pub(super) const WIDE: f32 = 672.;
/// An agent that wrote a page gets a few lines of it; the rest is a click away.
const SAID_SHOWN: usize = 320;

/// A question card's own state: the choice that asked for a reason, and an answer on its way.
#[derive(Clone, Default)]
pub(super) struct Card {
    reason_for: Option<String>,
    busy: bool,
}

/// What one run's feed holds while it is shown; it starts over with another run.
#[derive(Default)]
pub(super) struct FeedUi {
    run: Option<(EnvId, String)>,
    picked: Option<String>,
    busy: bool,
    /// Reasons typed per question (`AnswerDrafts`), kept while the steps load.
    reasons: HashMap<String, Entity<InputState>>,
    cards: HashMap<String, Card>,
    /// Agent steps whose whole reply shows.
    all: HashSet<String>,
    /// The rows a question is answered at, which picking does not mark.
    asking_keys: HashSet<String>,
    _reason_subscriptions: Vec<Subscription>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StepTone {
    Working,
    Input,
    Quiet,
    Done,
    Failed,
    Ended,
}

/// A time still counting is told to the second: its tenths would only flicker.
fn whole_seconds(ms: i64) -> i64 {
    (((ms as f64) / 1000.).round() as i64 * 1000).max(1000)
}

fn elapsed_of(beat: &Beat) -> i64 {
    if beat.running() {
        whole_seconds(beat.end_ms - beat.start_ms)
    } else {
        beat.end_ms - beat.start_ms
    }
}

fn queued_text(beat: &Beat) -> String {
    match beat.ahead {
        None | Some(0) => t_ctx("queued, next in line", "a workflow step waits for a free place"),
        Some(count) => t_with(
            "{count, plural, one {queued, {count} ahead} other {queued, {count} ahead}}",
            &[("count", &crate::i18n::number(count))],
        ),
    }
}

fn tabular() -> FontFeatures {
    FontFeatures(Arc::new(vec![("tnum".into(), 1)]))
}

fn text_width(text: &str, size: f32, window: &Window, cx: &App) -> f32 {
    let run = TextRun {
        len: text.len(),
        font: font(cx.theme().font_family.clone()),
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

/// A circle of radius `r` about `(x, y)` in `bounds`, as one closed path.
fn circle(builder: &mut PathBuilder, bounds: Bounds<Pixels>, x: f32, y: f32, r: f32) {
    let at = |x: f32, y: f32| point(bounds.origin.x + px(x), bounds.origin.y + px(y));
    builder.move_to(at(x - r, y));
    builder.arc_to(point(px(r), px(r)), px(0.), false, true, at(x + r, y));
    builder.arc_to(point(px(r), px(r)), px(0.), false, true, at(x - r, y));
    builder.close();
}

fn round_stroke(width: f32) -> PathBuilder {
    PathBuilder::stroke(px(width)).with_style(PathStyle::Stroke(StrokeOptions {
        line_width: width,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Default::default()
    }))
}

/// `StepMark`: a step's place on the rail, a ring filled while it works, ticked when it is done.
/// The web's ping and check draw hold still here.
fn step_mark(tone: StepTone, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let extra = crate::theme::extra(cx);
    let muted = theme.muted_foreground;
    let background = theme.background;
    let danger = theme.danger;
    let warning = extra.warning;
    let ring = match tone {
        StepTone::Working => parts::info(),
        StepTone::Input => warning,
        StepTone::Quiet | StepTone::Ended => muted.opacity(0.6),
        StepTone::Done => muted.opacity(0.45),
        StepTone::Failed => danger,
    };
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let at = |x: f32, y: f32| point(bounds.origin.x + px(x), bounds.origin.y + px(y));
            let mut fill = PathBuilder::fill();
            circle(&mut fill, bounds, 10., 10., 8.2);
            if let Ok(path) = fill.build() {
                window.paint_path(path, background);
            }
            let mut outline = PathBuilder::stroke(px(1.6));
            if tone == StepTone::Input {
                outline = outline.dash_array(&[px(2.6), px(2.2)]);
            }
            circle(&mut outline, bounds, 10., 10., 8.2);
            if let Ok(path) = outline.build() {
                window.paint_path(path, ring);
            }
            match tone {
                StepTone::Working | StepTone::Input | StepTone::Quiet => {
                    let mut dot = PathBuilder::fill();
                    circle(&mut dot, bounds, 10., 10., 3.4);
                    let color = match tone {
                        StepTone::Input => warning,
                        StepTone::Quiet => muted.opacity(0.6),
                        _ => parts::info(),
                    };
                    if let Ok(path) = dot.build() {
                        window.paint_path(path, color);
                    }
                }
                StepTone::Done => {
                    let mut check = round_stroke(1.8);
                    check.move_to(at(6.3, 10.3));
                    check.line_to(at(8.8, 12.7));
                    check.line_to(at(13.7, 7.7));
                    if let Ok(path) = check.build() {
                        window.paint_path(path, muted);
                    }
                }
                StepTone::Failed => {
                    let mut mark = round_stroke(1.8);
                    mark.move_to(at(10., 6.2));
                    mark.line_to(at(10., 10.8));
                    mark.move_to(at(10., 13.6));
                    mark.line_to(at(10., 13.7));
                    if let Ok(path) = mark.build() {
                        window.paint_path(path, danger);
                    }
                }
                StepTone::Ended => {
                    let mut dash = round_stroke(1.6);
                    dash.move_to(at(6.6, 10.));
                    dash.line_to(at(13.4, 10.));
                    if let Ok(path) = dash.build() {
                        window.paint_path(path, muted);
                    }
                }
            }
        },
    )
    .size(px(20.))
    .flex_none()
    .into_any_element()
}

/// A step of a fork: a small dot on the branch.
fn sub_mark(tone: StepTone, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let extra = crate::theme::extra(cx);
    let muted = theme.muted_foreground;
    let (border, fill) = match tone {
        StepTone::Done => (transparent_black(), muted.opacity(0.45)),
        StepTone::Failed => (theme.danger, theme.danger),
        StepTone::Input => (extra.warning, extra.warning),
        StepTone::Working => (parts::info(), parts::info()),
        _ => (muted.opacity(0.5), theme.background),
    };
    div()
        .size(px(20.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .size(px(10.))
                .rounded_full()
                .border_2()
                .border_color(border)
                .bg(fill),
        )
        .into_any_element()
}

/// The rail beside a row: from the row above to this mark, and on unless it is the last.
fn rail(first: bool, last: bool, cx: &App) -> Option<Div> {
    if first && last {
        return None;
    }
    let border = cx.theme().border;
    Some(
        div()
            .absolute()
            .left(px(9.))
            .w(px(2.))
            .bg(border)
            .map(|d| if first { d.top(px(16.)) } else { d.top_0() })
            .map(|d| {
                if last {
                    d.h(px(if first { 0. } else { 16. }))
                } else {
                    d.bottom_0()
                }
            }),
    )
}

/// `BranchOut`: a fork leaves the rail under its mark and runs to its first step's dot.
fn branch_out(cx: &App) -> AnyElement {
    let border = cx.theme().border;
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let at = |x: f32, y: f32| point(bounds.origin.x + px(x), bounds.origin.y + px(y));
            let mut path = PathBuilder::stroke(px(2.));
            path.move_to(at(1., 0.));
            path.line_to(at(1., 1.));
            path.curve_to(at(7., 7.), at(1., 7.));
            path.line_to(at(24., 7.));
            path.curve_to(at(30., 13.), at(30., 7.));
            path.line_to(at(30., 20.));
            if let Ok(path) = path.build() {
                window.paint_path(path, border);
            }
        },
    )
    .absolute()
    .left(px(9.))
    .top(px(26.))
    .w(px(32.))
    .h(px(20.))
    .into_any_element()
}

/// `BranchBack`: the last step of a fork rejoins the rail.
fn branch_back(cx: &App) -> [AnyElement; 2] {
    let border = cx.theme().border;
    [
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let at = |x: f32, y: f32| point(bounds.origin.x + px(x), bounds.origin.y + px(y));
                let mut path = PathBuilder::stroke(px(2.));
                path.move_to(at(30., 0.));
                path.curve_to(at(24., 7.), at(30., 7.));
                path.line_to(at(7., 7.));
                path.curve_to(at(1., 13.), at(1., 7.));
                path.line_to(at(1., 14.));
                if let Ok(path) = path.build() {
                    window.paint_path(path, border);
                }
            },
        )
        .absolute()
        .left(px(-16.))
        .top(px(14.))
        .w(px(32.))
        .h(px(14.))
        .into_any_element(),
        div()
            .absolute()
            .left(px(-16.))
            .top(px(28.))
            .bottom_0()
            .w(px(2.))
            .bg(border)
            .into_any_element(),
    ]
}

/// The dashed rail past the last step of a run still under way: it never draws what comes next.
fn rail_goes_on(cx: &App) -> AnyElement {
    let border = cx.theme().border;
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let at = |x: f32, y: f32| point(bounds.origin.x + px(x), bounds.origin.y + px(y));
            let mut path = PathBuilder::stroke(px(2.)).dash_array(&[px(4.), px(4.)]);
            path.move_to(at(10., 0.));
            path.line_to(at(10., 20.));
            if let Ok(path) = path.build() {
                window.paint_path(path, border);
            }
        },
    )
    .w(px(20.))
    .h(px(20.))
    .into_any_element()
}

/// One line of the run (`TimelineRow`).
struct RowSpec {
    tone: StepTone,
    lead: Option<AnyElement>,
    name: String,
    note: Option<String>,
    verb: Option<(String, Option<Hsla>)>,
    aside: Option<String>,
    aside_failed: bool,
    duration: Option<String>,
    selected: bool,
    current: bool,
    sub: bool,
}

/// `FeedCard`'s heading: a mark, the name, a quiet line under it and an action at the end.
fn card_head(
    mark: Option<AnyElement>,
    name: impl IntoElement,
    sub: Option<AnyElement>,
    action: Option<AnyElement>,
    cx: &App,
) -> Div {
    v_flex()
        .min_w_0()
        .child(
            h_flex()
                .min_w_0()
                .gap_2()
                .children(mark.map(|mark| {
                    div()
                        .h(px(24.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(mark)
                }))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .tw(16., 24.)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(name),
                )
                .children(action.map(|action| h_flex().flex_none().gap_2().child(action))),
        )
        .children(sub.map(|sub| {
            div()
                .mt(px(2.))
                .tw_xs()
                .text_color(cx.theme().muted_foreground)
                .child(sub)
        }))
}

fn text_sub(text: impl Into<SharedString>) -> Option<AnyElement> {
    let text: SharedString = text.into();
    (!text.is_empty()).then(|| div().child(text).into_any_element())
}

/// `Facts`: what a step left behind, as names and values in two columns.
fn facts(facts: &[(String, String)], window: &Window, cx: &App) -> Option<AnyElement> {
    if facts.is_empty() {
        return None;
    }
    let theme = cx.theme();
    let label_width = facts
        .iter()
        .map(|(label, _)| text_width(label, 14., window, cx))
        .fold(0., f32::max)
        .ceil();
    Some(
        v_flex()
            .mt_3()
            .gap(px(6.))
            .tw_sm()
            .children(facts.iter().map(|(label, value)| {
                h_flex()
                    .items_start()
                    .gap_4()
                    .child(
                        div()
                            .flex_shrink_0()
                            .max_w(relative(0.5))
                            .w(px(label_width))
                            .truncate()
                            .text_color(theme.muted_foreground)
                            .child(label.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .whitespace_normal()
                            .child(value.clone()),
                    )
            }))
            .into_any_element(),
    )
}

/// `ResultLines`: a sentence per line, or the fields as facts.
fn result_lines(lines: &[model::Line], window: &Window, cx: &App) -> Option<AnyElement> {
    if lines.is_empty() {
        return None;
    }
    if lines.iter().all(|line| line.label.is_none()) {
        return Some(
            v_flex()
                .mt_3()
                .gap_1()
                .tw_sm()
                .children(
                    lines
                        .iter()
                        .map(|line| div().whitespace_normal().child(line.value.clone())),
                )
                .into_any_element(),
        );
    }
    let pairs: Vec<(String, String)> = lines
        .iter()
        .map(|line| (line.label.clone().unwrap_or_default(), line.value.clone()))
        .collect();
    facts(&pairs, window, cx)
}

fn markdown(id: String, text: &str) -> AnyElement {
    div()
        .tw_sm()
        .child(crate::ui::markdown::markdown(id, text))
        .into_any_element()
}

/// The pieces of one feed, worked out once a render.
struct Ctx<'a> {
    env: &'a EnvId,
    page: &'a PageState,
    node: &'a Node,
    now: i64,
    session: Option<String>,
    shown_tab: Option<&'a PaneTab>,
    can_operate: bool,
    wide: bool,
}

impl WorkflowsView {
    /// `useWorkflowThreadOpen`: whether this client can open an agent's thread on `thread_env`
    /// (a server environment id, `None` for the run's own), and the environment's label.
    pub(super) fn thread_open(
        &self,
        run_env: &EnvId,
        thread_env: Option<&str>,
        cx: &App,
    ) -> (Option<EnvId>, Option<String>) {
        let Some(id) = thread_env else {
            let label = self.stores.environment_view(run_env, cx).map(|v| v.label);
            return (Some(run_env.clone()), label);
        };
        let env = EnvId::new(&super::env_key(&self.stores, id, cx));
        if &env == run_env {
            return (
                Some(env),
                self.stores.environment_view(run_env, cx).map(|v| v.label),
            );
        }
        // Linked environments are read through the run's server on the web; here only a saved
        // one opens.
        match self.stores.environment_view(&env, cx) {
            Some(view) => (Some(env), Some(view.label)),
            None => (None, None),
        }
    }

    fn thread_shell<'a>(
        &self,
        thread: &ThreadTarget,
        cx: &'a App,
    ) -> Option<&'a crate::model::ThreadShell> {
        self.stores.shell.read(cx).shell.thread(&thread.thread_id)
    }

    /// The agent's provider, as its thread's model selection names it.
    fn provider_driver(
        &self,
        env: &EnvId,
        shell: Option<&crate::model::ThreadShell>,
        cx: &App,
    ) -> Option<String> {
        let instance = shell?
            .model_selection
            .as_ref()?
            .get("instanceId")?
            .as_str()?
            .to_owned();
        let config = self
            .stores
            .environments
            .read(cx)
            .configs
            .get(env)
            .cloned()?;
        config
            .read(cx)
            .config
            .provider(&instance)
            .map(|p| p.driver.clone())
    }

    fn open_thread(&self, page: &PageState, run_id: &str, thread: &ThreadTarget, cx: &mut App) {
        let tab = PaneTab::Thread {
            thread: thread.thread_id.clone(),
            env: thread.environment_id.clone(),
        };
        self.toggle_pane(page, run_id, tab, cx);
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_feed(
        &mut self,
        page: &PageState,
        env: &EnvId,
        node: &Node,
        parent: Option<Run>,
        shown_tab: Option<PaneTab>,
        workflows: &[Summary],
        md: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let _ = workflows;
        let run = &node.run;
        let key = (env.clone(), run.run_id.clone());
        if self.feed.run.as_ref() != Some(&key) {
            self.feed = FeedUi {
                run: Some(key),
                ..FeedUi::default()
            };
        }
        let live = !run.ended();
        self.ensure_tick(live, cx);
        self.ensure_detail(env, &run.run_id, cx);
        self.ensure_session(env, cx);
        let clock = now_ms();
        // An ended run's last step can still read as running for a moment; it ran until it ended.
        let now = match &run.ended_at {
            None => clock,
            Some(at) => model::ms(at).unwrap_or(clock),
        };
        let session = self.session(env);
        let slot = self.detail(env, &run.run_id);
        let detail = slot.and_then(|s| s.detail.clone());
        let error = slot.and_then(|s| s.error.clone());
        let ctx = Ctx {
            env,
            page,
            node,
            now,
            session: session.id.clone(),
            shown_tab: shown_tab.as_ref(),
            can_operate: session.may("orchestration:operate"),
            wide: self.feed_width.get() >= WIDE,
        };
        let theme = cx.theme().clone();
        let ended = run.ended();
        let started = model::ms(&run.started_at).unwrap_or(now);
        let ran_ms = match run.ended_at.as_deref().and_then(model::ms) {
            Some(end) => end - started,
            None => whole_seconds(now - started),
        };
        let references: Vec<Reference> = detail
            .as_ref()
            .map(|d| d.references.clone())
            .unwrap_or_default();
        let children: Vec<&Run> = node.children.iter().map(|c| &c.run).collect();
        let feed: Option<Vec<FeedRow>> = detail
            .as_ref()
            .map(|d| model::build_feed(model::build_timeline(run, &d.steps, &children, now)));
        let steps_done = detail
            .as_ref()
            .is_some_and(|d| d.steps.iter().any(|s| s.status == StepStatus::Completed));
        let beats: Vec<&Beat> = feed.as_deref().map(model::beats_of).unwrap_or_default();
        // A question is told where it was asked. One whose step is not in the list yet still shows.
        let question_of = |beat: &Beat| -> Option<&Question> {
            (beat.kind == Kind::Ask && beat.running())
                .then(|| node.questions.iter().find(|q| q.name == beat.name))
                .flatten()
        };
        let loose: Vec<&Question> = node
            .questions
            .iter()
            .filter(|q| {
                !beats
                    .iter()
                    .any(|b| question_of(b).is_some_and(|asked| asked.name == q.name))
            })
            .collect();
        self.feed.asking_keys = beats
            .iter()
            .filter(|b| question_of(b).is_some())
            .map(|b| format!("step:{}", b.name))
            .collect();
        let paused_at: Option<&Beat> = feed
            .as_deref()
            .and_then(|f| model::paused_beat(f, run.status));
        let paused_apart = run.status == RunStatus::Paused && paused_at.is_none();
        let mut keys: HashSet<String> = HashSet::new();
        for row in feed.iter().flatten() {
            if let FeedRow::Quick(quick) = row {
                keys.insert(quick.key());
            }
        }
        keys.extend(beats.iter().map(|b| format!("step:{}", b.name)));
        keys.extend(loose.iter().map(|q| format!("question:{}", q.name)));
        if paused_apart {
            keys.insert("pause".into());
        }
        if ended {
            keys.insert("end".into());
        }
        let result_lines_all = model::result_lines(&run.result);
        // A finished run opens on what it came to: its result when that says more than the last
        // answer, else the last agent's reply.
        let answered = beats
            .iter()
            .rfind(|b| b.kind == Kind::Ask && b.status == StepStatus::Completed)
            .and_then(|b| model::answer(&b.result));
        let result_says_more = !result_lines_all.is_empty()
            && !(result_lines_all.len() == 1
                && answered
                    .as_ref()
                    .is_some_and(|a| result_lines_all[0].value == a.choice));
        let latest = |found: Vec<&Beat>| -> Option<String> {
            let mut best: Option<&Beat> = None;
            for beat in found {
                if best.is_none_or(|b| beat.end_ms >= b.end_ms) {
                    best = Some(beat);
                }
            }
            best.map(|b| b.name.clone())
        };
        let last_agent = latest(
            beats
                .iter()
                .copied()
                .filter(|b| b.kind == Kind::Agent && b.status == StepStatus::Completed)
                .collect(),
        );
        let finished_focus = match (
            &last_agent,
            run.status == RunStatus::Completed && !result_says_more,
        ) {
            (Some(name), true) => format!("step:{name}"),
            _ => "end".into(),
        };
        let picked = self.feed.picked.clone().filter(|p| keys.contains(p));
        let question_names: Vec<&str> = node.questions.iter().map(|q| q.name.as_str()).collect();
        let focus: Option<String> = picked.clone().or_else(|| {
            let feed = feed.as_ref()?;
            if ended {
                Some(finished_focus.clone())
            } else {
                model::flow_focus(feed, run.status, ended, &question_names)
            }
        });
        let end_word = t_ctx(
            match run.status {
                RunStatus::Completed => "Finished",
                RunStatus::Stopped => "Stopped",
                RunStatus::Skipped => "Skipped",
                _ => "Cancelled",
            },
            "how a workflow run ended",
        );
        // A question is answered where it was asked, so beside it is what led up to it.
        let asking = focus.as_ref().is_some_and(|focus| {
            focus.starts_with("question:")
                || beats.iter().any(|b| {
                    format!("step:{}", b.name) == *focus
                        && (question_of(b).is_some() || (b.kind == Kind::Ask && b.running()))
                })
        });
        let before: Option<String> = asking
            .then(|| {
                latest(
                    beats
                        .iter()
                        .copied()
                        .filter(|b| b.kind == Kind::Agent && !b.running())
                        .collect(),
                )
                .or_else(|| {
                    beats
                        .iter()
                        .rfind(|b| {
                            !b.running()
                                && !matches!(
                                    b.kind,
                                    Kind::Ask | Kind::Sleep | Kind::Wait | Kind::Queue
                                )
                        })
                        .map(|b| b.name.clone())
                })
            })
            .flatten();
        let shown_key: Option<String> = if asking {
            before.map(|name| format!("step:{name}"))
        } else {
            focus.clone()
        };
        let shown_beat: Option<&Beat> = beats
            .iter()
            .copied()
            .find(|b| Some(format!("step:{}", b.name)) == shown_key);
        let shown_quick: Option<&QuickSteps> = feed.iter().flatten().find_map(|row| match row {
            FeedRow::Quick(quick) if Some(quick.key()) == shown_key => Some(quick),
            _ => None,
        });

        // The head.
        let page_for = page.clone();
        let back = (!md).then(|| {
            let page = page_for.clone();
            parts::button(
                "workflows-feed-back",
                Some(lucide(Lucide::ArrowLeft)),
                t_jsx_ctx("Runs", "noun, the list of workflow runs"),
                Look::Ghost,
                Size::Sm,
                true,
                cx,
            )
            .ml(px(-10.))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.select(
                    super::Search {
                        ..this.pinned(&page)
                    },
                    cx,
                )
            }))
        });
        let part_of = parent.map(|parent| {
            let page = page_for.clone();
            let foreground = theme.foreground;
            div()
                .id("workflows-feed-parent")
                .tw_xs()
                .text_color(theme.muted_foreground)
                .underline()
                .cursor_pointer()
                .hover(move |s| s.text_color(foreground))
                .child(t_text("Part of {1}", &[&parent.title], None))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.select(
                        super::Search {
                            run: Some(parent.run_id.clone()),
                            ..this.pinned(&page)
                        },
                        cx,
                    )
                }))
        });
        let stop = (!ended).then(|| {
            let env = env.clone();
            let (run_id, title) = (run.run_id.clone(), run.title.clone());
            let enabled = !self.feed.busy && ctx.can_operate;
            let (muted, danger) = (theme.muted_foreground, theme.danger);
            // `SquareIcon size-2.5 fill-current`: a filled square in the button's ink.
            let square = div()
                .id("workflows-stop-square")
                .size(px(10.))
                .mx(px(-2.))
                .flex_none()
                .rounded(px(2.))
                .bg(muted)
                .when(enabled, |d| {
                    d.group_hover("workflows-stop", move |s| s.bg(danger))
                });
            parts::button(
                "workflows-stop",
                None,
                "",
                Look::GhostDestructive,
                Size::Xs,
                enabled,
                cx,
            )
            .group("workflows-stop")
            .child(square)
            .child(t("Stop"))
            .tooltip(crate::ui::widgets::tip(t("Cancel run")))
            .when(enabled, |b| {
                b.on_click(cx.listener(move |this, _, window, cx| {
                    this.cancel_run(&env, &run_id, &title, window, cx)
                }))
            })
        });
        let mut meta = h_flex()
            .flex_wrap()
            .gap_x(px(6.))
            .tw_xs()
            .text_color(theme.muted_foreground)
            .child(parts::chip(&run.workflow, cx))
            .child(run.workflow.clone())
            .child("·")
            .child(t_text("started {1}", &[&ago(&run.started_at, clock)], None));
        if run.status != RunStatus::Paused {
            meta = meta.child("·").child(if ended {
                t_with("took {duration}", &[("duration", &model::format_duration(ran_ms))])
            } else {
                t_with("{duration} so far", &[("duration", &model::format_duration(ran_ms))])
            });
        }
        if run.retired {
            meta = meta.child("·").child(t_jsx("its version is no longer registered"));
        }
        let chips = (!references.is_empty()).then(|| {
            h_flex()
                .flex_wrap()
                .gap(px(6.))
                .pt(px(6.))
                .children(references.iter().enumerate().map(|(index, reference)| {
                    let small = !reference.title.is_empty() && run.title.contains(&reference.title);
                    self.reference_chip_for(&ctx, reference, small, format!("head-{index}"), cx)
                }))
        });
        let head = v_flex()
            .gap_1()
            .children(back)
            .children(part_of)
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .tw_base()
                            .font_weight(FontWeight::SEMIBOLD)
                            .whitespace_normal()
                            .child(run.title.clone()),
                    )
                    .child(parts::state_word(node, cx))
                    .children(stop),
            )
            .child(meta)
            .children(chips);

        let pause_card = |this: &mut Self,
                          name: Option<&str>,
                          attempts: u32,
                          reason: Option<&str>,
                          cx: &mut Context<Self>| {
            this.pause_card(&ctx, name, attempts, reason, steps_done, cx)
        };
        let body: AnyElement = if error.is_some()
            || feed.is_none()
            || feed.as_ref().is_some_and(|f| {
                f.is_empty() && run.status == RunStatus::Paused && loose.is_empty()
            }) {
            let mut column = v_flex();
            if let Some(error) = &error {
                column = column.child(
                    div()
                        .mt_4()
                        .tw_xs()
                        .text_color(theme.danger)
                        .child(error.clone()),
                );
            } else if feed.is_none() {
                column = column.child(
                    div()
                        .mt_4()
                        .tw_xs()
                        .text_color(theme.muted_foreground)
                        .child(t_jsx("Loading steps…")),
                );
            }
            // A question the run already asks is answerable without its step history.
            if run.status == RunStatus::Paused {
                let card = pause_card(self, None, run.pauses, run.detail.as_deref(), cx);
                column = column.child(
                    div()
                        .mt_4()
                        .border_t_1()
                        .border_color(theme.border)
                        .pt_4()
                        .child(div().max_w(px(672.)).child(card)),
                );
            }
            for question in &node.questions {
                let card = self.question_card(&ctx, question, false, cx);
                column = column.child(div().mt_4().child(card));
            }
            column.into_any_element()
        } else {
            let rows = feed.as_deref().unwrap_or_default();
            let marked = picked.clone();
            let timeline = self.timeline(
                &ctx,
                rows,
                &loose,
                paused_apart,
                ended.then_some(end_word.as_str()),
                marked.as_deref(),
                shown_key.as_deref(),
                cx,
            );
            let panel: AnyElement = if let Some(beat) = shown_beat {
                let mut card = v_flex();
                if paused_at.is_some_and(|p| std::ptr::eq(p, beat)) {
                    // The step's own card stays, so its transcript can be read before resuming.
                    let pause = pause_card(
                        self,
                        Some(&beat.name),
                        beat.attempts,
                        beat.detail.as_deref().or(run.detail.as_deref()),
                        cx,
                    );
                    card = card.gap_3().child(pause);
                }
                card = card.child(self.beat_card(&ctx, beat, window, cx));
                // With one reference, the head already says it.
                let touched: Vec<&Reference> = if references.len() > 1 {
                    model::step_references(&references, &beat.name)
                } else {
                    Vec::new()
                };
                if !touched.is_empty() {
                    card = card.child(h_flex().mt_4().flex_wrap().gap(px(6.)).children(
                        touched.iter().enumerate().map(|(index, r)| {
                            self.reference_chip_for(&ctx, r, true, format!("step-{index}"), cx)
                        }),
                    ));
                }
                card.into_any_element()
            } else if let Some(quick) = shown_quick {
                v_flex()
                    .gap(px(6.))
                    .tw_sm()
                    .children(quick.steps.iter().map(|step| {
                        v_flex()
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(step.name.clone()),
                            )
                            .children(result_lines(&model::result_lines(&step.result), window, cx))
                    }))
                    .into_any_element()
            } else if asking {
                div().into_any_element()
            } else if focus.as_deref() == Some("pause") {
                pause_card(self, None, run.pauses, run.detail.as_deref(), cx)
            } else if focus.as_deref() == Some("end") {
                let done = run.status == RunStatus::Completed;
                let extra = crate::theme::extra(cx);
                v_flex()
                    .child(card_head(
                        done.then(|| {
                            lucide(Lucide::Check)
                                .size(px(14.))
                                .text_color(extra.success_foreground)
                                .into_any_element()
                        }),
                        end_word.clone(),
                        text_sub(ago(
                            run.ended_at.as_deref().unwrap_or(&run.updated_at),
                            clock,
                        )),
                        None,
                        cx,
                    ))
                    .when(
                        !done && run.detail.as_deref().is_some_and(|d| !d.is_empty()),
                        |d| {
                            d.child(
                                div()
                                    .mt_3()
                                    .tw_sm()
                                    .whitespace_normal()
                                    .child(run.detail.clone().unwrap_or_default()),
                            )
                        },
                    )
                    .children(result_lines(&result_lines_all, window, cx))
                    .into_any_element()
            } else {
                div()
                    .tw_xs()
                    .text_color(theme.muted_foreground)
                    .child(t_jsx("Nothing yet."))
                    .into_any_element()
            };
            let panel = div()
                .min_w_0()
                .flex_1()
                .map(|d| {
                    if ctx.wide {
                        d.self_stretch()
                            .border_l_1()
                            .border_color(theme.border)
                            .pl_6()
                            .pt_1()
                    } else {
                        d.border_t_1().border_color(theme.border).pt_4()
                    }
                })
                .child(panel);
            let layout = if ctx.wide {
                h_flex().items_start()
            } else {
                v_flex()
            };
            layout
                .mt_4()
                .gap_4()
                .child(
                    div()
                        .flex_none()
                        .map(|d| if ctx.wide { d.w(px(384.)) } else { d.w_full() })
                        .child(timeline),
                )
                .child(panel)
                .into_any_element()
        };
        v_flex()
            .w_full()
            .max_w(px(1024.))
            .mx_auto()
            .min_w_0()
            .px_5()
            .pt_5()
            .pb_10()
            .child(head)
            .child(body)
            .into_any_element()
    }

    fn reference_chip_for(
        &self,
        ctx: &Ctx,
        reference: &Reference,
        small: bool,
        id: String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = matches!(ctx.shown_tab, Some(PaneTab::Reference { kind, key }) if *kind == reference.kind && *key == reference.key);
        let (page, run_id, owned) = (
            ctx.page.clone(),
            ctx.node.run.run_id.clone(),
            reference.clone(),
        );
        parts::reference_chip(
            SharedString::from(format!("workflows-ref-{id}")),
            reference,
            small,
            open,
            cx,
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            this.toggle_pane(
                &page,
                &run_id,
                PaneTab::Reference {
                    kind: owned.kind.clone(),
                    key: owned.key.clone(),
                },
                cx,
            )
        }))
        .into_any_element()
    }

    /// `cancelRun`: asks first, since its agents stop and the run cannot be resumed.
    fn cancel_run(
        &mut self,
        env: &EnvId,
        run_id: &str,
        title: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.feed.busy {
            return;
        }
        let view = cx.entity().downgrade();
        let (env, run_id) = (env.clone(), run_id.to_owned());
        crate::ui::pull_request::parts::open_confirm(
            dialog::Confirm {
                title: t_with(
                    "Cancel {title}? Its agents stop and the run cannot be resumed.",
                    &[("title", title)],
                )
                .into(),
                description: None,
                destructive: true,
                on_confirm: Rc::new(move |_, cx| {
                    let (env, run_id) = (env.clone(), run_id.clone());
                    let _ = view.update(cx, |this, cx| {
                        this.feed.busy = true;
                        this.command(
                            &env,
                            "workflows.cancel",
                            json!({"runId": run_id}),
                            t("Could not cancel the run"),
                            |this, _, _| {
                                this.feed.busy = false;
                            },
                            cx,
                        );
                    });
                }),
            },
            window,
            cx,
        );
    }

    fn resume_run(&mut self, env: &EnvId, run_id: &str, cx: &mut Context<Self>) {
        if self.feed.busy {
            return;
        }
        self.feed.busy = true;
        self.command(
            env,
            "workflows.resume",
            json!({"runId": run_id}),
            t("Could not resume the run"),
            |this, _, _| {
                this.feed.busy = false;
            },
            cx,
        );
        cx.notify();
    }

    /// `WorkflowPauseCard`: why the run paused, when it goes on, and Resume.
    fn pause_card(
        &mut self,
        ctx: &Ctx,
        name: Option<&str>,
        attempts: u32,
        reason: Option<&str>,
        kept: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let run = &ctx.node.run;
        let resumes = run.resumes_at.as_deref().and_then(model::ms);
        let next = if run.retired {
            t("cannot go on until its workflow version is registered again")
        } else {
            match resumes {
                None => t("waits for you to resume it"),
                Some(at) if at > ctx.now => t_with(
                    "tries again by itself in {duration}",
                    &[("duration", &model::format_duration(at - ctx.now))],
                ),
                Some(_) => t("about to try again by itself"),
            }
        };
        let sub = format!(
            "{}{} · {next}",
            if attempts > 0 {
                format!("{} · ", model::nth_try(attempts))
            } else {
                String::new()
            },
            ago(&run.updated_at, now_ms()),
        );
        let enabled = !self.feed.busy && ctx.can_operate && !run.retired;
        let (env, run_id) = (ctx.env.clone(), run.run_id.clone());
        let resume = parts::button(
            SharedString::from(format!("workflows-resume-{}", name.unwrap_or(""))),
            None,
            t_jsx("Resume"),
            Look::Default,
            Size::Compact,
            enabled,
            cx,
        )
        .when(enabled, |b| {
            b.on_click(cx.listener(move |this, _, _, cx| this.resume_run(&env, &run_id, cx)))
        });
        v_flex()
            .child(card_head(
                Some(
                    lucide(Lucide::CircleAlert)
                        .size(px(14.))
                        .text_color(theme.danger)
                        .into_any_element(),
                ),
                match name {
                    None => t_ctx("Paused", "a workflow run is paused"),
                    Some(step) => t_with("Paused at {step}", &[("step", step)]),
                },
                text_sub(sub),
                Some(resume.into_any_element()),
                cx,
            ))
            .when_some(reason.filter(|r| !r.is_empty()), |d, reason| {
                d.child(
                    div()
                        .mt_3()
                        .tw_sm()
                        .whitespace_normal()
                        .child(reason.to_owned()),
                )
            })
            .when(kept, |d| {
                d.child(
                    div()
                        .mt_2()
                        .tw_xs()
                        .text_color(theme.muted_foreground)
                        .child(t_jsx("Only the failed step runs again; what finished before it is kept.")),
                )
            })
            .into_any_element()
    }

    /// The reason field of a question, made when "Add a reason" or a choice that needs one opens it.
    fn open_reason(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        if let Some(input) = self.feed.reasons.get(key) {
            return input.clone();
        }
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t("Why, in a sentence. It goes with whichever answer you pick."))
        });
        self.feed._reason_subscriptions.push(cx.subscribe(
            &input,
            |_, _, event: &InputEvent, cx| {
                if let InputEvent::Change = event {
                    cx.notify();
                }
            },
        ));
        input.update(cx, |state, cx| state.focus(window, cx));
        self.feed.reasons.insert(key.to_owned(), input.clone());
        input
    }

    fn choose(
        &mut self,
        env: &EnvId,
        question: &Question,
        key: &str,
        choice: &model::Choice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let card = self.feed.cards.entry(key.to_owned()).or_default();
        if card.busy {
            return;
        }
        let given = self
            .feed
            .reasons
            .get(key)
            .map(|input| input.read(cx).value().trim().to_owned())
            .unwrap_or_default();
        // The server refuses it without a reason, so the field opens and says so instead.
        if choice.require_reason && given.is_empty() {
            self.feed
                .cards
                .entry(key.to_owned())
                .or_default()
                .reason_for = Some(choice.value.clone());
            self.open_reason(key, window, cx);
            cx.notify();
            return;
        }
        self.feed.cards.entry(key.to_owned()).or_default().busy = true;
        let mut input =
            json!({"runId": question.run_id, "name": question.name, "choice": choice.value});
        if !given.is_empty() {
            input["reason"] = json!(given);
        }
        let key = key.to_owned();
        self.command(
            env,
            "workflows.answer",
            input,
            t("Could not answer the question"),
            move |this, _, _| {
                if let Some(card) = this.feed.cards.get_mut(&key) {
                    card.busy = false;
                }
            },
            cx,
        );
        cx.notify();
    }

    /// `WorkflowQuestionCard`: the question, its choices, a reason, and the agent to ask first.
    fn question_card(
        &mut self,
        ctx: &Ctx,
        question: &Question,
        inline: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let extra = crate::theme::extra(cx);
        let view = model::read_question(question);
        let key = format!(
            "{}:{}:{}",
            question.run_id, question.name, question.asked_at
        );
        let card = self.feed.cards.get(&key).cloned().unwrap_or_default();
        let reason = self.feed.reasons.get(&key).cloned();
        let reachable = question.thread.as_ref().is_some_and(|thread| {
            self.thread_open(ctx.env, thread.environment_id.as_deref(), cx)
                .0
                .is_some()
        });
        let enabled = !card.busy && ctx.can_operate;
        let id = |part: &str| SharedString::from(format!("workflows-q-{}-{part}", question.name));
        let mut column = v_flex()
            .min_w_0()
            .rounded(px(12.))
            .border_1()
            .border_color(extra.warning.opacity(0.3))
            .bg(theme
                .background
                .blend(
                    extra
                        .warning
                        .opacity(if theme.is_dark() { 0.16 } else { 0.08 }),
                ))
            .px_3()
            .py(px(10.));
        if !inline {
            column = column.child(
                h_flex()
                    .gap_2()
                    .tw_xs()
                    .text_color(theme.muted_foreground)
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(extra.warning_foreground)
                            .child(t_jsx_ctx("Needs you", "the workflow run waits on a person")),
                    )
                    .child(t_text(
                        "asked {1} · the run waits for you",
                        &[&ago(&question.asked_at, ctx.now.max(now_ms()))],
                        None,
                    )),
            );
        }
        column = column.child(
            div()
                .when(!inline, |d| d.mt_1())
                .tw_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .whitespace_normal()
                .child(view.title.clone()),
        );
        if let Some(body) = &view.body {
            column = column.child(
                div()
                    .mt_1()
                    .child(markdown(format!("workflow-question-{key}"), body)),
            );
        }
        if !view.links.is_empty() {
            column = column.child(h_flex().mt_2().flex_wrap().gap_2().children(
                view.links.iter().enumerate().map(|(index, link)| {
                    let url = link.url.clone();
                    parts::button(
                        id(&format!("link-{index}")),
                        None,
                        link.label.clone(),
                        Look::Outline,
                        Size::Sm,
                        true,
                        cx,
                    )
                    .child(
                        lucide(Lucide::ExternalLink)
                            .size(px(16.))
                            .mx(px(-2.))
                            .text_color(theme.muted_foreground),
                    )
                    .on_click(move |_, _, cx| cx.open_url(&url))
                }),
            ));
        }
        let env = ctx.env.clone();
        column = column.child(
            h_flex()
                .mt(px(10.))
                .flex_wrap()
                .items_start()
                .gap_2()
                .children(view.choices.iter().enumerate().map(|(index, choice)| {
                    let (env, question, key, owned) =
                        (env.clone(), question.clone(), key.clone(), choice.clone());
                    v_flex()
                        .items_start()
                        .gap_1()
                        .child(
                            parts::button(
                                id(&format!("choice-{index}")),
                                None,
                                choice.value.clone(),
                                if index == 0 {
                                    Look::Default
                                } else {
                                    Look::Outline
                                },
                                Size::Sm,
                                enabled,
                                cx,
                            )
                            .when(enabled, |b| {
                                b.on_click(cx.listener(move |this, _, window, cx| {
                                    this.choose(&env, &question, &key, &owned, window, cx)
                                }))
                            }),
                        )
                        .children(choice.description.clone().map(|description| {
                            div()
                                .max_w(px(240.))
                                .tw_xs()
                                .text_color(theme.muted_foreground)
                                .child(description)
                        }))
                })),
        );
        let ask_agent = question.thread.clone().filter(|_| reachable);
        if reason.is_none() || ask_agent.is_some() {
            let foreground = theme.foreground;
            let mut actions = h_flex()
                .mt_2()
                .flex_wrap()
                .gap_x_4()
                .gap_y_1()
                .tw_xs()
                .text_color(theme.muted_foreground);
            if reason.is_none() {
                let key = key.clone();
                actions = actions.child(
                    div()
                        .id(id("add-reason"))
                        .when(!card.busy, |d| {
                            d.cursor_pointer().hover(move |s| s.text_color(foreground))
                        })
                        .child(t_jsx("Add a reason"))
                        .when(!card.busy, |d| {
                            d.on_click(cx.listener(move |this, _, window, cx| {
                                this.open_reason(&key, window, cx);
                                cx.notify();
                            }))
                        }),
                );
            }
            if let Some(thread) = ask_agent {
                let (page, run_id) = (ctx.page.clone(), question.run_id.clone());
                actions = actions.child(
                    div()
                        .id(id("ask-agent"))
                        .cursor_pointer()
                        .hover(move |s| s.text_color(foreground))
                        .child(t_jsx("Ask the agent first"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_thread(&page, &run_id, &thread, cx)
                        })),
                );
            }
            column = column.child(actions);
        }
        if let Some(input) = reason {
            let empty = input.read(cx).value().trim().is_empty();
            column = column.child(
                v_flex()
                    .mt_2()
                    .child(reason_input(&input, enabled, cx))
                    .children(card.reason_for.clone().filter(|_| empty).map(|choice| {
                        div()
                            .mt_1()
                            .tw_xs()
                            .text_color(theme.muted_foreground)
                            .child(t_text("{1} needs a reason.", &[&choice], None))
                    })),
            );
        }
        column.into_any_element()
    }

    /// `WorkflowTimeline`: one line per step that took time or involved someone; steps that ran
    /// at once hang off a branch.
    #[allow(clippy::too_many_arguments)]
    fn timeline(
        &mut self,
        ctx: &Ctx,
        rows: &[FeedRow],
        loose: &[&Question],
        paused: bool,
        end: Option<&str>,
        focus: Option<&str>,
        current: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let node = ctx.node;
        let completed = node.run.status == RunStatus::Completed;
        let mut items: Vec<(AnyElement, bool)> = Vec::new();
        let question_of = |beat: &Beat| {
            (beat.kind == Kind::Ask && beat.running())
                .then(|| node.questions.iter().find(|q| q.name == beat.name).cloned())
                .flatten()
        };
        for row in rows {
            match row {
                FeedRow::Quick(quick) => {
                    let key = quick.key();
                    let names: Vec<&str> = quick.steps.iter().map(|s| s.name.as_str()).collect();
                    let name = if names.len() <= 2 {
                        names.join(" · ")
                    } else {
                        t_with(
                            "{names} and {count} more",
                            &[("names", &names[..2].join(" · ")), ("count", &crate::i18n::number(names.len() - 2))],
                        )
                    };
                    let spec = RowSpec {
                        tone: StepTone::Done,
                        lead: None,
                        name,
                        note: None,
                        verb: None,
                        aside: None,
                        aside_failed: false,
                        duration: Some(model::step_time((quick.end_ms - quick.start_ms).max(0))),
                        selected: focus == Some(key.as_str()),
                        current: current == Some(key.as_str()),
                        sub: false,
                    };
                    items.push((self.timeline_row(&key, spec, ctx.wide, cx), false));
                }
                FeedRow::Together(beats) => {
                    let running = beats.iter().filter(|b| b.running()).count();
                    let working = beats.iter().any(|b| b.running() && !b.kind.idles());
                    let failed = beats.iter().any(|b| b.status == StepStatus::Failed);
                    let asks = beats
                        .iter()
                        .any(|b| b.running() && node.questions.iter().any(|q| q.name == b.name));
                    let start = beats.iter().map(|b| b.start_ms).min().unwrap_or(0);
                    let end = beats.iter().map(|b| b.end_ms).max().unwrap_or(0);
                    let tone = if asks {
                        StepTone::Input
                    } else if working {
                        StepTone::Working
                    } else if running > 0 {
                        StepTone::Quiet
                    } else if failed {
                        StepTone::Failed
                    } else {
                        StepTone::Done
                    };
                    let header = h_flex()
                        .gap(px(10.))
                        .py(px(6.))
                        .pr_2()
                        .child(step_mark(tone, cx))
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .truncate()
                                .tw_sm()
                                .map(|d| {
                                    if running > 0 {
                                        d.font_weight(FontWeight::MEDIUM)
                                    } else {
                                        d.text_color(theme.muted_foreground)
                                    }
                                })
                                .child(t_with("{count} in parallel", &[("count", &crate::i18n::number(beats.len()))])),
                        )
                        .when(working, |d| {
                            d.child(
                                div()
                                    .tw_xs()
                                    .text_color(crate::theme::extra(cx).info_foreground)
                                    .child(t_with("{count} running", &[("count", &crate::i18n::number(running))])),
                            )
                        })
                        .child(
                            div()
                                .min_w(px(48.))
                                .flex_none()
                                .text_right()
                                .tw_xs()
                                .text_color(theme.muted_foreground)
                                .font_features(tabular())
                                .child(model::step_time(if running > 0 {
                                    whole_seconds(end - start)
                                } else {
                                    end - start
                                })),
                        )
                        .when(ctx.wide, |d| d.child(div().w(px(12.)).flex_none()));
                    let mut list = v_flex().relative().ml(px(9.)).pl_4();
                    for (index, beat) in beats.iter().enumerate() {
                        let (first, last) = (index == 0, index == beats.len() - 1);
                        let mut item = div().relative();
                        if !(first && last) {
                            item = item.child(
                                div()
                                    .absolute()
                                    .left(px(13.))
                                    .w(px(2.))
                                    .bg(theme.border)
                                    .map(|d| if first { d.top(px(14.)) } else { d.top_0() })
                                    .map(|d| {
                                        if last {
                                            d.h(px(if first { 0. } else { 14. }))
                                        } else {
                                            d.bottom_0()
                                        }
                                    }),
                            );
                        }
                        if last {
                            item = item.children(branch_back(cx));
                        }
                        item = item.child(self.beat_row(ctx, beat, true, focus, current, cx));
                        if let Some(asked) = question_of(beat) {
                            item = item.child(
                                div()
                                    .ml_8()
                                    .mt_1()
                                    .mb_2()
                                    .child(self.question_card(ctx, &asked, true, cx)),
                            );
                        }
                        list = list.child(item);
                    }
                    items.push((
                        div()
                            .child(header)
                            .child(branch_out(cx))
                            .child(list)
                            .into_any_element(),
                        true,
                    ));
                }
                FeedRow::Beat(beat) => {
                    let mut body = div().child(self.beat_row(ctx, beat, false, focus, current, cx));
                    if let Some(asked) = question_of(beat) {
                        body = body.child(
                            div()
                                .ml_8()
                                .mt_1()
                                .mb_2()
                                .child(self.question_card(ctx, &asked, true, cx)),
                        );
                    }
                    items.push((body.into_any_element(), false));
                }
            }
        }
        for asked in loose {
            let key = format!("question:{}", asked.name);
            let spec = RowSpec {
                tone: StepTone::Input,
                lead: None,
                name: asked.name.clone(),
                note: None,
                verb: Some((
                    t_ctx("Asks you", "a workflow step waits on a person's answer"),
                    Some(crate::theme::extra(cx).warning_foreground),
                )),
                aside: None,
                aside_failed: false,
                duration: None,
                selected: focus == Some(key.as_str()),
                current: current == Some(key.as_str()),
                sub: false,
            };
            let row = self.timeline_row(&key, spec, ctx.wide, cx);
            let card = self.question_card(ctx, asked, true, cx);
            items.push((
                div()
                    .child(row)
                    .child(div().ml_8().mt_1().mb_2().child(card))
                    .into_any_element(),
                false,
            ));
        }
        if paused {
            let spec = RowSpec {
                tone: StepTone::Failed,
                lead: None,
                name: t_ctx("Paused", "a workflow run is paused"),
                note: None,
                verb: None,
                aside: None,
                aside_failed: false,
                duration: None,
                selected: focus == Some("pause"),
                current: current == Some("pause"),
                sub: false,
            };
            items.push((self.timeline_row("pause", spec, ctx.wide, cx), false));
        }
        // A finished run needs no closing row: the head says so, and the last step is the end.
        if let (Some(end), false) = (end, completed) {
            let spec = RowSpec {
                tone: StepTone::Ended,
                lead: None,
                name: end.to_owned(),
                note: None,
                verb: None,
                aside: node.run.detail.clone(),
                aside_failed: false,
                duration: None,
                selected: focus == Some("end"),
                current: current == Some("end"),
                sub: false,
            };
            items.push((self.timeline_row("end", spec, ctx.wide, cx), false));
        }
        let live = end.is_none();
        let count = items.len();
        v_flex()
            .w_full()
            .children(
                items
                    .into_iter()
                    .enumerate()
                    .map(|(index, (body, branch))| {
                        div()
                            .relative()
                            .children(rail(
                                index == 0,
                                branch || (index == count - 1 && !live),
                                cx,
                            ))
                            .child(body)
                    }),
            )
            .when(live, |d| {
                d.child(h_flex().items_start().child(rail_goes_on(cx)))
            })
            .into_any_element()
    }

    /// `WorkflowBeatRow`: a step's line, its verb while under way and a word on how it went after.
    fn beat_row(
        &mut self,
        ctx: &Ctx,
        beat: &Beat,
        sub: bool,
        focus: Option<&str>,
        current: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let extra = crate::theme::extra(cx);
        let node = ctx.node;
        let child = node.children.iter().find(|c| {
            beat.child_run
                .as_ref()
                .is_some_and(|r| r.run_id == c.run.run_id)
        });
        let asks = node.questions.iter().any(|q| q.name == beat.name);
        let thread_env = beat
            .thread
            .as_ref()
            .and_then(|t| t.environment_id.as_deref())
            .map(|id| EnvId::new(&super::env_key(&self.stores, id, cx)))
            .unwrap_or_else(|| ctx.env.clone());
        let shell = beat
            .thread
            .as_ref()
            .and_then(|t| self.thread_shell(t, cx))
            .cloned();
        let driver = self.provider_driver(&thread_env, shell.as_ref(), cx);
        let under = beat.running();
        let failed = beat.status == StepStatus::Failed;
        let (said, _) = model::agent_summary(&beat.result, beat.said.as_deref());
        let answer = (beat.kind == Kind::Ask)
            .then(|| model::answer(&beat.result))
            .flatten();
        let wakes = beat.detail.as_deref().and_then(model::ms);
        // An agent's own approval or question needs a person as much as the workflow's does.
        let agent_asks = (beat.kind == Kind::Agent && under)
            .then_some(shell.as_ref())
            .flatten()
            .and_then(|shell| match shell.pending_request_kind() {
                Some("user_input") => Some(t_ctx("Asks you", "a workflow step waits on a person's answer")),
                Some("auth_refresh") | None => None,
                Some(_) => Some(t("waits for your approval")),
            });
        let needs_you = (under && (asks || beat.kind == Kind::Ask)) || agent_asks.is_some();
        let model_name = shell
            .as_ref()
            .and_then(|s| s.model_selection.as_ref())
            .and_then(|m| m.get("model"))
            .and_then(|m| m.as_str())
            .map(model::model_slug_name);
        let verb: Option<String> = if !under {
            None
        } else if let Some(asks) = agent_asks.clone() {
            Some(asks)
        } else {
            match beat.kind {
                Kind::Agent => Some(
                    if shell
                        .as_ref()
                        .is_some_and(|s| matches!(s.status.as_str(), "preparing" | "starting"))
                    {
                        t("starting")
                    } else {
                        t("working")
                    },
                ),
                Kind::Ask => asks.then(|| t_ctx("Asks you", "a workflow step waits on a person's answer")),
                Kind::Sleep => Some(match wakes {
                    Some(at) if at > ctx.now => t_with(
                        "wakes in {duration}",
                        &[("duration", &model::format_duration(whole_seconds(at - ctx.now)))],
                    ),
                    _ => t("about to wake"),
                }),
                Kind::Wait => Some(t("waiting")),
                Kind::Queue => Some(queued_text(beat)),
                Kind::Run => Some(child.map(model::run_now).unwrap_or_else(|| t("running"))),
                Kind::Step | Kind::Other => Some(t("running")),
            }
        };
        let aside: Option<String> = if failed {
            Some(model::one_line(&beat.detail.clone().unwrap_or_else(|| t("failed"))))
        } else if under {
            None
        } else {
            match beat.kind {
                Kind::Agent => said.as_deref().map(model::one_line),
                Kind::Ask => Some(match &answer {
                    Some(answer) => match &answer.answered_by {
                        Some(who) if !model::is_own_answer(answer, ctx.session.as_deref()) => {
                            t_with("{who} said {choice}", &[("who", who), ("choice", &answer.choice)])
                        }
                        _ => t_with("You said {choice}", &[("choice", &answer.choice)]),
                    },
                    None => match model::withdrawal(&beat.result) {
                        Some(withdrawal) => t_with("withdrawn by {by}", &[("by", &withdrawal.by)]),
                        None => t("nobody answered"),
                    },
                }),
                Kind::Sleep | Kind::Wait | Kind::Queue => None,
                Kind::Run => child.map(model::run_now),
                Kind::Step | Kind::Other => model::result_lines(&beat.result)
                    .into_iter()
                    .next()
                    .map(|line| match line.label {
                        None => line.value,
                        Some(label) => format!("{label}: {}", line.value),
                    }),
            }
        };
        let tone = if failed {
            StepTone::Failed
        } else if needs_you {
            StepTone::Input
        } else if under {
            if beat.kind.idles() {
                StepTone::Quiet
            } else {
                StepTone::Working
            }
        } else {
            StepTone::Done
        };
        let verb_color = if needs_you {
            Some(extra.warning_foreground)
        } else if beat.kind.idles() {
            None
        } else {
            Some(extra.info_foreground)
        };
        let lead = match beat.kind {
            Kind::Agent => driver.map(|d| provider_logo(&d, 12., cx)),
            Kind::Run => Some(
                parts::chip(
                    beat.child_run
                        .as_ref()
                        .map(|r| r.workflow.as_str())
                        .unwrap_or(&beat.name),
                    cx,
                )
                .into_any_element(),
            ),
            _ => None,
        };
        let key = format!("step:{}", beat.name);
        let spec = RowSpec {
            tone,
            lead,
            name: beat
                .child_run
                .as_ref()
                .map(|r| r.title.clone())
                .unwrap_or_else(|| beat.name.clone()),
            note: (beat.kind == Kind::Agent && (under || said.is_none()))
                .then_some(model_name)
                .flatten(),
            verb: verb.map(|v| (v, verb_color)),
            aside,
            aside_failed: failed,
            duration: Some(model::step_time(elapsed_of(beat))),
            selected: focus == Some(key.as_str()),
            current: current == Some(key.as_str()),
            sub,
        };
        self.timeline_row(&key, spec, ctx.wide, cx)
    }

    /// `TimelineRow`: its mark on the rail, its name, what it is doing, a word on how it went,
    /// and its time.
    fn timeline_row(
        &mut self,
        key: &str,
        spec: RowSpec,
        wide: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let live = matches!(spec.tone, StepTone::Working | StepTone::Input);
        let group = SharedString::from(format!("workflows-row-{key}"));
        let accent = theme.accent;
        let owned = key.to_owned();
        let strong = live || spec.selected || spec.current;
        h_flex()
            .id(SharedString::from(format!("workflows-row-button-{key}")))
            .group(group.clone())
            .relative()
            .w_full()
            .min_w_0()
            .gap(px(10.))
            .pr_2()
            .cursor_pointer()
            .map(|d| {
                if spec.sub {
                    d.py_1().pl_1()
                } else {
                    d.py(px(6.))
                }
            })
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right_0()
                    .left(px(24.))
                    .rounded(px(8.))
                    .map(|d| {
                        if spec.selected {
                            d.bg(accent)
                        } else {
                            d.group_hover(group.clone(), move |s| s.bg(accent.opacity(0.6)))
                        }
                    }),
            )
            .child(if spec.sub {
                sub_mark(spec.tone, cx)
            } else {
                step_mark(spec.tone, cx)
            })
            .child(
                h_flex()
                    .relative()
                    .min_w_0()
                    .flex_1()
                    .items_baseline()
                    .gap_2()
                    .child(
                        h_flex()
                            .flex_none()
                            .min_w_0()
                            .max_w(relative(0.6))
                            .items_baseline()
                            .gap(px(6.))
                            .children(spec.lead.map(|lead| div().self_center().child(lead)))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .tw_sm()
                                    .map(|d| {
                                        if strong {
                                            d.font_weight(FontWeight::MEDIUM)
                                                .text_color(theme.foreground)
                                        } else {
                                            d.text_color(theme.foreground.opacity(0.75))
                                        }
                                    })
                                    .child(spec.name),
                            ),
                    )
                    .children(
                        spec.aside
                            .or(spec.note)
                            .filter(|s| !s.is_empty())
                            .map(|text| {
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .tw_xs()
                                    .text_color(if spec.aside_failed {
                                        theme.danger
                                    } else {
                                        theme.muted_foreground
                                    })
                                    .child(text)
                            }),
                    ),
            )
            .children(
                spec.verb
                    .filter(|(v, _)| !v.is_empty())
                    .map(|(verb, color)| {
                        div()
                            .relative()
                            .flex_none()
                            .max_w(relative(0.4))
                            .truncate()
                            .tw_xs()
                            .text_color(color.unwrap_or(theme.muted_foreground))
                            .child(verb)
                    }),
            )
            .child(
                div()
                    .relative()
                    .min_w(px(48.))
                    .flex_none()
                    .text_right()
                    .tw_xs()
                    .text_color(theme.muted_foreground)
                    .font_features(tabular())
                    .child(spec.duration.unwrap_or_default()),
            )
            .when(wide, |d| {
                d.child(
                    div()
                        .relative()
                        .w(px(12.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(spec.selected || spec.current, |d| {
                            d.child(lucide(Lucide::ChevronRight).size(px(12.)).text_color(
                                if spec.selected {
                                    theme.foreground
                                } else {
                                    theme.muted_foreground
                                },
                            ))
                        }),
                )
            })
            .on_click(cx.listener(move |this, _, _, cx| this.pick(&owned, cx)))
            .into_any_element()
    }

    /// Picking a step shows what it left; a question is answered where it is, so it stays unmarked.
    fn pick(&mut self, key: &str, cx: &mut Context<Self>) {
        let asks = key.starts_with("question:") || self.feed.asking_keys.contains(key);
        self.feed.picked = (!asks).then(|| key.to_owned());
        cx.notify();
    }

    /// `WorkflowBeatCard`: what the step shown beside the timeline did.
    fn beat_card(
        &mut self,
        ctx: &Ctx,
        beat: &Beat,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let under = beat.running();
        let length = model::format_duration(elapsed_of(beat));
        let tries = if beat.attempts > 1 {
            format!(" · {}", model::nth_try(beat.attempts))
        } else {
            String::new()
        };
        let note = |name: &str, sub: String, detail: Option<AnyElement>, cx: &App| {
            v_flex()
                .child(card_head(None, name.to_owned(), text_sub(sub), None, cx))
                .children(detail)
                .into_any_element()
        };
        match beat.kind {
            Kind::Agent => self.agent_card(ctx, beat, window, cx),
            Kind::Ask => {
                let answer = model::answer(&beat.result);
                let Some(answer) = answer else {
                    return match model::withdrawal(&beat.result) {
                        Some(withdrawal) => {
                            let text = match withdrawal.reason {
                                None => t_with("Withdrawn by {by}.", &[("by", &withdrawal.by)]),
                                Some(reason) => t_with(
                                    "Withdrawn by {by}: {reason}",
                                    &[("by", &withdrawal.by), ("reason", &reason)],
                                ),
                            };
                            note(
                                &beat.name,
                                format!("{} · {length}", t("withdrawn")),
                                Some(div().mt_3().tw_sm().child(text).into_any_element()),
                                cx,
                            )
                        }
                        None => note(&beat.name, format!("{} · {length}", t("nobody answered")), None, cx),
                    };
                };
                // This client's own answer reads "You"; anyone else's, another device too, its name.
                let who = (!model::is_own_answer(&answer, ctx.session.as_deref()))
                    .then(|| answer.answered_by.clone())
                    .flatten();
                let reason = answer.reason.clone().unwrap_or_default();
                let (text, bold) = match (&who, &answer.reason) {
                    (Some(who), None) => crate::ui::pages::rich_ranges(
                        "{1} said <span>{3}</span>.",
                        &[who, "", &answer.choice],
                    ),
                    (Some(who), Some(_)) => crate::ui::pages::rich_ranges(
                        "{1} said <span>{3}</span>: {4}",
                        &[who, "", &answer.choice, &reason],
                    ),
                    (None, None) => crate::ui::pages::rich_ranges(
                        "You said <span>{2}</span>.",
                        &["", &answer.choice],
                    ),
                    (None, Some(_)) => crate::ui::pages::rich_ranges(
                        "You said <span>{2}</span>: {3}",
                        &["", &answer.choice, &reason],
                    ),
                };
                v_flex()
                    .child(card_head(
                        None,
                        beat.name.clone(),
                        text_sub(length),
                        None,
                        cx,
                    ))
                    .child(div().mt_3().tw_sm().whitespace_normal().child(
                        StyledText::new(text).with_highlights(bold.into_iter().map(|range| {
                            (
                                range,
                                HighlightStyle {
                                    font_weight: Some(FontWeight::SEMIBOLD),
                                    ..Default::default()
                                },
                            )
                        })),
                    ))
                    .children(answer.answered_at.as_ref().map(|at| {
                        div()
                            .mt_1()
                            .tw_xs()
                            .text_color(theme.muted_foreground)
                            .child(t_text("answered {1}", &[&ago(at, now_ms())], None))
                    }))
                    .into_any_element()
            }
            Kind::Sleep if under => {
                let wakes = beat.detail.as_deref().and_then(model::ms);
                let sub = match wakes {
                    Some(at) if at > ctx.now => t_with(
                        "wakes in {duration}",
                        &[("duration", &model::format_duration(whole_seconds(at - ctx.now)))],
                    ),
                    _ => t("about to wake"),
                };
                v_flex()
                    .child(card_head(
                        Some(
                            lucide(Lucide::Moon)
                                .size(px(14.))
                                .text_color(theme.muted_foreground)
                                .into_any_element(),
                        ),
                        beat.name.clone(),
                        text_sub(sub),
                        None,
                        cx,
                    ))
                    .into_any_element()
            }
            Kind::Sleep => note(&beat.name, format!("{} · {length}", t("slept")), None, cx),
            Kind::Wait if under => v_flex()
                .child(card_head(
                    Some(
                        lucide(Lucide::Hourglass)
                            .size(px(14.))
                            .text_color(theme.muted_foreground)
                            .into_any_element(),
                    ),
                    beat.name.clone(),
                    text_sub(t_with("{duration} so far", &[("duration", &length)])),
                    None,
                    cx,
                ))
                .into_any_element(),
            Kind::Wait => note(&beat.name, format!("{} · {length}", t("waited")), None, cx),
            Kind::Queue if under => v_flex()
                .child(card_head(
                    Some(
                        lucide(Lucide::Hourglass)
                            .size(px(14.))
                            .text_color(theme.muted_foreground)
                            .into_any_element(),
                    ),
                    beat.name.clone(),
                    text_sub(format!("{} · {length}", queued_text(beat))),
                    None,
                    cx,
                ))
                .into_any_element(),
            Kind::Queue => note(&beat.name, format!("{} · {length}", t("queued")), None, cx),
            Kind::Run => {
                let child = ctx.node.children.iter().find(|c| {
                    beat.child_run
                        .as_ref()
                        .is_some_and(|r| r.run_id == c.run.run_id)
                });
                let title = beat
                    .child_run
                    .as_ref()
                    .map(|r| r.title.clone())
                    .unwrap_or_else(|| beat.name.clone());
                let workflow = beat
                    .child_run
                    .as_ref()
                    .map(|r| r.workflow.clone())
                    .unwrap_or_else(|| beat.name.clone());
                let sub = match child {
                    None => format!(
                        "{} · {length}",
                        beat.child_run
                            .as_ref()
                            .map(|r| r.workflow.as_str())
                            .unwrap_or("")
                    ),
                    Some(child) => format!("{} · {}", child.run.workflow, model::run_now(child)),
                };
                let (page, target) = (
                    ctx.page.clone(),
                    beat.child_run.as_ref().map(|r| r.run_id.clone()),
                );
                let open = parts::button(
                    "workflows-open-child",
                    None,
                    t_jsx("Open run"),
                    Look::Outline,
                    Size::Compact,
                    true,
                    cx,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.select(
                        super::Search {
                            run: target.clone(),
                            ..this.pinned(&page)
                        },
                        cx,
                    )
                }));
                let action = h_flex()
                    .gap_2()
                    .children(child.map(|child| parts::state_word(child, cx)))
                    .child(open)
                    .into_any_element();
                v_flex()
                    .child(card_head(
                        Some(parts::chip(&workflow, cx).into_any_element()),
                        title,
                        text_sub(sub),
                        Some(action),
                        cx,
                    ))
                    .into_any_element()
            }
            Kind::Step | Kind::Other if under => v_flex()
                .child(card_head(
                    Some(
                        div()
                            .size(px(6.))
                            .rounded_full()
                            .bg(parts::info())
                            .into_any_element(),
                    ),
                    beat.name.clone(),
                    text_sub(format!("{}{tries}", t_with("running for {duration}", &[("duration", &length)]))),
                    None,
                    cx,
                ))
                .into_any_element(),
            Kind::Step | Kind::Other => {
                let sub = if beat.status == StepStatus::Failed {
                    format!("{} · {length}{tries}", t("failed"))
                } else {
                    format!("{length}{tries}")
                };
                let lines = model::result_lines(&beat.result);
                let detail = result_lines(&lines, window, cx);
                note(&beat.name, sub, detail, cx)
            }
        }
    }

    /// `WorkflowAgentCard`: the agent, its model and state, its reply and the facts of its result,
    /// and its transcript.
    fn agent_card(
        &mut self,
        ctx: &Ctx,
        beat: &Beat,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let extra = crate::theme::extra(cx);
        let elsewhere = beat
            .thread
            .as_ref()
            .is_some_and(|t| t.environment_id.is_some());
        let thread_env_id = beat.thread.as_ref().and_then(|t| t.environment_id.clone());
        let (reachable, label) = self.thread_open(ctx.env, thread_env_id.as_deref(), cx);
        let thread_env = reachable.clone().unwrap_or_else(|| ctx.env.clone());
        let shell = beat
            .thread
            .as_ref()
            .and_then(|t| self.thread_shell(t, cx))
            .cloned();
        let driver = self.provider_driver(&thread_env, shell.as_ref(), cx);
        let under = beat.running();
        let length = model::format_duration(elapsed_of(beat));
        let (said, summary_facts) = model::agent_summary(&beat.result, beat.said.as_deref());
        let start = said
            .as_deref()
            .and_then(|s| model::said_start(s, SAID_SHOWN));
        let live_word =
            under.then(
                || match shell.as_ref().and_then(|s| s.pending_request_kind()) {
                    Some("user_input") => t_ctx("Asks you", "a workflow step waits on a person's answer"),
                    Some(kind) if kind != "auth_refresh" => t("waits for your approval"),
                    _ if shell
                        .as_ref()
                        .is_some_and(|s| matches!(s.status.as_str(), "preparing" | "starting")) =>
                    {
                        t("starting")
                    }
                    _ => t("working"),
                },
            );
        let model_name = shell
            .as_ref()
            .and_then(|s| s.model_selection.as_ref())
            .and_then(|m| m.get("model"))
            .and_then(|m| m.as_str())
            .map(model::model_slug_name);
        let env_name = thread_env_id.clone().map(|id| label.clone().unwrap_or(id));
        let sub: Vec<String> = [
            model_name,
            live_word,
            Some(length),
            (beat.attempts > 1).then(|| model::nth_try(beat.attempts)),
            elsewhere.then(|| t_with("on {environment}", &[("environment", &env_name.clone().unwrap_or_default())])),
        ]
        .into_iter()
        .flatten()
        .collect();
        let mark = match driver {
            Some(driver) => provider_logo(&driver, 12., cx),
            None => lucide(Lucide::Bot)
                .size(px(16.))
                .text_color(if under {
                    extra.info_foreground
                } else {
                    theme.muted_foreground
                })
                .into_any_element(),
        };
        let open = matches!(ctx.shown_tab, Some(PaneTab::Thread { thread, env }) if beat.thread.as_ref().is_some_and(|t| &t.thread_id == thread && t.environment_id == *env));
        let action =
            beat.thread.clone().map(|thread| match reachable {
                None => div()
                    .tw_xs()
                    .text_color(theme.muted_foreground)
                    .child(t_text(
                        "Thread on {1}",
                        &[&thread.environment_id.clone().unwrap_or_default()],
                        None,
                    ))
                    .into_any_element(),
                Some(_) => {
                    let (page, run_id) = (ctx.page.clone(), ctx.node.run.run_id.clone());
                    parts::button(
                        SharedString::from(format!("workflows-transcript-{}", beat.name)),
                        None,
                        if under { t("Watch live") } else { t_ctx("Transcript", "button that opens an agent's thread") },
                        if open {
                            Look::Secondary
                        } else {
                            Look::GhostMuted
                        },
                        Size::Compact,
                        true,
                        cx,
                    )
                    .child(
                        lucide(Lucide::ArrowUpRight)
                            .size(px(14.))
                            .mx(px(-2.))
                            .text_color(if open {
                                theme.secondary_foreground
                            } else {
                                theme.muted_foreground
                            }),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_thread(&page, &run_id, &thread, cx)
                    }))
                    .into_any_element()
                }
            });
        let all = self.feed.all.contains(&beat.name);
        let mut card = v_flex().child(card_head(
            Some(mark),
            beat.name.clone(),
            text_sub(sub.join(" · ")),
            action,
            cx,
        ));
        if beat.status == StepStatus::Failed
            && let Some(detail) = beat.detail.clone().filter(|d| !d.is_empty())
        {
            card = card.child(
                h_flex()
                    .mt_3()
                    .items_start()
                    .gap(px(6.))
                    .tw_sm()
                    .text_color(theme.danger)
                    .child(
                        lucide(Lucide::CircleAlert)
                            .mt(px(2.))
                            .size(px(14.))
                            .flex_none()
                            .text_color(theme.danger),
                    )
                    .child(div().min_w_0().whitespace_normal().child(detail)),
            );
        }
        if let Some(said) = &said {
            let shown = match (&start, all) {
                (Some(start), false) => start.clone(),
                _ => said.clone(),
            };
            let name = beat.name.clone();
            let foreground = theme.foreground;
            // Set off from the head, so headings in the reply read as the agent's, not the page's.
            card = card.child(
                v_flex()
                    .mt_3()
                    .border_t_1()
                    .border_color(theme.border.opacity(0.6))
                    .pt_3()
                    .child(markdown(
                        format!(
                            "workflow-said-{}-{}-{}",
                            ctx.node.run.run_id, beat.name, all
                        ),
                        &shown,
                    ))
                    .when(start.is_some(), |d| {
                        d.child(
                            div()
                                .id(SharedString::from(format!("workflows-more-{}", beat.name)))
                                .mt_1()
                                .tw_xs()
                                .text_color(theme.muted_foreground)
                                .underline()
                                .cursor_pointer()
                                .hover(move |s| s.text_color(foreground))
                                .child(if all { t("Show less") } else { t("Show more") })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if !this.feed.all.remove(&name) {
                                        this.feed.all.insert(name.clone());
                                    }
                                    cx.notify();
                                })),
                        )
                    }),
            );
        }
        let pairs: Vec<(String, String)> = summary_facts
            .into_iter()
            .map(|f| (f.label, f.value))
            .collect();
        card.children(facts(&pairs, window, cx)).into_any_element()
    }
}

/// A one-line text field (`Input size="sm"`) across its container.
pub(super) fn reason_input(input: &Entity<InputState>, enabled: bool, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let frame = div()
        .w_full()
        .rounded(px(8.))
        .border_1()
        .border_color(theme.input)
        .bg(dialog::control_fill(cx))
        .shadow(dialog::control_shadow())
        .when(!enabled, |d| d.opacity(0.64));
    crate::ui::widgets::input_focus_ring(frame, &input.read(cx).focus_handle(cx), cx)
        .child(
            Input::new(input)
                .appearance(false)
                .h(px(26.))
                .px(px(9.))
                .py_0()
                .text_size(px(14.)),
        )
        .into_any_element()
}
