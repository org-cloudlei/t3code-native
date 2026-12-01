//! `WorkflowPane.tsx`, `WorkflowThreadPane.tsx` and `WorkflowReferencePanel`: a tab per agent
//! transcript or reference opened from a run. Only the tab that shows is mounted.

use super::parts::{self, Look, Size};
use super::{PageState, WorkflowsView};
use crate::environment::EnvId;
use crate::i18n::{t, t_ctx};
use crate::model::workflows::{self as model, PaneTab, Reference};
use crate::state::{Page, Route, Stores};
use crate::ui::chat::ChatView;
use crate::ui::chrome;
use crate::ui::composer::ComposerView;
use crate::ui::issue_detail::IssueDetailView;
use crate::ui::pull_request::{Placement, PullRequestDetailView, Tab};
use crate::ui::widgets::{Typography, lucide};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

/// What the pane has mounted for the tab that shows.
#[derive(Default)]
pub(super) struct PaneUi {
    chat: Option<(String, Entity<ChatView>)>,
    issue: Option<(String, Entity<IssueDetailView>)>,
    pull_request: Option<(String, Entity<PullRequestDetailView>)>,
}

impl PaneUi {
    /// Ends the transcript's stream and drops what was mounted.
    pub(super) fn release(&mut self, stores: &Stores, cx: &mut App) {
        if let Some((thread_id, _)) = self.chat.take() {
            stores.release_side_thread(&thread_id, cx);
        }
        self.issue = None;
        self.pull_request = None;
    }
}

impl WorkflowsView {
    fn reference_of(&self, env: &EnvId, tab: &PaneTab) -> Option<Reference> {
        let PaneTab::Reference { kind, key } = tab else {
            return None;
        };
        let run = self.search.run.as_deref()?;
        let detail = self.detail(env, run)?.detail.clone()?;
        detail
            .references
            .iter()
            .find(|r| r.kind == *kind && r.key == *key)
            .cloned()
    }

    /// `WorkflowThreadTabLabel`: the step its agent did, or the thread's own title.
    fn thread_label(&self, thread: &str, cx: &App) -> String {
        let shell = self.stores.shell.read(cx).shell.thread(thread);
        match shell
            .and_then(|s| s.workflow_run.as_ref())
            .and_then(|w| w.get("step"))
            .and_then(|s| s.as_str())
        {
            Some(step) => crate::i18n::t_ctx_with(
                "{step} · transcript",
                "tab: the agent thread of a workflow step",
                &[("step", step)],
            ),
            None => shell
                .map(|s| s.title.clone())
                .unwrap_or_else(|| t_ctx("Agent", "fallback title of a coding agent's thread")),
        }
    }

    /// Opens what the active tab shows on its own page, where it has the whole window.
    fn open_full(&self, env: &EnvId, tab: &PaneTab, cx: &mut App) -> bool {
        match tab {
            PaneTab::Thread {
                thread,
                env: thread_env,
            } => {
                if self.thread_open(env, thread_env.as_deref(), cx).0.is_none() {
                    return false;
                }
                self.stores.navigate(Route::Thread(thread.clone()), cx);
                true
            }
            PaneTab::Reference { .. } => {
                let Some(reference) = self.reference_of(env, tab) else {
                    return false;
                };
                if let Some(issue) = model::reference_issue(&reference.kind, &reference.address) {
                    let target = issue_reference(&issue);
                    let url = reference.url.clone();
                    crate::ui::right_panel::update(
                        &self.stores,
                        crate::state::ISSUES_PANEL,
                        cx,
                        |panel| panel.open_issue(&target, url.as_deref()),
                    );
                    self.stores.navigate(Route::Page(Page::Issues), cx);
                    return true;
                }
                if let Some(pull_request) =
                    model::reference_pull_request(&reference.kind, &reference.address)
                {
                    let target = pull_request_reference(&pull_request);
                    let url = reference.url.clone();
                    crate::ui::right_panel::update(
                        &self.stores,
                        crate::state::PULL_REQUESTS_PANEL,
                        cx,
                        |panel| panel.open_pull_request(&target, url.as_deref()),
                    );
                    self.stores.navigate(Route::Page(Page::PullRequests), cx);
                    return true;
                }
                false
            }
        }
    }

