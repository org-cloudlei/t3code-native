//! The Summary tab (`PullRequestSummaryTab.tsx`): the Reviewers and Labels rows, then the
//! Description, Checks and Comments sections, each a `PullRequestSection` that folds; and the
//! panel's loading (`PullRequestDetailGhost`) and unavailable states.

use super::{PullRequestDetailView, parts};
use crate::model::change_request::{
    self as model, Activity, Comment, Detail, Item, Reference, ReviewThread,
};
use crate::i18n::intl::{self, TimestampFormat};
use crate::i18n::{t, t_ctx, t_text, t_with};
use crate::state::Stores;
use crate::i18n::{t_jsx, t_jsx_ctx};
use crate::ui::dialog::Variant;
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

pub const COMMENT_PAGE: usize = 10;

/// The project's threads, most recent first, that a pull request can be linked to.
pub fn project_threads(stores: &Stores, project_id: &str, cx: &App) -> Vec<(String, String)> {
    let shell = &stores.shell.read(cx).shell;
    let mut threads: Vec<_> = shell
        .threads
        .iter()
        .filter(|t| t.project_id == project_id)
        .map(|t| {
            (
                crate::model::timestamp_ms(t.updated_at.as_deref()).unwrap_or(0),
                t.id.clone(),
                t.title.clone(),
            )
        })
        .collect();
    threads.sort_by_key(|(at, _, _)| std::cmp::Reverse(*at));
    threads.into_iter().map(|(_, id, title)| (id, title)).collect()
}

/// `PullRequestDetailGhost`: the header's crumbs and the shape of the summary while the
/// detail loads.
pub fn ghost(reference: &Reference, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let bar = theme.muted_foreground.opacity(0.15);
    let ghost = move |w: Length, h: f32| div().w(w).h(px(h)).rounded(px(4.)).bg(bar);
    v_flex()
        .size_full()
        .child(
            v_flex()
                .border_b_1()
                .border_color(theme.border.opacity(0.6))
                .child(
                    h_flex()
                        .h(px(28.))
                        .pl_4()
                        .gap_1()
                        .tw_xs()
                        .text_color(theme.muted_foreground)
                        .child(div().font_weight(FontWeight::MEDIUM).child(reference.repository.clone()))
                        .child(format!("#{}", reference.number)),
                )
                .child(
                    v_flex()
                        .mt_1()
                        .px_4()
                        .pb_4()
                        .gap_2()
                        .child(ghost(relative(0.6).into(), 22.))
                        .child(ghost(relative(0.4).into(), 16.))
                        .child(div().mt_2().child(ghost(relative(0.5).into(), 16.))),
                )
                .child(
                    h_flex()
                        .border_t_1()
                        .border_color(theme.border.opacity(0.6))
                        .px_4()
                        .py_2()
                        .child(ghost(px(180.).into(), 28.)),
                ),
        )
        .child(
            v_flex()
                .px_4()
                .pt(px(10.))
                .gap_2()
                .child(ghost(relative(0.5).into(), 16.))
                .child(ghost(relative(0.35).into(), 16.))
                .child(div().mt_4().child(ghost(relative(0.9).into(), 12.)))
                .child(ghost(relative(0.8).into(), 12.))
                .child(ghost(relative(0.6).into(), 12.)),
        )
        .into_any_element()
}

/// `PullRequestsUnavailableState` for a detail that would not load.
pub fn unavailable(
    reference: &Reference,
    error: String,
    not_found: bool,
    view: WeakEntity<PullRequestDetailView>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    // With no detail read there is no provider; a GitLab host still says merge request.
    let gitlab = reference.host.as_deref().is_some_and(|host| host.contains("gitlab"));
    let term = [("term", if gitlab { "mr" } else { "pr" })];
    let (title, error) = if not_found {
        (
            t_with(
                "{term, select, mr {Merge request} cr {Change request} other {Pull request}} #{number} not found",
                &[term[0], ("number", &crate::i18n::number(reference.number))],
            ),
            t_with(
                "It may be an issue rather than a {term, select, mr {merge request} cr {change request} other {pull request}}, or this account can't see it.",
                &term,
            ),
        )
    } else {
        (t("Could not load pull requests"), error)
    };
    let retry: crate::ui::dialog::Handler = std::rc::Rc::new(move |_, cx| {
        let _ = view.update(cx, |this, cx| {
            let reference = this.reference.clone();
            this.store.update(cx, |store, cx| store.load(&reference, true, cx));
        });
    });
    crate::ui::pages::unavailable(
        title,
        error,
        Some((false, retry)),
        Lucide::GitPullRequestArrow,
        window,
        cx,
    )
}

