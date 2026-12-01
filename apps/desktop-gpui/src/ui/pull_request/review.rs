//! Reviewing: the pending line comments and unsent summaries (`pullRequestReviewStore.ts`),
//! and the floating composer (`PullRequestComposer.tsx`) with its comment form
//! (`PullRequestCommentForm.tsx`) and review form (`PullRequestReviewForm.tsx`).

use super::textarea::TextareaEvent;
use super::{PullRequestDetailView, parts};
use crate::model::change_request::{Detail, Reference, term};
use crate::model::pr_review::{self as logic, PendingComment};
use crate::i18n::{t, t_ctx, t_with};
use crate::state::{Stores, Toast};
use crate::ui::dialog::Variant;
use crate::ui::popup;
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::HashMap;

/// The web's local storage key; kept in the preferences file here.
const STORAGE_KEY: &str = "t3code:pull-request-review-drafts:v1";

/// `pullRequestReviewKey`.
pub fn review_key(reference: &Reference) -> String {
    json!([
        reference.project_id,
        reference.host.as_ref().map(|h| h.to_lowercase()),
        reference.repository.to_lowercase(),
        reference.number
    ])
    .to_string()
}

/// `usePullRequestReviewStore`: what a review will send, per pull request, kept across restarts.
#[derive(Default)]
pub struct ReviewDrafts {
    pub drafts: HashMap<String, Vec<PendingComment>>,
    pub summaries: HashMap<String, String>,
}

struct Global(Entity<ReviewDrafts>);

impl gpui_kit::Global for Global {}

pub fn drafts(cx: &mut App) -> Entity<ReviewDrafts> {
    if let Some(global) = cx.try_global::<Global>() {
        return global.0.clone();
    }
    let stored = Stores::get(cx).prefs.read(cx).prefs.client.get(STORAGE_KEY).cloned().unwrap_or(Value::Null);
    let mut state = ReviewDrafts::default();
    if let Some(map) = stored.get("drafts").and_then(Value::as_object) {
        for (key, comments) in map {
            let valid: Vec<PendingComment> = crate::model::decode_list(Some(comments));
            if !valid.is_empty() {
                state.drafts.insert(key.clone(), valid);
            }
        }
    }
    if let Some(map) = stored.get("summaries").and_then(Value::as_object) {
        for (key, body) in map {
            if let Some(body) = body.as_str() {
                state.summaries.insert(key.clone(), body.to_owned());
            }
        }
    }
    let entity = cx.new(|_| state);
    cx.set_global(Global(entity.clone()));
    entity
}

impl ReviewDrafts {
    pub fn pending(&self, key: &str) -> &[PendingComment] {
        self.drafts.get(key).map_or(&[], Vec::as_slice)
    }

    pub fn add(&mut self, key: &str, comment: PendingComment, cx: &mut Context<Self>) {
        self.drafts.entry(key.to_owned()).or_default().push(comment);
        self.persist(cx);
    }

    pub fn remove(&mut self, key: &str, ids: &[String], cx: &mut Context<Self>) {
        if let Some(list) = self.drafts.get_mut(key) {
            list.retain(|c| !ids.contains(&c.id));
            if list.is_empty() {
                self.drafts.remove(key);
            }
        }
        self.persist(cx);
    }

    pub fn clear(&mut self, key: &str, cx: &mut Context<Self>) {
        self.drafts.remove(key);
        self.persist(cx);
    }

    /// Summaries change with every keystroke; they reach the file when the composer closes.
    pub fn set_summary(&mut self, key: &str, body: String) {
        if body.is_empty() {
            self.summaries.remove(key);
        } else {
            self.summaries.insert(key.to_owned(), body);
        }
    }

    /// `clearSummary`: edits made while the review was sent stay.
    pub fn clear_summary(&mut self, key: &str, submitted: &str, cx: &mut Context<Self>) {
        if self.summaries.get(key).map(String::as_str) == Some(submitted) {
            self.summaries.remove(key);
        }
        self.persist(cx);
    }