    fn can_open_full(&self, env: &EnvId, tab: &PaneTab, cx: &App) -> bool {
        match tab {
            PaneTab::Thread {
                env: thread_env, ..
            } => self.thread_open(env, thread_env.as_deref(), cx).0.is_some(),
            PaneTab::Reference { .. } => self.reference_of(env, tab).is_some_and(|r| {
                model::reference_issue(&r.kind, &r.address).is_some()
                    || model::reference_pull_request(&r.kind, &r.address).is_some()
            }),
        }
    }

    pub(super) fn render_pane(
        &mut self,
        page: &PageState,
        env: &EnvId,
        md: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        if let Some(run) = self.search.run.clone() {
            self.ensure_detail(env, &run, cx);
        }
        let pane = page.pane.clone();
        let active_index = pane.active_index();
        let active = pane.active().cloned();
        let muted = theme.muted_foreground;
        let foreground = theme.foreground;
        let tabs = h_flex()
            .id("workflows-pane-tabs")
            .mr_auto()
            .min_w_0()
            .gap(px(2.))
            .overflow_x_scroll()
            .children(pane.tabs.iter().enumerate().map(|(index, tab)| {
                let shown = Some(index) == active_index;
                let label: AnyElement = match tab {
                    PaneTab::Thread { thread, .. } => h_flex()
                        .min_w_0()
                        .gap(px(6.))
                        .child(
                            lucide(Lucide::Bot)
                                .size(px(12.))
                                .flex_none()
                                .text_color(if shown { foreground } else { muted }),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .child(self.thread_label(thread, cx)),
                        )
                        .into_any_element(),
                    PaneTab::Reference { kind, .. } => match self.reference_of(env, tab) {
                        None => div().truncate().child(kind.clone()).into_any_element(),
                        Some(reference) => h_flex()
                            .min_w_0()
                            .gap(px(6.))
                            .child(parts::reference_mark(&reference, cx))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .child(model::reference_label(&reference)),
                            )
                            .into_any_element(),
                    },
                };
                let (open_page, open_tab, open_state) = (page.clone(), tab.clone(), pane.clone());
                let (close_page, close_state) = (page.clone(), pane.clone());
                h_flex()
                    .id(SharedString::from(format!("workflows-pane-tab-{index}")))
                    .max_w(px(224.))
                    .min_w_0()
                    .flex_none()
                    .rounded(px(6.))
                    .tw_xs()
                    .map(|d| {
                        if shown {
                            d.bg(theme.muted).text_color(foreground)
                        } else {
                            d.text_color(muted).hover(move |s| s.text_color(foreground))
                        }
                    })
                    .child(
                        h_flex()
                            .id(SharedString::from(format!(
                                "workflows-pane-tab-open-{index}"
                            )))
                            .min_w_0()
                            .py_1()
                            .pl_2()
                            .pr_1()
                            .cursor_pointer()
                            .child(label)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.set_pane(&open_page, open_state.open(open_tab.clone()), cx)
                            })),
                    )
                    .child(
                        parts::button(
                            SharedString::from(format!("workflows-pane-tab-close-{index}")),
                            Some(lucide(Lucide::X)),
                            "",
                            Look::Ghost,
                            Size::IconXs,
                            true,
                            cx,
                        )
                        .tooltip(crate::ui::widgets::tip(t("Close tab")))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_pane(&close_page, close_state.close(index), cx)
                        })),
                    )
            }));
        let full = active
            .clone()
            .filter(|tab| self.can_open_full(env, tab, cx))
            .map(|tab| {
                let label = if matches!(tab, PaneTab::Thread { .. }) {
                    t("Open as a full thread")
                } else {
                    t("Open on its own page")
                };
                let env = env.clone();
                parts::button(
                    "workflows-pane-full",
                    Some(lucide(Lucide::Maximize2)),
                    "",
                    Look::Ghost,
                    Size::IconXs,
                    true,
                    cx,
                )
                .tooltip(crate::ui::widgets::tip(label))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_full(&env, &tab, cx);
                }))
            });
        let close_page = page.clone();
        let close = parts::button(
            "workflows-pane-close",
            Some(lucide(Lucide::X)),
            "",
            Look::Ghost,
            Size::IconXs,
            true,
            cx,
        )
        .tooltip(crate::ui::widgets::tip(t("Close the pane")))
        .on_click(
            cx.listener(move |this, _, _, cx| this.set_pane(&close_page, Default::default(), cx)),
        );
        let header = chrome::drag_area(h_flex().id("workflows-pane-header"))
            .h(px(chrome::top_bar()))
            .flex_none()
            .gap_1()
            .border_b_1()
            .border_color(theme.border)
            .pl_2()
            .pr(px(chrome::CONTROLS_RIGHT))
            .child(tabs.block_mouse_except_scroll())
            .children(full.map(|b| b.block_mouse_except_scroll()))
            .child(close.block_mouse_except_scroll());
        let body = match &active {
            None => div().into_any_element(),
            Some(PaneTab::Thread {
                thread,
                env: thread_env,
            }) => self.render_thread(env, thread, thread_env.as_deref(), window, cx),
            Some(tab @ PaneTab::Reference { .. }) => match self.reference_of(env, tab) {
                Some(reference) => self.render_reference(&reference, window, cx),
                None => {
                    self.pane.issue = None;
                    self.pane.pull_request = None;
                    let slot = self
                        .search
                        .run
                        .as_deref()
                        .and_then(|run| self.detail(env, run));
                    let text = slot.and_then(|s| s.error.clone()).unwrap_or_else(|| {
                        if slot.and_then(|s| s.detail.as_ref()).is_none() {
                            t("Loading…")
                        } else {
                            t("This run no longer lists it.")
                        }
                    });
                    div()
                        .p_3()
                        .tw_xs()
                        .text_color(theme.muted_foreground)
                        .child(text)
                        .into_any_element()
                }
            },
        };
        if !matches!(active, Some(PaneTab::Thread { .. }))
            && let Some((thread, _)) = self.pane.chat.take()
        {
            self.stores.release_side_thread(&thread, cx);
        }
        v_flex()
            .h_full()
            .min_h_0()
            .flex_none()
            .bg(theme.background)
            .map(|d| {
                if md {
                    d.w(relative(0.5))
                        .max_w(px(672.))
                        .border_l_1()
                        .border_color(theme.border)
                } else {
                    d.w_full()
                }
            })
            .child(header)
            .child(v_flex().flex_1().min_h_0().child(body))
            .into_any_element()
    }

    /// `WorkflowThreadPane`: an agent step's thread beside its run, composer included.
    fn render_thread(
        &mut self,
        env: &EnvId,
        thread: &str,
        thread_env: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        self.pane.issue = None;
        self.pane.pull_request = None;
        let (reachable, _) = self.thread_open(env, thread_env, cx);
        let shell = self.stores.shell.read(cx).shell.thread(thread).is_some();
        if reachable.is_none() || !shell {
            if let Some((held, _)) = self.pane.chat.take() {
                self.stores.release_side_thread(&held, cx);
            }
            let target = reachable.unwrap_or_else(|| env.clone());
            let loaded = self
                .stores
                .shell
                .read(cx)
                .shell
                .threads
                .iter()
                .any(|t| t.environment_id == target)
                || self
                    .stores
                    .shell
                    .read(cx)
                    .shell
                    .projects
                    .iter()
                    .any(|p| p.environment_id == target);
            return div()
                .p_3()
                .tw_xs()
                .text_color(theme.muted_foreground)
                .child(if loaded {
                    t("This thread is no longer there.")
                } else {
                    t("Loading the thread…")
                })
                .into_any_element();
        }
        if self
            .pane
            .chat
            .as_ref()
            .is_none_or(|(held, _)| held != thread)
        {
            if let Some((held, _)) = self.pane.chat.take() {
                self.stores.release_side_thread(&held, cx);
            }
            let store = self.stores.open_side_thread(thread, cx);
            let thread_id = thread.to_owned();
            let composer =
                cx.new(|cx| ComposerView::for_thread(thread_id, store.clone(), window, cx));
            let chat = cx.new(|cx| ChatView::embedded(composer, store, window, cx));
            self.pane.chat = Some((thread.to_owned(), chat));
        }
        let chat = self
            .pane
            .chat
            .as_ref()
            .map(|(_, chat)| chat.clone())
            .unwrap();
        div()
            .flex_1()
            .min_h_0()
            .size_full()
            .child(chat.cached(StyleRefinement::default().size_full()))
            .into_any_element()
    }

    /// `WorkflowReferencePanel`: the Issues or Pull requests page's own view of it, or what the
    /// run knows of a kind this client does not.
    fn render_reference(
        &mut self,
        reference: &Reference,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let key = format!("{}:{}", reference.kind, reference.key);
        if let Some(issue) = model::reference_issue(&reference.kind, &reference.address) {
            self.pane.pull_request = None;
            if self
                .pane
                .issue
                .as_ref()
                .is_none_or(|(held, _)| *held != key)
            {
                let target = issue_reference(&issue);
                let view =
                    cx.new(|cx| IssueDetailView::new(target, String::new(), None, window, cx));
                self.pane.issue = Some((key.clone(), view));
            }
            let view = self.pane.issue.as_ref().map(|(_, v)| v.clone()).unwrap();
            return div()
                .flex_1()
                .min_h_0()
                .size_full()
                .child(view.cached(StyleRefinement::default().size_full()))
                .into_any_element();
        }
        if let Some(pull_request) =
            model::reference_pull_request(&reference.kind, &reference.address)
        {
            self.pane.issue = None;
            if self
                .pane
                .pull_request
                .as_ref()
                .is_none_or(|(held, _)| *held != key)
            {
                let target = pull_request_reference(&pull_request);
                let view = cx.new(|cx| {
                    PullRequestDetailView::new(
                        target,
                        Placement::default(),
                        Tab::Summary,
                        window,
                        cx,
                    )
                });
                self.pane.pull_request = Some((key.clone(), view));
            }
            let view = self
                .pane
                .pull_request
                .as_ref()
                .map(|(_, v)| v.clone())
                .unwrap();
            return div()
                .flex_1()
                .min_h_0()
                .size_full()
                .child(view.cached(StyleRefinement::default().size_full()))
                .into_any_element();
        }
        self.pane.issue = None;
        self.pane.pull_request = None;
        let title = if reference.title.is_empty() {
            model::reference_label(reference)
        } else {
            reference.title.clone()
        };
        let url = reference.url.clone();
        v_flex()
            .gap_2()
            .p_4()
            .child(
                div()
                    .tw_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .whitespace_normal()
                    .child(title),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap(px(6.))
                    .tw_xs()
                    .text_color(theme.muted_foreground)
                    .child(parts::reference_mark(reference, cx))
                    .child(reference.kind.clone())
                    .when_some(reference.state.clone(), |d, state| {
                        d.child("·").child(state)
                    }),
            )
            .children(url.map(|url| {
                h_flex().child(
                    parts::button(
                        "workflows-reference-open",
                        None,
                        crate::i18n::t_jsx("Open"),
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
                    .on_click(move |_, _, cx| cx.open_url(&url)),
                )
            }))
            .into_any_element()
    }
}

fn issue_reference(issue: &model::IssueRef) -> crate::model::issue_detail::Reference {
    crate::model::issue_detail::Reference {
        project_id: issue.project_id.clone(),
        tracker: issue.tracker.clone(),
        host: issue.host.clone(),
        scope: issue.scope.clone(),
        key: issue.key.clone(),
    }
}

fn pull_request_reference(
    pull_request: &model::PullRequestRef,
) -> crate::model::change_request::Reference {
    crate::model::change_request::Reference {
        project_id: pull_request.project_id.clone(),
        host: pull_request.host.clone(),
        repository: pull_request.repository.clone(),
        number: pull_request.number,
    }
}