/// `REVIEW_STATE_LABELS` and `reviewStateLabel` for states that are not verdicts.
fn review_state_label(state: &str) -> String {
    match state.trim().to_lowercase().as_str() {
        "commented" => t_ctx("Commented", "review state"),
        "pending" => t_ctx("Pending", "review state"),
        other => {
            let words = other.replace('_', " ");
            let mut chars = words.chars();
            chars
                .next()
                .map(|c| c.to_uppercase().collect::<String>() + chars.as_str())
                .unwrap_or_default()
        }
    }
}

fn preview(body: &str) -> String {
    crate::ui::markdown::rendered_text(body)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

impl PullRequestDetailView {
    /// `PullRequestMetaRow`: a 6rem label column and the value.
    fn meta_row(icon: Lucide, label: String, value: impl IntoElement, cx: &App) -> Div {
        let theme = cx.theme();
        h_flex()
            .min_h(px(24.))
            .min_w_0()
            .gap_2()
            .tw_xs()
            .child(
                h_flex()
                    .w(px(96.))
                    .flex_none()
                    .gap(px(6.))
                    .text_color(theme.muted_foreground)
                    .child(lucide(icon).size(px(14.)))
                    .child(label),
            )
            .child(div().flex_1().min_w_0().text_color(theme.foreground).child(value))
    }

    /// `PullRequestSection`: a folding heading and its body.
    fn is_open(&self, name: &str) -> bool {
        !self.closed_sections.contains(name)
    }

    fn section(
        &self,
        name: &'static str,
        title: String,
        actions: Option<AnyElement>,
        body: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = cx.theme().clone();
        let open = !self.closed_sections.contains(name);
        let foreground = theme.foreground;
        let heading = h_flex()
            .w_full()
            .pr_4()
            .bg(theme.background)
            .child(
                h_flex()
                    .id(SharedString::from(format!("pr-section-{name}")))
                    .flex_1()
                    .min_w_0()
                    .gap(px(6.))
                    .px_4()
                    .py_3()
                    .tw_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.muted_foreground)
                    .cursor_pointer()
                    .hover(move |s| s.text_color(foreground))
                    .child(title)
                    .child(
                        lucide(if open { Lucide::ChevronDown } else { Lucide::ChevronRight })
                            .size(px(14.))
                            .text_color(theme.muted_foreground.opacity(0.6)),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.closed_sections.remove(name) {
                            this.closed_sections.insert(name);
                        }
                        cx.notify();
                    })),
            )
            .children(actions);
        let body = body.filter(|_| open).map(|body| div().px_4().pb_4().child(body));
        v_flex().child(heading).children(body)
    }

    pub(super) fn render_comment_filter(&self, cx: &mut Context<Self>) -> Div {
        let row = |id: &'static str, checked: bool, label: String, cx: &mut Context<Self>| {
            crate::ui::pages::item(id, false, true, cx)
                .child(crate::ui::pages::check_slot(checked, cx))
                .child(label)
        };
        crate::ui::pages::menu_panel(180., cx)
            .child(crate::ui::popup::label(t_jsx_ctx("Show", "which comments to show"), cx))
            .child(row("pr-filter-bots", self.show_bots, t_jsx("Bot comments"), cx).on_click(cx.listener(|this, _, _, cx| {
                this.show_bots = !this.show_bots;
                cx.notify();
            })))
            .child(
                row("pr-filter-resolved", self.show_resolved, t_jsx("Resolved or dismissed"), cx).on_click(cx.listener(|this, _, _, cx| {
                    this.show_resolved = !this.show_resolved;
                    cx.notify();
                })),
            )
    }

    pub(super) fn render_summary(&mut self, detail: &Detail, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let slot = self.slot(cx);
        let activity = slot.and_then(|s| s.activity.clone());
        let activity_pending = slot.is_some_and(|s| s.activity_pending) && activity.is_none();
        let activity_error = slot.and_then(|s| s.activity_error.clone()).filter(|_| activity.is_none());
        let empty = Activity::default();
        let activity_ref = activity.as_deref().unwrap_or(&empty);
        // Reviewers: avatars ringed by their latest verdict.
        let reviewers = model::reviewer_entries(detail, activity_ref);
        let reviewer_value: AnyElement = if reviewers.is_empty() {
            div().text_color(theme.muted_foreground).child(t_jsx_ctx("None", "no reviewers")).into_any_element()
        } else {
            let mut row = h_flex();
            for (index, entry) in reviewers.iter().enumerate() {
                let login = entry.actor.as_ref().map_or("ghost", |a| a.login.as_str()).to_owned();
                let named = entry.actor.as_ref().map_or_else(|| login.clone(), |a| a.named());
                let label = match entry.outcome {
                    Some(outcome) => format!(
                        "{named}: {}",
                        if entry.stale { outcome.stale_label() } else { outcome.label() }
                    ),
                    None => named,
                };
                let avatar = crate::ui::avatar::avatar(
                    &login,
                    entry.actor.as_ref().and_then(|a| a.avatar_url.as_deref()),
                    16.,
                    window,
                    cx,
                );
                let ring = entry.outcome.map(|outcome| {
                    let color = parts::outcome_tone(outcome, cx);
                    if entry.stale {
                        theme.background.blend(color.opacity(0.35))
                    } else {
                        color
                    }
                });
                row = row.child(
                    div()
                        .id(("pr-reviewer", index))
                        .relative()
                        .when(index > 0, |d| d.ml(px(-4.)))
                        .rounded_full()
                        .when_some(ring, |d, ring| d.border_2().border_color(ring))
                        .tooltip(tip(label))
                        .child(avatar)
                        .when_some(entry.outcome, |d, outcome| {
                            let fill = parts::outcome_tone(outcome, cx);
                            d.child(
                                div()
                                    .absolute()
                                    .right(px(-4.))
                                    .bottom(px(-4.))
                                    .size(px(12.))
                                    .rounded_full()
                                    .bg(fill)
                                    .when(entry.stale, |d| d.opacity(0.5))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(lucide(parts::outcome_icon(outcome)).size(px(12.)).text_color(theme.background)),
                            )
                        }),
                );
            }
            row.into_any_element()
        };
        // Azure DevOps accepts reviewers but cannot list candidates.
        let reviewer_picker = (detail.capabilities.reviewers.request && detail.capabilities.reviewers.list_candidates)
            .then(|| self.picker_trigger(super::picker::Kind::Reviewers, detail.viewer_permissions.request_reviewers, cx));
        let reviewer_value = h_flex()
            .min_w_0()
            .flex_wrap()
            .gap(px(6.))
            .child(reviewer_value)
            .children(reviewer_picker);
        let label_picker = (detail.capabilities.labels == Some(true))
            .then(|| self.picker_trigger(super::picker::Kind::Labels, detail.viewer_permissions.labels != Some(false), cx));
        let labels_row = (!detail.labels.is_empty() || detail.capabilities.labels == Some(true)).then(|| {
            let value: AnyElement = if detail.labels.is_empty() {
                div().text_color(theme.muted_foreground).child(t_jsx_ctx("None", "no labels")).into_any_element()
            } else {
                h_flex()
                    .flex_wrap()
                    .gap_1()
                    .children(detail.labels.iter().map(|label| {
                        crate::ui::pages::label_chip(
                            &label.name,
                            crate::model::pull_requests::label_color(label.color.as_deref()),
                            None,
                            cx,
                        )
                        .h(px(18.))
                        .px(px(5.))
                        .rounded(px(4.))
                        .tw_xs()
                        .max_w(px(192.))
                    }))
                    .into_any_element()
            };
            Self::meta_row(
                Lucide::Tag,
                t("Labels"),
                h_flex().min_w_0().flex_wrap().gap_1().child(value).children(label_picker),
                cx,
            )
        });
        let meta = v_flex()
            .px_4()
            .pt(px(10.))
            .pb_1()
            .gap_2()
            .child(Self::meta_row(Lucide::Users, t("Reviewers"), reviewer_value, cx))
            .children(labels_row);

        self.description_draft =
            crate::model::pr_review::description_draft_in_force(self.description_draft.take(), &detail.url, detail.observed_at);
        let description = self.shown_description(detail);
        let description_id = format!("pr-body:{}", detail.url);
        let can_edit_description = crate::model::pr_review::can_edit_change_request(detail);
        let on_task: Option<crate::ui::markdown::TaskHandler> = can_edit_description.then(|| {
            let view = cx.entity().downgrade();
            std::rc::Rc::new(move |marker: usize, checked: bool, _: &mut Window, cx: &mut App| {
                let _ = view.update(cx, |this, cx| this.toggle_task(marker, checked, cx));
            }) as crate::ui::markdown::TaskHandler
        });
        let editor = self.description_editor.as_ref().map(|(e, _)| e.clone());
        let description_body = self.is_open("description").then(|| match editor {
            Some(editor) => div().w_full().child(editor).into_any_element(),
            None => {
                let text = if description.trim().is_empty() {
                    t("_No description provided._")
                } else {
                    description.clone()
                };
                let body = description.clone();
                h_flex()
                    .id("pr-description")
                    .group("pr-description")
                    .items_start()
                    .gap_1()
                    .child(div().min_w_0().flex_1().tw_sm().child({
                        let markdown = crate::ui::markdown::markdown(description_id, &text);
                        match on_task.clone() {
                            Some(on_task) => markdown.on_task(on_task),
                            None => markdown,
                        }
                    }))
                    .when(can_edit_description, |d| {
                        d.child(
                            super::editing::edit_button("pr-description-edit", "pr-description", t("Edit description"), cx)
                                .on_click(cx.listener(move |this, _, window, cx| this.edit_description(&body, window, cx))),
                        )
                    })
                    .into_any_element()
            }
        });
        let description = self.section("description", t("Description"), None, description_body, cx);

        let checks = self.slot(cx).map(|s| s.checks()).unwrap_or_default();
        let checks_body = self.is_open("checks").then(|| {
                if checks.is_empty() {
                    return div()
                        .tw_xs()
                        .text_color(theme.muted_foreground)
                        .child(t_jsx("No checks reported."))
                        .into_any_element();
                }
                let hover = theme.accent.opacity(0.6);
                let (_, fix_check, _) = self.handoff_labels(cx);
                let can_fix = self.can_fix(cx);
                let handoff = self.handoff.clone();
                v_flex()
                    .children(checks.iter().enumerate().map(|(index, check)| {
                        let url = check.url.clone();
                        let failing = check.status == "failure" || check.status == "cancelled";
                        let finding = crate::model::pr_review::Finding::Check(check.clone());
                        let preparing = handoff.as_deref() == Some(finding.key().as_str());
                        let fix = (can_fix && failing).then(|| {
                            parts::xs_button(("pr-check-fix", index), Some(Lucide::Hammer), if preparing { t("Preparing...") } else { fix_check.clone() }, Variant::Ghost, handoff.is_none(), cx)
                                .flex_none()
                                .when(handoff.is_none(), |b| {
                                    b.on_click(cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.fix_finding(finding.clone(), window, cx)
                                    }))
                                })
                        });
                        h_flex()
                            .id(("pr-summary-check", index))
                            .rounded(px(6.))
                            .pr_1()
                            .hover(move |s| s.bg(hover))
                            .child(
                                h_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .items_start()
                                    .gap_2()
                                    .px_2()
                                    .py_2()
                                    .tw(12., 20.)
                                    .child(div().mt(px(3.)).child(parts::check_icon(&check.status, cx)))
                                    .child(div().min_w_0().flex_1().child(check.name.clone()))
                                    .child(div().flex_none().text_color(theme.muted_foreground).child(parts::check_row_label(check))),
                            )
                            .children(fix)
                            .when_some(url, |row, url| row.cursor_pointer().on_click(move |_, _, cx| cx.open_url(&url)))
                    }))
                    .into_any_element()
        });
        let checks_section = self.section("checks", t_ctx("Checks", "CI checks section"), None, checks_body, cx);

        // Comments.
        let items = model::conversation_items(&activity_ref.comments, &activity_ref.threads());
        let filtered = model::filter_items(&items, self.show_bots, self.show_resolved);
        let count = |items: &[Item]| items.iter().map(|i| i.comments().len()).sum::<usize>();
        let total_comments = count(&items);
        let hidden_by_filter = total_comments - count(&filtered);
        let shown = self.shown_conversations;
        let start = filtered.len().saturating_sub(shown);
        let hidden = start;
        let mut visible: Vec<Item> = filtered[start..].to_vec();
        if self.newest_comments_first {
            visible.reverse();
        }
        let filter_open = self.menus.is_open("pr-comment-filter");
        let accent = theme.accent;
        let actions = h_flex()
            .flex_none()
            .gap_1()
            .child(
                parts::xs_button(
                    "pr-comment-filter",
                    Some(Lucide::ListFilter),
                    if hidden_by_filter > 0 {
                        t_with(
                            "{count, plural, one {{count} hidden} other {{count} hidden}}",
                            &[("count", &crate::i18n::number(hidden_by_filter))],
                        )
                    } else {
                        t_ctx("Filter", "noun, filter menu")
                    },
                    Variant::GhostMuted,
                    true,
                    cx,
                )
                .relative()
                .when(filter_open, |b| b.bg(accent))
                .child(self.menus.anchors.recorder("pr-comment-filter"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.menus.toggle("pr-comment-filter");
                    cx.notify();
                })),
            )
            .child(
                parts::xs_button(
                    "pr-comment-order",
                    Some(Lucide::ArrowDownUp),
                    if self.newest_comments_first { t("Newest first") } else { t("Oldest first") },
                    Variant::GhostMuted,
                    true,
                    cx,
                )
                .tooltip(tip(if self.newest_comments_first {
                    t("Show oldest comments first")
                } else {
                    t("Show newest comments first")
                }))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.newest_comments_first = !this.newest_comments_first;
                    cx.notify();
                })),
            )
            .into_any_element();
        let truncated = activity_ref.comments_truncated;
        let detail_for_cards = detail.clone();
        let comment_count = activity_ref.comment_count;
        let comments_body = self.is_open("comments").then(|| {
                if activity_pending {
                    return v_flex()
                        .gap_3()
                        .children((0..2).map(|_| {
                            div()
                                .h(px(96.))
                                .rounded(px(8.))
                                .border_1()
                                .border_color(theme.border.opacity(0.6))
                        }))
                        .into_any_element();
                }
                if let Some(error) = activity_error {
                    return h_flex()
                        .gap_2()
                        .tw_xs()
                        .text_color(theme.muted_foreground)
                        .child(div().flex_1().child(format!(
                            "{}: {error}",
                            t_text("Could not load <Branch>pull request</Branch> activity", &[], Some(self.term(cx).kind()))
                        )))
                        .child(parts::xs_button("pr-activity-retry", None, t_jsx("Retry"), Variant::Outline, true, cx).on_click(
                            cx.listener(|this, _, _, cx| {
                                let reference = this.reference.clone();
                                this.store.update(cx, |store, cx| store.load(&reference, true, cx));
                            }),
                        ))
                        .into_any_element();
                }
                let mut list = v_flex().gap_3();
                if truncated {
                    list = list.child(
                        div()
                            .rounded(px(6.))
                            .border_1()
                            .border_color(crate::theme::extra(cx).warning.opacity(0.3))
                            .bg(crate::theme::extra(cx).warning.opacity(0.08))
                            .px_2()
                            .py(px(6.))
                            .tw_xs()
                            .child(t_with(
                                "{count, plural, one {This conversation is only partially loaded. {count} comment is loaded; open it on the host to read the rest.} other {This conversation is only partially loaded. {count} comments are loaded; open it on the host to read the rest.}}",
                                &[("count", &crate::i18n::number(total_comments))],
                            )),
                    );
                }
                if items.is_empty() {
                    return list
                        .child(div().py_2().tw_xs().text_color(theme.muted_foreground).child(t_jsx("No comments yet.")))
                        .into_any_element();
                }
                if visible.is_empty() {
                    let text = if hidden_by_filter == 1 {
                        t("The only comment is hidden by the filter.")
                    } else {
                        t_with(
                            "{count, plural, one {All {count} comments are hidden by the filter.} other {All {count} comments are hidden by the filter.}}",
                            &[("count", &crate::i18n::number(hidden_by_filter))],
                        )
                    };
                    return list
                        .child(div().py_2().tw_xs().text_color(theme.muted_foreground).child(text))
                        .into_any_element();
                }
                let older = (hidden > 0).then(|| {
                    let more = hidden.min(COMMENT_PAGE);
                    parts::sm_button(
                        "pr-older-comments",
                        t_with(
                            "{count, plural, one {Show {shown} older conversation ({count} hidden)} other {Show {shown} older conversations ({count} hidden)}}",
                            &[("count", &crate::i18n::number(hidden)), ("shown", &crate::i18n::number(more))],
                        ),
                        Variant::Outline,
                        true,
                        cx,
                    )
                    .w_full()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.shown_conversations += COMMENT_PAGE;
                        cx.notify();
                    }))
                });
                let newest = self.newest_comments_first;
                let mut older = older;
                if !newest {
                    list = list.children(older.take());
                }
                for item in &visible {
                    list = list.child(self.render_item(item, &detail_for_cards, window, cx));
                }
                if newest {
                    list = list.children(older);
                }
                if shown > COMMENT_PAGE {
                    list = list.child(
                        parts::sm_button(
                            "pr-recent-comments",
                            t_text("Show only {1} recent conversations", &[&COMMENT_PAGE.to_string()], None),
                            Variant::Ghost,
                            true,
                            cx,
                        )
                        .w_full()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.shown_conversations = COMMENT_PAGE;
                            cx.notify();
                        })),
                    );
                }
                list.into_any_element()
        });
        let comments = self.section(
            "comments",
            t_with("Comments ({count})", &[("count", &crate::i18n::number(comment_count))]),
            Some(actions),
            comments_body,
            cx,
        );
        let view = cx.entity().downgrade();
        div()
            .size_full()
            .relative()
            .child(
                div()
                    .id("pr-summary-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.summary_scroll)
                    .on_scroll(move |_, _, cx| {
                        let _ = view.update(cx, |_, cx| cx.notify());
                    })
                    .child(
                        v_flex()
                            .w_full()
                            .pb(px(64.))
                            .child(meta)
                            .child(description)
                            .child(checks_section)
                            .child(comments),
                    ),
            )
            .child(crate::ui::widgets::scrollbar("pr-summary-scrollbar", &self.summary_scroll, cx))
            .into_any_element()
    }

    /// `CommentIdentity`: the author and when, which opens the comment on the host.
    fn identity(&self, comment: &Comment, detail: &Detail, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let repository = model::parse_change_request_url(&detail.url).map(|l| l.repository_url);
        let profile = comment
            .author
            .as_ref()
            .zip(repository.as_ref())
            .and_then(|(actor, repo)| model::author_profile_url(&detail.provider, actor, repo));
        let when = crate::ui::pages::ago(&comment.created_at);
        let url = comment.url.clone();
        let foreground = theme.foreground;
        h_flex()
            .flex_1()
            .min_w_0()
            .flex_wrap()
            .gap_2()
            .tw_xs()
            .child(parts::actor_label(
                format!("pr-comment-author-{}", comment.id),
                comment.author.as_ref(),
                profile,
                false,
                window,
                cx,
            ))
            .child(
                div()
                    .id(SharedString::from(format!("pr-comment-time-{}", comment.id)))
                    .flex_none()
                    .text_color(theme.muted_foreground)
                    .tooltip(tip({
                        // `formatFullTimestamp(comment.createdAt, timestampFormat)`.
                        let format = TimestampFormat::of(&cx.global::<Stores>().prefs.read(cx).prefs);
                        let at = intl::local(&comment.created_at).map(|at| intl::full_timestamp(at, format));
                        let at = at.unwrap_or_else(|| comment.created_at.clone());
                        if url.is_some() { format!("{at} · {}", t("Open comment on host")) } else { at }
                    }))
                    .when_some(url, |d, url| {
                        d.cursor_pointer()
                            .hover(move |s| s.text_color(foreground).underline())
                            .on_click(move |_, _, cx| cx.open_url(&url))
                    })
                    .child(when),
            )
    }

    /// `CommentLocation`.
    fn location(comment: &Comment, thread: Option<&ReviewThread>, cx: &App) -> Option<Div> {
        let path = thread.and_then(|t| t.path.clone()).or_else(|| comment.path.clone())?;
        let label = match thread.and_then(|t| t.line) {
            Some(line) => format!("{path}:{line}"),
            None => path,
        };
        let theme = cx.theme();
        Some(
            h_flex()
                .mt_2()
                .min_w_0()
                .gap_2()
                .tw_xs()
                .text_color(theme.muted_foreground)
                .child(div().min_w_0().truncate().font_family(theme.mono_font_family.clone()).child(label))
                .when(thread.is_some_and(|t| t.is_outdated), |d| {
                    d.child(div().flex_none().child(t_jsx_ctx("Outdated", "review thread state")))
                }),
        )
    }

    /// `CommentBody`: the text and its pencil, or the editor while editing.
    fn comment_body(&self, comment: &Comment, detail: &Detail, cx: &mut Context<Self>) -> Option<AnyElement> {
        let editable = crate::model::pr_review::can_edit_comment(detail, &comment.kind, comment.can_edit, comment.author.as_ref());
        if let Some((_, editor, _)) = self.comment_editor.as_ref().filter(|(id, _, _)| *id == comment.id) {
            return Some(div().w_full().child(editor.clone()).into_any_element());
        }
        let body = model::visible_body(&comment.body);
        if body.is_none() && !editable {
            return None;
        }
        let group = SharedString::from(format!("pr-comment-body-{}", comment.id));
        let (id, kind, raw) = (comment.id.clone(), comment.kind.clone(), comment.body.clone());
        Some(
            h_flex()
                .id(group.clone())
                .group(group.clone())
                .items_start()
                .gap_1()
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .tw_sm()
                        .children(body.map(|body| crate::ui::markdown::markdown(format!("pr-comment:{}", comment.id), &body))),
                )
                .when(editable, |d| {
                    d.child(
                        super::editing::edit_button(SharedString::from(format!("pr-comment-edit-{id}")), group.clone(), t("Edit comment"), cx)
                            .on_click(cx.listener(move |this, _, window, cx| this.edit_comment(&id, &kind, &raw, window, cx))),
                    )
                })
                .into_any_element(),
        )
    }

    /// `PullRequestResolveThreadButton`, on a thread's first comment.
    fn resolve_button(&self, thread: Option<&ReviewThread>, detail: &Detail, cx: &mut Context<Self>) -> Option<AnyElement> {
        let thread = thread?;
        if !crate::model::pr_review::can_resolve_thread(detail, thread.can_resolve) {
            return None;
        }
        let pending = self.resolving.contains(&thread.id);
        let (id, resolved) = (thread.id.clone(), thread.is_resolved);
        Some(
            parts::xs_button(SharedString::from(format!("pr-resolve-{id}")), None, if resolved { t("Unresolve") } else { t("Resolve") }, Variant::Ghost, !pending, cx)
                .flex_none()
                .when(!pending, |b| b.on_click(cx.listener(move |this, _, _, cx| this.set_thread_resolved(&id, !resolved, cx))))
                .into_any_element(),
        )
    }

    /// `AddToChatButton`, where a composer sits beside the panel and the remark has words.
    fn add_to_chat_button(&self, comment: &Comment, thread: Option<&ReviewThread>, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.attach_target(cx)?;
        let has_words = match thread.filter(|t| t.path.is_some()) {
            Some(thread) => thread.comments.iter().any(|c| model::visible_body(&c.body).is_some()),
            None => model::visible_body(&comment.body).is_some(),
        };
        if !has_words {
            return None;
        }
        let (comment, thread) = (comment.clone(), thread.cloned());
        Some(
            parts::xs_button(SharedString::from(format!("pr-chat-{}", comment.id)), Some(Lucide::MessageSquarePlus), t_jsx("Add to chat"), Variant::Ghost, true, cx)
                .flex_none()
                .on_click(cx.listener(move |this, _, window, cx| this.add_to_chat(thread.clone(), comment.clone(), window, cx)))
                .into_any_element(),
        )
    }

    /// One comment's card (`renderCommentCard`).
    fn card(&self, comment: &Comment, thread: Option<&ReviewThread>, reply: bool, detail: &Detail, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let outcome = model::review_outcome(comment.review_state.as_deref());
        let state: Option<AnyElement> = match outcome {
            Some(outcome) => Some(parts::outcome_badge(outcome, cx).into_any_element()),
            None => comment
                .review_state
                .as_deref()
                .map(|s| div().child(review_state_label(s)).into_any_element()),
        };
        // `finding`: what Fix hands over for a review remark.
        let body = model::visible_body(&comment.body);
        let finding = if reply || (comment.kind != "review" && comment.kind != "review-comment") || outcome == Some(model::Outcome::Approved) {
            None
        } else {
            match thread {
                Some(thread) if thread.path.is_some() => Some(crate::model::pr_review::Finding::Thread(thread.clone())),
                _ => body.as_ref().map(|_| crate::model::pr_review::Finding::Comment(comment.clone())),
            }
        };
        let fix = finding.filter(|_| self.can_fix(cx)).map(|finding| {
            let (label, _, _) = self.handoff_labels(cx);
            let preparing = self.handoff.as_deref() == Some(finding.key().as_str());
            let free = self.handoff.is_none();
            parts::xs_button(SharedString::from(format!("pr-fix-{}", comment.id)), Some(Lucide::Hammer), if preparing { t("Preparing...") } else { label }, Variant::Ghost, free, cx)
                .flex_none()
                .when(free, |b| b.on_click(cx.listener(move |this, _, window, cx| this.fix_finding(finding.clone(), window, cx))))
                .into_any_element()
        });
        let resolve = if reply { None } else { self.resolve_button(thread, detail, cx) };
        let chat = if reply { None } else { self.add_to_chat_button(comment, thread, cx) };
        let reactions = self.reaction_bar_for(&comment.id, &comment.reactions, crate::model::pr_review::can_react(detail, &comment.kind), cx);
        v_flex()
            .rounded(px(8.))
            .border_1()
            .border_color(theme.border.opacity(0.6))
            .bg(theme.background)
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .rounded_t(px(8.))
                    .bg(theme.muted.opacity(0.25))
                    .px_3()
                    .py(px(10.))
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .flex_wrap()
                            .gap_2()
                            .tw_xs()
                            .text_color(theme.muted_foreground)
                            .child(self.identity(comment, detail, window, cx))
                            .children(state),
                    )
                    .children(fix)
                    .children(resolve)
                    .children(chat)
                    .children(reactions.map(|r| r.ml_auto().justify_end())),
            )
            .when(!reply, |d| d.child(div().px_3().children(Self::location(comment, thread, cx))))
            .children(self.comment_body(comment, detail, cx).map(|body| div().px_3().py_3().child(body)))
            .into_any_element()
    }

    /// `PullRequestMoreReplies`: how many more there are, and the host link.
    fn more_replies(&self, item: &Item, cx: &App) -> Option<AnyElement> {
        let Item::Thread { more_replies, url, thread, .. } = item else { return None };
        if *more_replies == 0 && thread.next_comments_cursor.is_none() {
            return None;
        }
        let theme = cx.theme();
        let foreground = theme.foreground;
        Some(
            h_flex()
                .flex_wrap()
                .gap_2()
                .py_1()
                .tw_xs()
                .text_color(theme.muted_foreground)
                .child(if *more_replies > 0 {
                    t_with(
                        "{count, plural, one {{formatted} more reply} other {{formatted} more replies}}",
                        &[
                            ("count", &more_replies.to_string()),
                            ("formatted", &crate::i18n::number_in(more_replies, "en-US")),
                        ],
                    )
                } else {
                    t("More replies")
                })
                .when_some(url.clone(), |d, url| {
                    d.child(
                        div()
                            .id(SharedString::from(format!("pr-more-replies-{}", thread.id)))
                            .cursor_pointer()
                            .hover(move |s| s.text_color(foreground).underline())
                            .child(t_jsx("View on host"))
                            .on_click(move |_, _, cx| cx.open_url(&url)),
                    )
                })
                .into_any_element(),
        )
    }

    /// `renderItem`: a comment, a thread with its replies, or a finished one folded away.
    fn render_item(&self, item: &Item, detail: &Detail, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let thread = item.thread();
        let comment = item.root();
        let replies: Vec<Comment> = match item {
            Item::Thread { replies, .. } => replies.clone(),
            Item::Comment(_) => Vec::new(),
        };
        let more_count = match item {
            Item::Thread { more_replies, .. } => *more_replies,
            Item::Comment(_) => 0,
        };
        let replies_block = (!replies.is_empty()).then(|| {
            v_flex()
                .ml_4()
                .gap_2()
                .border_l_2()
                .border_color(theme.border.opacity(0.6))
                .pl_3()
                .children(replies.iter().map(|reply| self.card(reply, None, true, detail, window, cx)))
        });
        let more_replies = self.more_replies(item, cx);
        if model::is_finished(comment, thread) {
            let key = format!("{}:{}", detail.url, item.id());
            let open = self.opened_cards.contains(&key);
            let label = if thread.is_some_and(|t| t.is_resolved) { t_ctx("Resolved", "review thread state") } else { t("Review dismissed") };
            let reply_count = replies.len() as u64 + more_count;
            let body = model::visible_body(&comment.body);
            let muted = theme.muted;
            let foreground = theme.foreground;
            let toggle_key = key.clone();
            let toggle = h_flex()
                .id(SharedString::from(format!("pr-fold-{key}")))
                .flex_none()
                .gap(px(6.))
                .rounded(px(6.))
                .px_2()
                .py_1()
                .tw_xs()
                .text_color(theme.muted_foreground)
                .cursor_pointer()
                .hover(move |s| s.bg(muted).text_color(foreground))
                .child(label)
                .child(lucide(if open { Lucide::ChevronUp } else { Lucide::ChevronDown }).size(px(14.)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !this.opened_cards.remove(&toggle_key) {
                        this.opened_cards.insert(toggle_key.clone());
                    }
                    cx.notify();
                }));
            let preview_key = key.clone();
            let can_react = crate::model::pr_review::can_react(detail, &comment.kind);
            // Collapsed, the label already says "Resolved"; open, the button sits before it.
            let resolve = open.then(|| self.resolve_button(thread, detail, cx)).flatten();
            return v_flex()
                .rounded(px(8.))
                .border_1()
                .border_color(theme.border.opacity(0.6))
                .child(
                    v_flex()
                        .p_3()
                        .child(
                            h_flex()
                                .flex_wrap()
                                .gap_2()
                                .child(self.identity(comment, detail, window, cx))
                                .when(reply_count > 0, |d| {
                                    d.child(
                                        div()
                                            .flex_none()
                                            .py_1()
                                            .tw_xs()
                                            .text_color(theme.muted_foreground)
                                            .child(t_with(
                                                "{count, plural, one {{count} reply} other {{count} replies}}",
                                                &[("count", &crate::i18n::number(reply_count))],
                                            )),
                                    )
                                })
                                .children(resolve)
                                .child(toggle)
                                .children(self.add_to_chat_button(comment, thread, cx))
                                .children(self.reaction_bar_for(&comment.id, &comment.reactions, can_react, cx).map(|r| r.ml_auto().justify_end())),
                        )
                        .children(Self::location(comment, thread, cx))
                        .when(!open, |d| {
                            d.children(body.as_deref().map(|body| {
                                div()
                                    .id(SharedString::from(format!("pr-fold-preview-{preview_key}")))
                                    .mt_2()
                                    .w_full()
                                    .truncate()
                                    .tw_xs()
                                    .text_color(theme.muted_foreground)
                                    .cursor_pointer()
                                    .hover(move |s| s.text_color(foreground))
                                    .child(preview(body))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.opened_cards.insert(preview_key.clone());
                                        cx.notify();
                                    }))
                            }))
                        }),
                )
                .when(open, |d| {
                    d.child(
                        v_flex()
                            .px_3()
                            .pb_3()
                            .children(self.comment_body(comment, detail, cx).map(|b| div().mt_2().child(b)))
                            .children(replies_block.map(|r| div().mt_3().child(r))),
                    )
                })
                .children(more_replies.map(|m| div().px_3().pb_3().child(m)))
                .into_any_element();
        }
        match item {
            Item::Comment(comment) => self.card(comment, None, false, detail, window, cx),
            Item::Thread { thread, root, .. } => v_flex()
                .gap_2()
                .child(self.card(root, Some(thread), false, detail, window, cx))
                .children(replies_block)
                .children(more_replies)
                .into_any_element(),
        }
    }
}

