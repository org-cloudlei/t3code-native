//! Work handed to an agent (`PullRequestDetailPanel`'s `startAsk`, `startHandoff`,
//! `addCommentToChat`, `PullRequestCheckoutMenu`): a question or a fix goes into the composer
//! of the thread this panel sits beside, or a new draft in the project. A fix from a page first
//! checks the pull request out (`git.preparePullRequestThread`) and starts the draft there.

use super::PullRequestDetailView;
use crate::model::pr_review::{self as logic, Finding, Handoff, Subject};
use crate::model::vcs::EnvMode;
use crate::i18n::{t, t_ctx, t_with};
use crate::state::{Route, Toast};
use crate::ui::composer::ComposerView;
use gpui_kit::*;
use serde_json::{Value, json};

impl PullRequestDetailView {
    /// `composerDraftTarget`: the thread whose composer a hand-off goes to, when this panel shows
    /// that thread's pull request.
    pub(super) fn attach_target(&self, cx: &App) -> Option<String> {
        self.in_thread(cx).then(|| self.placement.thread_id.clone()).flatten()
    }

    /// Writes the hand-off into the composer for `route` (`writeHandoffToComposer`).
    fn write_to_composer(&self, route: Route, handoff: &Handoff, window: &mut Window, cx: &mut App) -> bool {
        let Some(composer) = ComposerView::main(cx) else { return false };
        let records = handoff.contexts.iter().map(logic::ReviewContext::composer_entry).collect();
        composer.update(cx, |composer, cx| composer.write_handoff(&route, &handoff.prompt, records, window, cx));
        true
    }

    /// `startAsk`: a question about the pull request, in this thread or a new one.
    pub(super) fn start_ask(&mut self, handoff: Handoff, window: &mut Window, cx: &mut Context<Self>) {
        let Some(detail) = self.detail(cx) else { return };
        if self.handoff.is_some() {
            return;
        }
        let term = crate::model::change_request::term(&detail.provider);
        let description = if handoff.prompt.is_empty() {
            t_with(
                "The {term, select, mr {merge request} cr {change request} other {pull request}} is in the composer. Type your question, then send.",
                &[("term", term.kind())],
            )
        } else {
            t("The question is in the composer. Read it over, then send.")
        };
        self.menus.close();
        if let Some(thread) = self.attach_target(cx) {
            self.write_to_composer(Route::Thread(thread), &handoff, window, cx);
            self.stores.show_toast(Toast::success(t("Added to the composer")).description(description), cx);
            return;
        }
        let route = Route::Draft { project_id: Some(self.acting_project(&detail, cx)) };
        self.stores.navigate(route.clone(), cx);
        if self.write_to_composer(route, &handoff, window, cx) {
            self.stores.show_toast(Toast::success(t("Asked in a thread")).description(description), cx);
        } else {
            self.stores.show_toast(
                Toast::error(t("Could not open a thread")).description(t("Try again from the project, or open a thread first.")),
                cx,
            );
        }
        cx.notify();
    }

    pub(super) fn ask_about(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(detail) = self.detail(cx) else { return };
        self.start_ask(logic::ask_handoff(&Subject::of(&detail)), window, cx);
    }

    pub(super) fn explain(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(detail) = self.detail(cx) else { return };
        self.start_ask(logic::explain_handoff(&Subject::of(&detail)), window, cx);
    }

    /// `canFixFindings`: a composer beside the panel, or a checkout to prepare.
    pub(super) fn can_fix(&self, cx: &App) -> bool {
        self.attach_target(cx).is_some() || self.detail(cx).is_some_and(|d| !self.checkout_root(&d, cx).is_empty())
    }

