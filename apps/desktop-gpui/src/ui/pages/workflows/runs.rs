//! `WorkflowRunsView.tsx`: one environment's runs, the list to pick from (Needs you, Running,
//! All; one workflow; one kind of question) and the picked run told as a feed.

use super::parts::{self, Look, Size};
use super::{EVERY_KIND, PageState, QUESTION_KIND_KEY, WorkflowsView};
use crate::environment::EnvId;
use crate::i18n::{t, t_ctx, t_with};
use crate::i18n::t_jsx;
use crate::model::workflows::{
    self as model, ListTab, Node, PaneTab, Reference, RunStatus, Search, Subject,
};
use crate::ui::widgets::{Typography, scrollbar};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::rc::Rc;

const WORKFLOWS_GUIDE_URL: &str =
    "https://github.com/pingdotgg/t3code/blob/main/docs/user/workflows.md";
const EVERY_WORKFLOW: &str = "";

/// Whether `shown` is the subject's tab: a thread's is its transcript.
fn subject_shows(subject: Option<&Subject>, shown: Option<&PaneTab>) -> bool {
    let (Some(subject), Some(shown)) = (subject, shown) else {
        return false;
    };
    match shown {
        PaneTab::Thread { thread, .. } => {
            model::reference_thread_id(&subject.kind, &subject.address).as_deref()
                == Some(thread.as_str())
        }
        PaneTab::Reference { kind, key } => *kind == subject.kind && *key == subject.key,
    }
}

/// `RelativeLabel`: `just now`, `5m ago`, `3h ago`, `2d ago`.
pub(super) fn ago(iso: &str, now_ms: i64) -> String {
    let Some(at) = model::ms(iso) else {
        return String::new();
    };
    let minutes = (now_ms - at).max(0) / 60_000;
    let n = crate::i18n::number;
    if minutes < 1 {
        t("just now")
    } else if minutes < 60 {
        t_with("{count}m ago", &[("count", &n(minutes))])
    } else if minutes < 1440 {
        t_with("{count}h ago", &[("count", &n(minutes / 60))])
    } else {
        t_with("{count}d ago", &[("count", &n(minutes / 1440))])
    }
}

pub(super) fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

impl WorkflowsView {
    fn select_run(&self, page: &PageState, run: Option<String>, cx: &mut App) {
        self.select(
            Search {
                run,
                ..self.pinned(page)
            },
            cx,
        );
    }

    /// `onOpenReference`: a thread opens as an agent's does, as its transcript.
    pub(super) fn open_reference(
        &self,
        page: &PageState,
        run_id: &str,
        reference: &Reference,
        cx: &mut App,
    ) {
        let tab = match model::reference_thread_id(&reference.kind, &reference.address) {
            Some(thread) => PaneTab::Thread { thread, env: None },
            None => PaneTab::Reference {
                kind: reference.kind.clone(),
                key: reference.key.clone(),
            },
        };
        self.toggle_pane(page, run_id, tab, cx);
    }

    fn not_here(&self, page: &PageState, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.entity().downgrade();
        let page = page.clone();
        let back: parts::Link = Rc::new(move |_, cx| {
            let _ = view.update(cx, |this, cx| this.select_run(&page, None, cx));
        });
        parts::empty(
            t("This run is not here"),
            parts::rich_links(
                "This environment has no run with that link. <button>Back to the runs</button>",
                &[],
                vec![back],
            ),
            window,
            cx,
        )
    }