    pub fn persist(&mut self, cx: &mut Context<Self>) {
        let value = json!({"drafts": self.drafts, "summaries": self.summaries});
        Stores::get(cx).prefs.update(cx, |prefs, cx| {
            prefs.update(
                |p| {
                    p.client.insert(STORAGE_KEY.into(), value);
                },
                cx,
            )
        });
        cx.notify();
    }
}

/// `nextPendingReviewCommentId`.
pub fn next_pending_id() -> String {
    format!("pending-review-comment-{}", crate::client::new_id())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Comment,
    Review,
}

impl PullRequestDetailView {
    pub(super) fn review_key(&self) -> String {
        review_key(&self.reference)
    }

    pub(super) fn pending_comments(&self, cx: &App) -> Vec<PendingComment> {
        self.drafts.read(cx).pending(&self.review_key()).to_vec()
    }

    pub(super) fn on_comment_field(&mut self, event: &TextareaEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            TextareaEvent::Change => cx.notify(),
            TextareaEvent::Submit => self.post_comment(None, window, cx),
            TextareaEvent::Cancel => {
                self.close_composer(cx);
            }
        }
    }

    pub(super) fn on_review_field(&mut self, event: &TextareaEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            TextareaEvent::Change => {
                let key = self.review_key();
                let text = self.review_field.read(cx).value(cx);
                self.drafts.update(cx, |drafts, _| drafts.set_summary(&key, text));
                cx.notify();
            }
            TextareaEvent::Submit => self.submit_review(window, cx),
            TextareaEvent::Cancel => self.close_composer(cx),
        }
    }

    pub(super) fn close_composer(&mut self, cx: &mut Context<Self>) {
        self.composer_open = false;
        self.menus.close();
        self.drafts.update(cx, |drafts, cx| drafts.persist(cx));
        cx.notify();
    }

    /// Opening picks the review when one is under way (`reviewStarted`).
    pub(super) fn open_composer(&mut self, mode: Option<Mode>, window: &mut Window, cx: &mut Context<Self>) {
        let key = self.review_key();
        let started = {
            let drafts = self.drafts.read(cx);
            !drafts.pending(&key).is_empty() || drafts.summaries.get(&key).is_some_and(|s| !s.trim().is_empty())
        };
        self.composer_mode = mode.unwrap_or(if started { Mode::Review } else { Mode::Comment });
        self.composer_open = true;
        let summary = self.drafts.read(cx).summaries.get(&key).cloned().unwrap_or_default();
        if self.review_field.read(cx).value(cx) != summary {
            self.review_field.update(cx, |field, cx| field.set_value(summary, window, cx));
        }
        self.focus_composer(window, cx);
        cx.notify();
    }

    fn focus_composer(&self, window: &mut Window, cx: &mut App) {
        match self.composer_mode {
            Mode::Comment => self.comment_field.update(cx, |field, cx| field.focus(window, cx)),
            Mode::Review => self.review_field.update(cx, |field, cx| field.focus(window, cx)),
        }
    }

    /// `PullRequestCommentForm.submit`, with the close or reopen it may carry.
    pub(super) fn post_comment(&mut self, close: Option<&'static str>, window: &mut Window, cx: &mut Context<Self>) {
        let body = self.comment_field.read(cx).value(cx).trim().to_owned();
        let busy = self.comment_submitting.is_some() || self.slot(cx).is_some_and(|s| s.action.is_some());
        if body.is_empty() || busy {
            return;
        }
        self.comment_submitting = Some(close.unwrap_or("comment"));
        self.comment_field.update(cx, |field, cx| field.set_disabled(true, cx));
        let reference = self.reference.clone();
        let view = cx.entity().downgrade();
        let field = self.comment_field.clone();
        let handle = window.window_handle();
        self.store.update(cx, |store, cx| {
            store.comment(
                &reference,
                body,
                move |ok, cx| {
                    let _ = handle.update(cx, |_, window, cx| {
                        field.update(cx, |field, cx| {
                            field.set_disabled(false, cx);
                            if ok {
                                field.set_value("", window, cx);
                            }
                        });
                    });
                    let _ = view.update(cx, |this, cx| {
                        this.comment_submitting = None;
                        if ok {
                            this.composer_open = false;
                            if let Some(action) = close {
                                this.perform(action, None, cx);
                            }
                        }
                        cx.notify();
                    });
                },
                cx,
            )
        });
        cx.notify();
    }

    /// `PullRequestReviewForm.submit`: the review, pinned to the head on screen.
    pub(super) fn submit_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(detail) = self.detail(cx) else { return };
        let verdicts = verdicts(&detail);
        let Some(verdict) = self.selected_verdict(&verdicts) else { return };
        let key = self.review_key();
        let comments = self.pending_comments(cx);
        let body = self.review_field.read(cx).value(cx);
        let required = logic::summary_required(&detail.provider, &verdict);
        if self.review_pending || !logic::can_submit_review(&verdict, &body, comments.len(), required) {
            return;
        }
        self.review_pending = true;
        let mut input = self.reference.with(json!({
            "verdict": verdict,
            "body": body,
            "comments": comments.iter().map(PendingComment::draft).collect::<Vec<_>>(),
        }));
        if let Some(head) = self.shown_head(&detail) {
            input["expectedHeadSha"] = json!(head);
        }
        let ids: Vec<String> = comments.iter().map(|c| c.id.clone()).collect();
        let provider = detail.provider.clone();
        let view = cx.entity().downgrade();
        let handle = window.window_handle();
        super::store::call(
            "pullRequests.submitReview",
            input,
            move |result, cx| {
                let _ = handle.update(cx, |_, window, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.review_pending = false;
                        match result {
                            Err(error) => {
                                this.stores.show_toast(
                                    Toast::error(t("The review could not be submitted")).description(super::store::readable_failure(
                                        &error,
                                        &t("The host refused the review. Your draft is still here to try again."),
                                    )),
                                    cx,
                                );
                            }
                            Ok(_) => {
                                this.drafts.update(cx, |drafts, cx| {
                                    drafts.remove(&key, &ids, cx);
                                    drafts.clear_summary(&key, &body, cx);
                                });
                                let left = this.drafts.read(cx).summaries.get(&key).cloned().unwrap_or_default();
                                this.review_field.update(cx, |field, cx| field.set_value(left, window, cx));
                                this.stores.show_toast(Toast::success(logic::verdict_sent(&verdict, &provider)), cx);
                                this.composer_open = false;
                            }
                        }
                        // A refusal usually means new commits, so show what the host has now.
                        this.refresh(cx);
                        cx.notify();
                    });
                });
            },
            cx,
        );
        cx.notify();
    }

    fn selected_verdict(&self, offered: &[String]) -> Option<String> {
        offered
            .iter()
            .find(|v| self.verdict.as_deref() == Some(v.as_str()))
            .or_else(|| offered.first())
            .cloned()
    }

    /// `PullRequestComposer`: the glass button and, open, its comment and review forms.
    pub(super) fn render_composer(&mut self, detail: &Detail, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let can_comment = detail.capabilities.comment && detail.viewer_permissions.comment;
        let verdicts = verdicts(detail);
        if !can_comment && verdicts.is_empty() {
            return None;
        }
        let theme = cx.theme().clone();
        let term = [("term", term(&detail.provider).kind())];
        let pending = self.pending_comments(cx);
        let key = self.review_key();
        let comment_placeholder = t("Leave a comment");
        self.comment_field.update(cx, |field, cx| field.sync_placeholder(comment_placeholder, window, cx));
        let summary_started = self.drafts.read(cx).summaries.get(&key).is_some_and(|s| !s.trim().is_empty());
        let review_started = !pending.is_empty() || summary_started;
        let mode = if !can_comment {
            Mode::Review
        } else if verdicts.is_empty() {
            Mode::Comment
        } else {
            self.composer_mode
        };
        let trigger_label = if !pending.is_empty() {
            t_with(
                "{count, plural, one {Review {term, select, mr {merge request} cr {change request} other {pull request}}, {count} comment pending} other {Review {term, select, mr {merge request} cr {change request} other {pull request}}, {count} comments pending}}",
                &[("count", &crate::i18n::number(pending.len())), term[0]],
            )
        } else if review_started || !can_comment {
            t_with("Review {term, select, mr {merge request} cr {change request} other {pull request}}", &term)
        } else {
            t_with("Comment on {term, select, mr {merge request} cr {change request} other {pull request}}", &term)
        };
        let info = crate::theme::extra(cx).info_foreground;
        let trigger = div()
            .id("pr-composer-trigger")
            .relative()
            .size(px(32.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(8.))
            .border_1()
            .border_color(popup::glass_border(cx))
            .map(|d| popup::glass_backdrop(d, cx))
            .cursor_pointer()
            .tooltip(tip(trigger_label))
            .child(lucide(Lucide::MessageSquare).size(px(16.)).text_color(theme.foreground))
            .when(!pending.is_empty(), |d| {
                d.child(
                    div()
                        .absolute()
                        .top(px(-4.))
                        .right(px(-4.))
                        .h(px(14.))
                        .min_w(px(14.))
                        .px_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .bg(info)
                        .text_size(px(9.))
                        .line_height(px(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(gpui_kit::white())
                        .child(pending.len().to_string()),
                )
            })
            .on_click(cx.listener(|this, _, window, cx| {
                if this.composer_open {
                    this.close_composer(cx);
                } else {
                    this.open_composer(None, window, cx);
                }
            }));
        let form = self.composer_open.then(|| {
            let header_left: AnyElement = if can_comment && !verdicts.is_empty() {
                let review_label: SharedString = if pending.is_empty() {
                    t_ctx("Review", "noun, composer mode").into()
                } else {
                    t_with("Review ({count})", &[("count", &crate::i18n::number(pending.len()))]).into()
                };
                super::editing::segmented(
                    "pr-composer-mode",
                    vec![crate::i18n::t_jsx_ctx("Comment", "noun, composer mode").into(), review_label],
                    usize::from(mode == Mode::Review),
                    true,
                    cx.listener(|this, index: &usize, window, cx| {
                        this.composer_mode = if *index == 1 { Mode::Review } else { Mode::Comment };
                        this.focus_composer(window, cx);
                        cx.notify();
                    }),
                    cx,
                )
                .into_any_element()
            } else {
                div()
                    .tw_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(if mode == Mode::Review {
                        t_with("Review {term, select, mr {merge request} cr {change request} other {pull request}}", &term)
                    } else {
                        t_with("Comment on {term, select, mr {merge request} cr {change request} other {pull request}}", &term)
                    })
                    .into_any_element()
            };
            let review_pending = self.review_pending;
            let body = match mode {
                Mode::Review => self.render_review_form(detail, &verdicts, pending.len(), window, cx),
                Mode::Comment => self.render_comment_form(detail, cx),
            };
            popup::surface(cx)
                .absolute()
                .bottom(px(40.))
                .right_0()
                .w(px(384.))
                .p_4()
                .gap_0()
                .occlude()
                .child(
                    h_flex()
                        .mb_3()
                        .justify_between()
                        .gap_2()
                        .child(header_left)
                        .child(
                            h_flex()
                                .gap_1()
                                .when(mode == Mode::Review && !pending.is_empty(), |d| {
                                    d.child(
                                        parts::icon_xs_path("pr-composer-discard", "icons/trash-2.svg", Variant::Ghost, cx)
                                            .tooltip(tip(t("Discard pending line comments")))
                                            .when(!review_pending, |b| {
                                                b.on_click(cx.listener(|this, _, _, cx| {
                                                    let key = this.review_key();
                                                    this.drafts.update(cx, |drafts, cx| drafts.clear(&key, cx));
                                                }))
                                            }),
                                    )
                                })
                                .child(
                                    parts::icon_xs("pr-composer-close", Lucide::X, Variant::Ghost, cx)
                                        .tooltip(tip(t("Close composer")))
                                        .on_click(cx.listener(|this, _, _, cx| this.close_composer(cx))),
                                ),
                        ),
                )
                .child(body)
        });
        let menus = self.render_verdict_menu(&verdicts, window, cx);
        Some(
            div()
                .absolute()
                .right_4()
                .bottom_3()
                // The cards under the button must not take its presses or hovers.
                .occlude()
                .child(trigger)
                .children(form)
                .children(menus)
                .into_any_element(),
        )
    }

    fn render_comment_form(&mut self, detail: &Detail, cx: &mut Context<Self>) -> AnyElement {
        let submitting = self.comment_submitting;
        let busy = submitting.is_some() || self.slot(cx).is_some_and(|s| s.action.is_some());
        let empty = self.comment_field.read(cx).value(cx).trim().is_empty();
        let disabled = busy || empty;
        let follow_up = if detail.state == "open" && detail.can("close") {
            Some("close")
        } else if detail.state == "closed" && detail.can("reopen") {
            Some("reopen")
        } else {
            None
        };
        let armed = self.armed == Some("composer-close");
        v_flex()
            .gap_2()
            .child(self.comment_field.clone())
            .child(
                h_flex()
                    .flex_wrap()
                    .justify_end()
                    .gap_2()
                    .children(follow_up.map(|action| {
                        let close = action == "close";
                        let label = match (close, submitting) {
                            (true, Some("close")) => t("Closing..."),
                            (true, _) if armed => t("Confirm close?"),
                            (true, _) => t("Close with comment"),
                            (false, Some("reopen")) => t("Reopening..."),
                            (false, _) => t("Reopen with comment"),
                        };
                        parts::xs_button(
                            "pr-composer-follow-up",
                            Some(if close { Lucide::GitPullRequestClosed } else { Lucide::GitPullRequestArrow }),
                            label,
                            if close { Variant::DestructiveOutline } else { Variant::Outline },
                            !disabled,
                            cx,
                        )
                        // The longest label holds the width, so the confirming press lands on it.
                        .when(close, |b| b.min_w(px(146.)).justify_center())
                        .when(!disabled, |b| {
                            b.on_click(cx.listener(move |this, _, window, cx| {
                                if !close {
                                    this.post_comment(Some("reopen"), window, cx);
                                } else if this.armed == Some("composer-close") {
                                    this.armed = None;
                                    this._disarm = None;
                                    this.post_comment(Some("close"), window, cx);
                                } else {
                                    // `useInlineActionConfirm`: the first press arms.
                                    this.confirm("composer-close", |_, _| {}, cx);
                                }
                            }))
                        })
                    }))
                    .child(
                        parts::xs_button(
                            "pr-composer-send",
                            Some(Lucide::Send),
                            if submitting == Some("comment") { t("Posting...") } else { t_ctx("Comment", "verb, submit button") },
                            Variant::Outline,
                            !disabled,
                            cx,
                        )
                        .when(!disabled, |b| b.on_click(cx.listener(|this, _, window, cx| this.post_comment(None, window, cx)))),
                    ),
            )
            .into_any_element()
    }

    fn render_review_form(
        &mut self,
        detail: &Detail,
        verdicts: &[String],
        pending: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let selected = self.selected_verdict(verdicts);
        let required = selected.as_deref().is_some_and(|v| logic::summary_required(&detail.provider, v));
        let placeholder = t(logic::review_placeholder(selected.as_deref(), pending, required));
        self.review_field.update(cx, |field, cx| field.sync_placeholder(placeholder, window, cx));
        let body = self.review_field.read(cx).value(cx);
        let busy = self.review_pending;
        let can = selected
            .as_deref()
            .is_some_and(|v| logic::can_submit_review(v, &body, pending, required));
        let open = self.menus.is_open("pr-verdict");
        let accent = theme.accent;
        let verdict_icon = |verdict: &str| match verdict {
            "approve" => Lucide::Check,
            "request-changes" => Lucide::CircleX,
            _ => Lucide::MessageSquare,
        };
        v_flex()
            .child(self.review_field.clone())
            .child(
                h_flex()
                    .mt_2()
                    .flex_wrap()
                    .justify_end()
                    .gap_2()
                    .when(verdicts.len() > 1, |d| {
                        let verdict = selected.clone().unwrap_or_default();
                        d.child(
                            parts::xs_button("pr-verdict-trigger", None, "", Variant::Outline, !busy, cx)
                                .relative()
                                .when(open, |b| b.bg(accent))
                                .child(
                                    h_flex()
                                        .gap(px(6.))
                                        .child(lucide(verdict_icon(&verdict)).size(px(12.)).text_color(theme.muted_foreground))
                                        .child(logic::verdict_label(&verdict)),
                                )
                                .child(lucide(Lucide::ChevronDown).size(px(14.)).text_color(theme.muted_foreground.opacity(0.7)))
                                .child(self.menus.anchors.recorder("pr-verdict"))
                                .when(!busy, |b| {
                                    b.on_click(cx.listener(|this, _, _, cx| {
                                        this.menus.toggle("pr-verdict");
                                        cx.notify();
                                    }))
                                }),
                        )
                    })
                    .child(
                        parts::xs_button(
                            "pr-review-submit",
                            None,
                            if busy { t("Submitting...") } else { t("Submit review") },
                            Variant::Primary,
                            !busy && can,
                            cx,
                        )
                        .when(!busy && can, |b| b.on_click(cx.listener(|this, _, window, cx| this.submit_review(window, cx)))),
                    ),
            )
            .into_any_element()
    }

    /// The verdict `Select`, opening above its trigger.
    fn render_verdict_menu(&self, verdicts: &[String], window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.menus.is_open("pr-verdict") || !self.composer_open {
            return None;
        }
        let target = self.menus.anchors.get("pr-verdict")?;
        let selected = self.selected_verdict(verdicts);
        let theme = cx.theme().clone();
        let mut panel = crate::ui::pages::menu_panel(160., cx);
        for verdict in verdicts {
            let checked = selected.as_deref() == Some(verdict.as_str());
            let pick = verdict.clone();
            let icon = match verdict.as_str() {
                "approve" => Lucide::Check,
                "request-changes" => Lucide::CircleX,
                _ => Lucide::MessageSquare,
            };
            panel = panel.child(
                crate::ui::pages::item(SharedString::from(format!("pr-verdict-{verdict}")), false, true, cx)
                    .child(crate::ui::pages::check_slot(checked, cx))
                    .child(lucide(icon).size(px(12.)).text_color(theme.muted_foreground))
                    .child(logic::verdict_label(verdict))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.verdict = Some(pick.clone());
                        this.menus.close();
                        cx.notify();
                    })),
            );
        }
        let view = cx.entity().downgrade();
        Some(
            super::editing::popover_above(
                target,
                panel,
                move |_, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.menus.close();
                        cx.notify();
                    });
                },
                window,
            )
            .into_any_element(),
        )
    }
}

/// The verdicts both the host offers and the viewer may give.
pub fn verdicts(detail: &Detail) -> Vec<String> {
    detail
        .capabilities
        .review
        .verdicts
        .iter()
        .filter(|v| detail.viewer_permissions.verdicts.contains(v))
        .cloned()
        .collect()
}