    pub(super) fn fix_findings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(detail) = self.detail(cx) else { return };
        let activity = self.slot(cx).and_then(|s| s.activity.clone()).unwrap_or_default();
        let checks = if self.checks_stale(cx) { Vec::new() } else { self.slot(cx).map(|s| s.checks()).unwrap_or_default() };
        let handoff = logic::fix_findings_handoff(
            &Subject::of(&detail),
            &activity.review_threads,
            &activity.comments,
            &checks,
            activity.comments_truncated,
            self.attach_target(cx).is_some(),
        );
        self.start_handoff("findings".into(), Some(handoff), "worktree", window, cx);
    }

    pub(super) fn fix_finding(&mut self, finding: Finding, window: &mut Window, cx: &mut Context<Self>) {
        let Some(detail) = self.detail(cx) else { return };
        let key = finding.key();
        let handoff = logic::fix_finding_handoff(&Subject::of(&detail), &finding, self.attach_target(cx).is_some());
        self.start_handoff(key, Some(handoff), "worktree", window, cx);
    }

    pub(super) fn resolve_conflicts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(detail) = self.detail(cx) else { return };
        let prompt = logic::resolve_conflicts_prompt(&Subject::of(&detail), self.attach_target(cx).is_some());
        self.start_handoff("conflicts".into(), Some(Handoff { prompt, contexts: Vec::new() }), "worktree", window, cx);
    }

    pub(super) fn checkout(&mut self, mode: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        self.menus.close();
        self.start_handoff(format!("checkout:{mode}"), None, mode, window, cx);
    }

    /// `startHandoff`: beside a composer the task goes there; otherwise the pull request is
    /// checked out and a draft opens on it with the task.
    fn start_handoff(&mut self, kind: String, task: Option<Handoff>, mode: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(detail) = self.detail(cx) else { return };
        if self.handoff.is_some() {
            return;
        }
        self.menus.close();
        if let (Some(thread), Some(task)) = (self.attach_target(cx), task.as_ref()) {
            self.write_to_composer(Route::Thread(thread), task, window, cx);
            self.stores.show_toast(
                Toast::success(t("Added to the composer")).description(t("The task is in the composer. Read it over, then send.")),
                cx,
            );
            return;
        }
        let checkout_root = self.checkout_root(&detail, cx);
        if checkout_root.is_empty() {
            return;
        }
        let term = crate::model::change_request::term(&detail.provider);
        self.handoff = Some(kind);
        let loading = self
            .stores
            .show_toast(
                Toast::loading(t_with(
                    "Preparing the {term, select, mr {merge request} cr {change request} other {pull request}} checkout...",
                    &[("term", term.kind())],
                ))
                .sticky(),
                cx,
            );
        let project_id = self.acting_project(&detail, cx);
        let env = self.acting_env_id(&detail, cx);
        let input = json!({"cwd": checkout_root, "reference": detail.url, "mode": mode});
        let view = cx.entity().downgrade();
        let handle = window.window_handle();
        super::store::call_on(
            &env,
            "git.preparePullRequestThread",
            input,
            move |result, cx| {
                let _ = handle.update(cx, |_, window, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.handoff = None;
                        this.stores.close_toast(loading, cx);
                        let prepared = match result {
                            Ok(value) => value,
                            Err(error) => {
                                this.stores.show_toast(
                                    Toast::error(t_with(
                                        "Could not prepare the {term, select, mr {merge request} cr {change request} other {pull request}} checkout",
                                        &[("term", term.kind())],
                                    ))
                                    .description(super::store::readable_failure(
                                        &error,
                                        &t("Check that the branch still exists and is not checked out elsewhere, then try again."),
                                    )),
                                    cx,
                                );
                                cx.notify();
                                return;
                            }
                        };
                        let branch = prepared.get("branch").and_then(Value::as_str).map(str::to_owned);
                        let worktree = prepared.get("worktreePath").and_then(Value::as_str).map(str::to_owned);
                        let on_head = prepared.get("isOnPullRequestHead").and_then(Value::as_bool) != Some(false);
                        // The draft runs in the checkout until its first send makes it a thread.
                        crate::ui::details::workspace::update_draft(
                            &project_id,
                            |draft| {
                                draft.env_mode = Some(if worktree.is_some() { EnvMode::Worktree } else { EnvMode::Local });
                                draft.branch = branch.clone();
                                draft.worktree_path = worktree.clone();
                            },
                            cx,
                        );
                        let route = Route::Draft { project_id: Some(project_id.clone()) };
                        this.stores.navigate(route.clone(), cx);
                        let off_head = || {
                            Toast::warning(t("Checked out, but not confirmed on the latest commit")).description(t_with(
                                "This checkout could not be confirmed at the {term, select, mr {merge request} cr {change request} other {pull request}}'s latest commit, so its code may differ. Local commits or uncommitted work keep a checkout where it is.",
                                &[("term", term.kind())],
                            ))
                        };
                        let toast = match &task {
                            Some(task) => {
                                this.write_to_composer(route, task, window, cx);
                                if on_head {
                                    Toast::success(t("Checkout ready"))
                                        .description(t("The task is in the composer. Read it over, then send."))
                                } else {
                                    off_head()
                                }
                            }
                            None if !on_head => off_head(),
                            None if mode == "local" => Toast::success(t("Checked out here")).description(t_with(
                                "This repository is on the {term, select, mr {merge request} cr {change request} other {pull request}}'s branch, with a thread open on it.",
                                &[("term", term.kind())],
                            )),
                            None => Toast::success(t("Checked out")).description(t_with(
                                "The {term, select, mr {merge request} cr {change request} other {pull request}} is in its own worktree, with a thread open on it.",
                                &[("term", term.kind())],
                            )),
                        };
                        this.stores.show_toast(toast, cx);
                        cx.notify();
                    });
                });
            },
            cx,
        );
        cx.notify();
    }

    /// `addCommentToChat`: a remark, with its pull request, into the composer beside the panel.
    pub(super) fn add_to_chat(
        &mut self,
        thread: Option<crate::model::change_request::ReviewThread>,
        comment: crate::model::change_request::Comment,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(detail), Some(target)) = (self.detail(cx), self.attach_target(cx)) else { return };
        let subject = Subject::of(&detail);
        // A remark on a line travels as its whole conversation, the way fixing one does.
        let activity = self.slot(cx).and_then(|s| s.activity.clone()).unwrap_or_default();
        let thread = thread.or_else(|| {
            activity
                .review_threads
                .iter()
                .find(|t| t.comments.iter().any(|c| c.id == comment.id))
                .cloned()
        });
        let Some(context) = logic::comment_context(&subject, thread.as_ref(), &comment) else { return };
        let handoff = Handoff { prompt: String::new(), contexts: vec![logic::pull_request_context(&subject), context] };
        self.write_to_composer(Route::Thread(target), &handoff, window, cx);
        self.stores.show_toast(Toast::success(t("Added to the composer")), cx);
    }

    /// `pullRequestHandoffLabels`.
    pub(super) fn handoff_labels(&self, cx: &App) -> (String, String, String) {
        let fix = || t_ctx("Fix", "verb, fix a review finding");
        if self.attach_target(cx).is_some() {
            (fix(), t("Fix in this thread"), t("Fix findings in this thread"))
        } else {
            (t("Fix in a thread"), fix(), t("Fix findings in a thread"))
        }
    }
}