    /// A broken file is said even where nothing has run, or its workflows would seem missing.
    fn problem_alert(&self, page: &PageState, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let extra = crate::theme::extra(cx);
        let page = page.clone();
        h_flex()
            .flex_none()
            .gap_3()
            .border_b_1()
            .border_color(theme.border)
            .bg(theme.background.blend(theme.danger.opacity(0.04)))
            .px_4()
            .py_2()
            .tw_xs()
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .text_color(theme.muted_foreground)
                    .child({
                        let (text, ranges) = crate::ui::pages::rich_ranges(
                            "<span>A workflow file has a problem.</span> The last version that did keeps running.",
                            &[],
                        );
                        StyledText::new(text).with_highlights(ranges.into_iter().map(|range| {
                            (
                                range,
                                HighlightStyle {
                                    color: Some(extra.error_foreground),
                                    font_weight: Some(FontWeight::MEDIUM),
                                    ..Default::default()
                                },
                            )
                        }))
                    }),
            )
            .child(
                parts::button(
                    "workflows-open-file",
                    None,
                    t_jsx("Open the file"),
                    Look::Outline,
                    Size::Xs,
                    true,
                    cx,
                )
                .on_click(
                    cx.listener(move |this, _, _, cx| this.open_definitions(&page, None, cx)),
                ),
            )
            .into_any_element()
    }

    pub(super) fn render_runs(
        &mut self,
        page: &PageState,
        env: &EnvId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(snapshot) = self.snapshot(env) else {
            return parts::status(t_jsx("Loading workflow runs…"), cx);
        };
        let problem = snapshot
            .definition
            .as_ref()
            .is_some_and(|d| d.problem.is_some())
            .then(|| self.problem_alert(page, cx));
        let with_problem = |body: AnyElement, problem: Option<AnyElement>| -> AnyElement {
            match problem {
                None => body,
                Some(alert) => v_flex()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .child(alert)
                    .child(body)
                    .into_any_element(),
            }
        };
        let selected_run_id = self.search.run.clone();
        // A link to a run says it is not here, even where nothing has run at all.
        if snapshot.runs.is_empty() && snapshot.workflows.is_empty() {
            if selected_run_id.is_some() {
                let body = self.not_here(page, window, cx);
                return with_problem(body, problem);
            }
            let view = cx.entity().downgrade();
            let page_for = page.clone();
            let definitions: parts::Link = Rc::new(move |_, cx| {
                let _ = view.update(cx, |this, cx| this.open_definitions(&page_for, None, cx));
            });
            let guide: parts::Link = Rc::new(|_, cx| cx.open_url(WORKFLOWS_GUIDE_URL));
            let body = parts::empty(
                t("No workflow runs yet"),
                parts::rich_links(
                    "A workflow ties agents, code, schedules and questions to you into one run that survives restarts. Write one under <button>Definitions</button>, or ask an agent to. <a>Read the guide</a>",
                    &[],
                    vec![definitions, guide],
                ),
                window,
                cx,
            );
            return with_problem(body, problem);
        }
        // A skipped run opened by its link is shown all the same.
        let opened_skipped = snapshot.runs.iter().any(|run| {
            Some(&run.run_id) == selected_run_id.as_ref() && run.status == RunStatus::Skipped
        });
        let (visible, _) =
            model::listed_runs(&snapshot.runs, self.runs.show_skipped || opened_skipped);
        let groups = model::group_runs(&snapshot.workflows, &visible, &snapshot.questions);
        let lists = model::run_lists(&groups);
        let all = model::all_nodes(&groups);
        let section = groups
            .workflows
            .iter()
            .find(|s| s.name == self.runs.workflow);
        // With a workflow picked, the list holds only its runs, so count only its skipped ones.
        let of_section: Vec<model::Run> = match section {
            Some(section) => snapshot
                .runs
                .iter()
                .filter(|r| r.workflow == section.name)
                .cloned()
                .collect(),
            None => snapshot.runs.clone(),
        };
        let skipped = model::listed_runs(&of_section, false).1;
        // A run another invoked is not in the list itself; the one it is part of stands for it.
        let listed_for = |node: Option<&Node>| -> Option<String> {
            let mut node = node?;
            loop {
                match all
                    .iter()
                    .find(|c| Some(&c.run.run_id) == node.run.parent_run_id.as_ref())
                {
                    Some(parent) => node = parent,
                    None => return Some(node.run.run_id.clone()),
                }
            }
        };
        // A run the address names is that run or none: another one's buttons would act on the
        // wrong run.
        let selected: Option<&Node> = selected_run_id
            .as_ref()
            .and_then(|id| all.iter().copied().find(|n| &n.run.run_id == id));
        let opening = model::default_list_tab(&groups);
        let open_run_id = listed_for(selected);
        let holds = |tab: ListTab| {
            lists
                .get(tab)
                .iter()
                .any(|n| Some(&n.run.run_id) == open_run_id.as_ref())
        };
        let tab = self.runs.picked_tab.unwrap_or_else(|| {
            if selected_run_id.is_none() || holds(opening) {
                opening
            } else if holds(ListTab::Running) {
                ListTab::Running
            } else {
                ListTab::All
            }
        });
        let of_workflow: Vec<&Node> = lists
            .get(tab)
            .iter()
            .copied()
            .filter(|n| section.is_none_or(|s| model::run_involves(n, &s.name)))
            .collect();
        // The pick stays when its last question is answered: the rest must not appear in its place.
        let kind = if tab == ListTab::NeedsYou {
            self.picked_kind.clone()
        } else {
            EVERY_KIND.to_owned()
        };
        let every = kind == EVERY_KIND;
        let kinds = if tab == ListTab::NeedsYou {
            model::question_kinds(
                &[(&snapshot.workflows, &of_workflow)],
                (!every).then_some(kind.as_str()),
            )
        } else {
            Vec::new()
        };
        let kind_label =
            |k: &model::QuestionKind| {
                k.label.clone().unwrap_or_else(|| t_ctx("Other", "workflow questions that have no kind"))
            };
        let workflows = &snapshot.workflows;
        // The open run stays listed whatever it asks: the list never points at nothing.
        let listed: Vec<&Node> = if every {
            of_workflow.clone()
        } else {
            of_workflow
                .iter()
                .copied()
                .filter(|n| {
                    model::run_asks_kind(&snapshot.workflows, n, &kind)
                        || Some(&n.run.run_id) == open_run_id.as_ref()
                })
                .collect()
        };
        let default_id = model::default_run_id(&groups);
        let fallback = all
            .iter()
            .copied()
            .find(|n| Some(&n.run.run_id) == default_id.as_ref());
        let shown: Option<&Node> = if selected_run_id.is_some() {
            selected
        } else if every {
            match fallback {
                Some(fallback)
                    if listed
                        .iter()
                        .any(|n| Some(&n.run.run_id) == listed_for(Some(fallback)).as_ref()) =>
                {
                    Some(fallback)
                }
                _ => listed.first().copied(),
            }
        } else {
            model::run_asking_kind(workflows, &listed, &kind)
        };
        let current_run_id = listed_for(shown);
        // Where picking a kind moves the address: to a run that asks it, or to none.
        let kind_targets: Vec<(String, Option<Option<String>>)> = kinds
            .iter()
            .map(|k| k.kind.clone())
            .chain(std::iter::once(EVERY_KIND.to_owned()))
            .map(|next| {
                let target = match selected {
                    None => None,
                    Some(_) if next == EVERY_KIND => None,
                    Some(selected)
                        if model::run_asking_kind(workflows, &[selected], &next)
                            .map(|n| &n.run.run_id)
                            == Some(&selected.run.run_id) =>
                    {
                        None
                    }
                    Some(_) => Some(
                        model::run_asking_kind(workflows, &of_workflow, &next)
                            .map(|n| n.run.run_id.clone()),
                    ),
                };
                (next, target)
            })
            .collect();
        // A run listed for a question a run it invoked asks opens on that run.
        let row_target = |node: &Node| -> String {
            if every {
                return node.run.run_id.clone();
            }
            model::run_asking_kind(workflows, &[node], &kind)
                .map(|n| n.run.run_id.clone())
                .unwrap_or_else(|| node.run.run_id.clone())
        };
        let viewport = window.viewport_size().width;
        let (md, xl) = (viewport >= px(768.), viewport >= px(1280.));
        let pane_open = page.pane.is_open();
        let shown_tab = page.pane.active().cloned();
        let list_visible = selected_run_id.is_none() || if pane_open { xl } else { md };
        let feed_visible = selected_run_id.is_some() || md;
        let theme = cx.theme().clone();

        let list = list_visible.then(|| {
            let mut controls = v_flex()
                .gap_2()
                .p_2()
                .pb_1()
                .child(self.render_tabs(tab, cx));
            if groups.workflows.len() > 1 {
                let shown = match section {
                    None => t_with(
                        "All {count} workflows",
                        &[("count", &crate::i18n::number(groups.workflows.len()))],
                    ),
                    Some(section) => section.name.clone(),
                };
                let mut items: Vec<(String, parts::Row)> = vec![(
                    EVERY_WORKFLOW.into(),
                    Rc::new(|_: &App| div().child(t_jsx("All workflows")).into_any_element()),
                )];
                for candidate in &groups.workflows {
                    let name = candidate.name.clone();
                    items.push((
                        name.clone(),
                        Rc::new(move |cx: &App| {
                            h_flex()
                                .gap_2()
                                .child(parts::chip(&name, cx))
                                .child(name.clone())
                                .into_any_element()
                        }),
                    ));
                }
                let view = cx.entity().downgrade();
                controls = controls.child(parts::select(
                    "workflows-workflow",
                    shown,
                    items,
                    &self.runs.workflow,
                    true,
                    move |value, _, cx| {
                        let _ = view.update(cx, |this, cx| {
                            this.runs.workflow = value;
                            cx.notify();
                        });
                    },
                    cx,
                ));
            }
            if !kinds.is_empty() {
                let shown = if every {
                    t("All kinds")
                } else {
                    kinds
                        .iter()
                        .filter(|k| k.kind == kind)
                        .map(|k| format!("{} {}", kind_label(k), k.count))
                        .collect::<String>()
                };
                let mut items: Vec<(String, parts::Row)> = vec![(
                    EVERY_KIND.into(),
                    Rc::new(|_: &App| div().child(t_jsx("All kinds")).into_any_element()),
                )];
                for candidate in &kinds {
                    let (label, count) = (kind_label(candidate), candidate.count);
                    items.push((
                        candidate.kind.clone(),
                        Rc::new(move |cx: &App| {
                            h_flex()
                                .w_full()
                                .gap_2()
                                .child(div().flex_1().min_w_0().truncate().child(label.clone()))
                                .child(
                                    div()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(count.to_string()),
                                )
                                .into_any_element()
                        }),
                    ));
                }
                let view = cx.entity().downgrade();
                let page_for = page.clone();
                controls = controls.child(parts::select(
                    "workflows-kind",
                    shown,
                    items,
                    &kind,
                    true,
                    move |value, _, cx| {
                        let target = kind_targets
                            .iter()
                            .find(|(k, _)| *k == value)
                            .and_then(|(_, t)| t.clone());
                        let page = page_for.clone();
                        let _ = view.update(cx, |this, cx| {
                            crate::model::page_prefs::write(QUESTION_KIND_KEY, &value);
                            this.picked_kind = value;
                            // Held here, so answering the kind's last question does not move on.
                            this.runs.picked_tab = Some(ListTab::NeedsYou);
                            if let Some(run) = target {
                                this.select_run(&page, run, cx);
                            }
                            cx.notify();
                        });
                    },
                    cx,
                ));
                if every {
                    controls = controls.child(
                        div()
                            .px_1()
                            .tw_xs()
                            .text_color(theme.muted_foreground)
                            .child(
                                kinds
                                    .iter()
                                    .map(|k| format!("{} {}", kind_label(k), k.count))
                                    .collect::<Vec<_>>()
                                    .join(" · "),
                            ),
                    );
                }
            }
            if let Some(section) = section {
                controls = controls.child(
                    div()
                        .px_1()
                        .tw_xs()
                        .text_color(theme.muted_foreground)
                        .child(model::trigger_line(section)),
                );
            }
            let now = super::runs::now_ms();
            let rows: Vec<AnyElement> = listed
                .iter()
                .map(|node| {
                    let current = Some(&node.run.run_id) == current_run_id.as_ref();
                    let subject_open = Some(&node.run.run_id) == selected_run_id.as_ref()
                        && subject_shows(node.run.subject.as_ref(), shown_tab.as_ref());
                    self.render_list_item(
                        page,
                        node,
                        current,
                        subject_open,
                        row_target(node),
                        !every,
                        now,
                        cx,
                    )
                })
                .collect();
            let nothing = listed.is_empty().then(|| {
                let text = if section.is_some_and(|s| s.never_ran) {
                    t("Has not run yet.")
                } else if every {
                    tab.nothing()
                } else {
                    t("No questions of this kind wait on you.")
                };
                div()
                    .px_2()
                    .py_6()
                    .text_center()
                    .tw_xs()
                    .text_color(theme.muted_foreground)
                    .child(text)
            });
            let skipped_toggle =
                (tab == ListTab::All && skipped > 0 && !opened_skipped).then(|| {
                    let label = if self.runs.show_skipped {
                        t("Hide skipped")
                    } else {
                        t_with("Show {count} skipped", &[("count", &crate::i18n::number(skipped))])
                    };
                    h_flex().justify_center().pt_2().child(
                        parts::button(
                            "workflows-skipped",
                            None,
                            label,
                            Look::Ghost,
                            Size::Xs,
                            true,
                            cx,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.runs.show_skipped = !this.runs.show_skipped;
                            cx.notify();
                        })),
                    )
                });
            v_flex()
                .min_h_0()
                .flex_none()
                .map(|d| {
                    if md {
                        d.w(px(289.)).border_r_1().border_color(theme.border)
                    } else {
                        d.w_full()
                    }
                })
                .child(controls)
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .child(
                            v_flex()
                                .id("workflows-run-list")
                                .size_full()
                                .overflow_y_scroll()
                                .track_scroll(&self.list_scroll)
                                .p_2()
                                .pt_1()
                                .children(nothing)
                                .child(v_flex().gap(px(2.)).children(rows))
                                .children(skipped_toggle),
                        )
                        .child(scrollbar("workflows-run-list-bar", &self.list_scroll, cx)),
                )
        });

        let feed = feed_visible.then(|| {
            let body = match shown {
                None if selected_run_id.is_some() => Some(self.not_here(page, window, cx)),
                None => None,
                Some(shown) => {
                    let parent = all
                        .iter()
                        .find(|n| Some(&n.run.run_id) == shown.run.parent_run_id.as_ref())
                        .map(|n| n.run.clone());
                    let node = shown.clone();
                    Some(self.render_feed(
                        page,
                        env,
                        &node,
                        parent,
                        shown_tab.clone(),
                        &snapshot.workflows,
                        md,
                        window,
                        cx,
                    ))
                }
            };
            let width = self.feed_width.clone();
            let view = cx.entity().downgrade();
            div()
                .relative()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .child(
                    v_flex()
                        .id("workflows-feed")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.feed_scroll)
                        .children(body),
                )
                .child(scrollbar("workflows-feed-bar", &self.feed_scroll, cx))
                // `@container/feed`: the width the feed's layout reads, kept for the next frame.
                .child(
                    canvas(
                        move |bounds, _, cx| {
                            let next = f32::from(bounds.size.width);
                            let before = width.replace(next);
                            if (before >= super::feed::WIDE) != (next >= super::feed::WIDE) {
                                let view = view.clone();
                                cx.defer(move |cx| {
                                    let _ = view.update(cx, |_, cx| cx.notify());
                                });
                            }
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                )
        });

        let body = v_flex()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .children(problem)
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .items_stretch()
                    .children(list)
                    .children(feed),
            );
        body.into_any_element()
    }

    /// `ToggleGroup variant="segmented"` across the list's width: Needs you, Running, All.
    fn render_tabs(&self, tab: ListTab, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let dark = theme.is_dark();
        let group_bg = theme.background.blend(theme.input.opacity(0.4));
        let hover = if dark {
            group_bg.blend(theme.input.opacity(0.32))
        } else {
            group_bg.blend(theme.background.opacity(0.55))
        };
        h_flex()
            .w_full()
            .p(px(2.))
            .gap(px(2.))
            .rounded(px(8.))
            .bg(group_bg)
            .children(ListTab::ALL.into_iter().map(|value| {
                let pressed = value == tab;
                let foreground = theme.foreground;
                div()
                    .id(SharedString::from(format!("workflows-tab-{value:?}")))
                    .flex_1()
                    .min_w_0()
                    .h(px(24.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .tw_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .whitespace_nowrap()
                    .cursor_pointer()
                    .map(|d| {
                        if pressed {
                            d.bg(if dark {
                                group_bg.blend(theme.input.opacity(0.72))
                            } else {
                                theme.background
                            })
                            .text_color(theme.foreground)
                            .shadow(vec![BoxShadow {
                                color: hsla(0., 0., 0., 0.1),
                                offset: point(px(0.), px(1.)),
                                blur_radius: px(2.),
                                spread_radius: px(0.),
                                inset: false,
                            }])
                        } else {
                            d.text_color(theme.muted_foreground)
                                .hover(move |s| s.bg(hover).text_color(foreground))
                        }
                    })
                    .child(value.label())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.runs.picked_tab = Some(value);
                        cx.notify();
                    }))
            }))
    }

    /// `WorkflowRunListItem`: which workflow, its state in a word, its title, and what it is at.
    #[allow(clippy::too_many_arguments)]
    fn render_list_item(
        &self,
        page: &PageState,
        node: &Node,
        current: bool,
        subject_open: bool,
        target: String,
        hold_needs_you: bool,
        now: i64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let run = &node.run;
        let id = run.run_id.clone();
        let hover = theme.accent.opacity(0.5);
        let page_for = page.clone();
        let item = v_flex()
            .id(SharedString::from(format!("workflows-run-{id}")))
            .w_full()
            .gap(px(2.))
            .px_2()
            .py(px(6.))
            .rounded(px(8.))
            .cursor_pointer()
            .when(!current, |d| d.hover(move |s| s.bg(hover)))
            .child(
                h_flex()
                    .min_w_0()
                    .gap(px(6.))
                    .tw_xs()
                    .text_color(theme.muted_foreground)
                    .child(parts::chip(&run.workflow, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(run.workflow.clone()),
                    )
                    .child(parts::state_word(node, cx)),
            )
            .child(
                div()
                    .truncate()
                    .tw_sm()
                    .text_color(theme.foreground)
                    .child(run.title.clone()),
            )
            .child(
                h_flex()
                    .min_w_0()
                    .gap(px(6.))
                    .tw_xs()
                    .text_color(theme.muted_foreground)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(model::run_now(node)),
                    )
                    .child(div().flex_none().child(ago(&run.updated_at, now))),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                // Once its question is answered the run waits in no list: a run picked under a
                // kind holds the list here, as picking the kind does.
                if hold_needs_you {
                    this.runs.picked_tab = Some(ListTab::NeedsYou);
                }
                this.select_run(&page_for, Some(target.clone()), cx);
            }));
        let subject = run.subject.as_ref().map(|subject| {
            let reference = Reference::of_subject(subject);
            let page = page.clone();
            let run_id = run.run_id.clone();
            let chip_reference = reference.clone();
            h_flex().min_w_0().px_2().pb(px(6.)).child(
                parts::reference_chip(
                    SharedString::from(format!("workflows-run-subject-{id}")),
                    &reference,
                    true,
                    subject_open,
                    cx,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_reference(&page, &run_id, &chip_reference, cx)
                })),
            )
        });
        v_flex()
            .rounded(px(8.))
            .when(current, |d| d.bg(theme.accent))
            .child(item)
            .children(subject)
            .into_any_element()
    }
}
