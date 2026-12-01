//! The Timeline tab (`PullRequestTimelineTab.tsx`): what happened to the pull request, newest
//! first, on a rail of avatars and glyphs. Loose comments in a row fold into one conversation;
//! review threads and verdicts keep their own rows. Virtualized like the web's `LegendList`.

use super::{PullRequestDetailView, parts};
use crate::model::change_request::{self as model, Detail, Event, EventKind, Row};
use crate::i18n::{t, t_text, t_with};
use crate::ui::dialog::Variant;
use crate::i18n::{t_jsx, t_jsx_ctx};
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

/// `max-w-3xl`.
const COLUMN: f32 = 768.;

impl PullRequestDetailView {
    /// The tab bar's counts and the order toggle while the Timeline shows.
    pub(super) fn render_timeline_meta(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let slot = self.slot(cx);
        let activity = slot.and_then(|s| s.activity.clone());
        let pending = slot.is_some_and(|s| s.activity_pending) && activity.is_none();
        let error = slot.is_some_and(|s| s.activity_error.is_some()) && activity.is_none();
        let (comments, commits, approvals) = activity.as_deref().map_or((0, 0, 0), |a| {
            let approvals = if a.comments_truncated {
                0
            } else {
                model::latest_review_outcomes(&a.comments, &a.commits)
                    .iter()
                    .filter(|e| e.outcome == model::Outcome::Approved && !e.stale)
                    .count()
            };
            (a.comment_count, a.commits.len(), approvals)
        });
        let number = |value: u64| {
            if error {
                "-".to_owned()
            } else if pending {
                "…".to_owned()
            } else {
                crate::model::usage::format_count(value as f64)
            }
        };
        let mut segments = vec![
            h_flex()
                .gap_1()
                .child(lucide(Lucide::MessageSquare).size(px(12.)))
                .child(number(comments))
                .into_any_element(),
            h_flex()
                .gap_1()
                .child(lucide(Lucide::GitCommitHorizontal).size(px(12.)))
                .child(number(commits as u64))
                .into_any_element(),
        ];
        if approvals > 0 {
            segments.push(
                h_flex()
                    .gap_1()
                    .text_color(parts::success(cx))
                    .child(lucide(Lucide::CircleCheck).size(px(12.)))
                    .child(approvals.to_string())
                    .into_any_element(),
            );
        }
        h_flex()
            .ml_auto()
            .flex_none()
            .gap_2()
            .tw_xs()
            .text_color(theme.muted_foreground)
            .child(
                parts::meta_line(segments, cx)
                    .whitespace_nowrap()
                    .tw_2xs()
                    .when(pending || error, |d| d.opacity(0.35)),
            )
            .child(
                parts::xs_button(
                    "pr-timeline-order",
                    Some(Lucide::ArrowDownUp),
                    if self.newest_events_first { t("Newest first") } else { t("Oldest first") },
                    Variant::GhostMuted,
                    true,
                    cx,
                )
                .tooltip(tip(if self.newest_events_first {
                    t("Show oldest activity first")
                } else {
                    t("Show newest activity first")
                }))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.newest_events_first = !this.newest_events_first;
                    this.rebuild(cx);
                })),
            )
            .into_any_element()
    }

    pub(super) fn render_timeline(&mut self, detail: &Detail, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let slot = self.slot(cx);
        let activity = slot.and_then(|s| s.activity.clone());
        if activity.is_none() {
            if let Some(error) = slot.and_then(|s| s.activity_error.clone()) {
                return crate::ui::pages::unavailable(
                    t_text("Could not load <Branch>pull request</Branch> activity", &[], Some(model::term(&detail.provider).kind())),
                    error,
                    None,
                    Lucide::GitPullRequestArrow,
                    window,
                    cx,
                );
            }
            return v_flex()
                .px_4()
                .py_5()
                .gap_5()
                .children((0..4).map(|_| {
                    h_flex()
                        .gap_4()
                        .child(div().size(px(28.)).rounded_full().bg(theme.muted_foreground.opacity(0.15)))
                        .child(
                            v_flex()
                                .flex_1()
                                .gap(px(6.))
                                .child(div().w(relative(0.5)).h(px(12.)).rounded(px(4.)).bg(theme.muted_foreground.opacity(0.15)))
                                .child(div().w(relative(0.3)).h(px(10.)).rounded(px(4.)).bg(theme.muted_foreground.opacity(0.15))),
                        )
                }))
                .into_any_element();
        }
        if self.timeline_rows.is_empty() {
            return v_flex()
                .py_16()
                .items_center()
                .text_color(theme.muted_foreground)
                .child(lucide(Lucide::GitPullRequestArrow).size(px(20.)).mb_2())
                .child(div().tw_xs().child(t_jsx("No activity yet.")))
                .into_any_element();
        }
        let view = cx.entity().downgrade();
        let rows = self.timeline_rows.clone();
        let detail = std::rc::Rc::new(detail.clone());
        let count = rows.len();
        div()
            .size_full()
            .relative()
            .child(
                list(self.timeline_list.clone(), move |index, window, cx| {
                    // A 20px spacer above and below the rows (`ListHeaderComponent`).
                    if index == 0 || index == count + 1 {
                        return div().h(px(20.)).into_any_element();
                    }
                    let row = rows[index - 1].clone();
                    let detail = detail.clone();
                    view.upgrade()
                        .map(|view| {
                            view.update(cx, |this, cx| this.render_row(&row, &detail, index == count, window, cx))
                        })
                        .unwrap_or_else(|| div().into_any_element())
                })
                .size_full(),
            )
            .child(crate::ui::widgets::scrollbar("pr-timeline-scrollbar", &self.timeline_list, cx))
            .into_any_element()
    }

    /// One row on the rail: its marker over the 1px line, its content 48px in.
    /// `marker_center` is where the 32px marker's middle sits (`top-1/2`, `top-6`, `top-4`).
    fn rail(&self, marker: AnyElement, marker_center: f32, content: AnyElement, last: bool, cx: &App) -> AnyElement {
        let theme = cx.theme();
        h_flex().w_full().justify_center().px_4().child(
            div()
                .relative()
                .w_full()
                .max_w(px(COLUMN))
                .pl_12()
                .pb_5()
                .child(
                    div()
                        .absolute()
                        .left(px(15.))
                        .top_0()
                        .when(last, |d| d.h(px(24.)))
                        .when(!last, |d| d.bottom_0())
                        .w_px()
                        .bg(theme.border.opacity(0.45)),
                )
                .child(div().absolute().left_0().top(px(marker_center - 16.)).child(marker))
                .child(content),
        )
        .into_any_element()
    }

    /// `TimelineMarker` around an avatar, or a glyph on the background.
    fn marker(&self, actor: Option<&model::Actor>, icon: Lucide, muted: bool, window: &mut Window, cx: &mut App) -> AnyElement {
        let theme = cx.theme().clone();
        let inner = match actor {
            Some(actor) => {
                let avatar = crate::ui::avatar::avatar(&actor.login, actor.avatar_url.as_deref(), 28., window, cx);
                div().when(muted, |d| d.opacity(0.45)).child(avatar).into_any_element()
            }
            None => div()
                .size(px(28.))
                .flex()
                .items_center()
                .justify_center()
                .bg(theme.background)
                .text_color(theme.muted_foreground)
                .child(lucide(icon).size(px(14.)))
                .into_any_element(),
        };
        div()
            .size(px(32.))
            .flex()
            .items_center()
            .justify_center()
            .bg(theme.background)
            .child(inner)
            .into_any_element()
    }

    fn render_row(&mut self, row: &Row, detail: &Detail, last: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        match row {
            Row::Comments(events) => self.render_group(events, detail, last, window, cx),
            Row::Event(event) if event.thread.is_some() => self.render_thread(event, detail, last, window, cx),
            Row::Event(event) => match event.kind {
                EventKind::Commit => self.render_commit(event, last, window, cx),
                EventKind::Comment | EventKind::Review => match model::review_outcome(event.review_state.as_deref()) {
                    Some(outcome) => self.render_verdict(event, outcome, detail, last, window, cx),
                    None => self.render_lifecycle(event, detail, last, window, cx),
                },
                _ => self.render_lifecycle(event, detail, last, window, cx),
            },
        }
    }

    fn body(event: &Event, cx: &App) -> Option<AnyElement> {
        let body = event.body.as_deref()?;
        let _ = cx;
        Some(
            div()
                .mt_3()
                .min_w_0()
                .tw_sm()
                .child(crate::ui::markdown::markdown(format!("pr-event:{}", event.id), body))
                .into_any_element(),
        )
    }

    fn open_on_host(id: &str, url: Option<&String>, cx: &App) -> Option<AnyElement> {
        let url = url?.clone();
        let color = cx.theme().muted_foreground;
        Some(
            div()
                .id(SharedString::from(format!("pr-event-open-{id}")))
                .size(px(20.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.))
                .cursor_pointer()
                .tooltip(tip(t("Open on host")))
                .child(lucide(Lucide::ExternalLink).size(px(12.)).text_color(color))
                .on_click(move |_, _, cx| cx.open_url(&url))
                .into_any_element(),
        )
    }

    fn render_lifecycle(&mut self, event: &Event, detail: &Detail, last: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let term = model::term(&detail.provider);
        let term = [("term", term.kind())];
        let (icon, label) = match event.kind {
            EventKind::Opened => (
                Lucide::GitPullRequestArrow,
                t_with("{term, select, mr {Merge request} cr {Change request} other {Pull request}} opened", &term),
            ),
            EventKind::Merged => (
                Lucide::GitMerge,
                t_with("{term, select, mr {Merge request} cr {Change request} other {Pull request}} merged", &term),
            ),
            _ => (
                Lucide::GitPullRequestClosed,
                t_with("{term, select, mr {Merge request} cr {Change request} other {Pull request}} closed", &term),
            ),
        };
        let marker = self.marker(None, icon, false, window, cx);
        let content = v_flex()
            .py(px(6.))
            .tw_xs()
            .child(
                h_flex()
                    .flex_wrap()
                    .gap(px(6.))
                    .when_some(event.actor.as_ref(), |d, actor| {
                        d.child(div().font_weight(FontWeight::SEMIBOLD).text_color(theme.foreground).child(actor.login.clone()))
                    })
                    .child(div().font_weight(FontWeight::SEMIBOLD).text_color(theme.foreground).child(label)),
            )
            .child(div().mt(px(2.)).tw_2xs().text_color(theme.muted_foreground).child(crate::ui::pages::ago(&event.at)));
        self.rail(marker, 23.0, content.into_any_element(), last, cx)
    }

    fn render_commit(&mut self, event: &Event, last: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let marker = self.marker(event.commit_authors.first(), Lucide::GitCommitHorizontal, false, window, cx);
        let primary = theme.primary;
        let group = SharedString::from(format!("pr-commit-{}", event.id));
        let content = h_flex()
            .id(group.clone())
            .group(group.clone())
            .min_w_0()
            .gap(px(10.))
            .py(px(6.))
            .cursor_pointer()
            .tooltip(tip(t_with("View commit {sha}", &[("sha", &event.id)])))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .id(SharedString::from(format!("pr-commit-title-{}", event.id)))
                            .truncate()
                            .tw_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.foreground)
                            .group_hover(group.clone(), move |s| s.text_color(primary))
                            .child(event.body.clone().unwrap_or_else(|| t("Untitled commit"))),
                    )
                    .child(
                        h_flex()
                            .mt_1()
                            .gap_2()
                            .text_size(px(10.))
                            .line_height(px(14.))
                            .text_color(theme.muted_foreground)
                            .child(div().font_family(theme.mono_font_family.clone()).child(event.id.chars().take(7).collect::<String>()))
                            .child(crate::ui::pages::ago(&event.at)),
                    ),
            )
            .children(
                event
                    .additions
                    .zip(event.deletions)
                    .and_then(|(a, d)| parts::diff_stat(a, d, cx))
                    .map(|stat| stat.ml_auto().text_size(px(10.)).line_height(px(14.))),
            )
            .on_click(cx.listener(|this, _, _, cx| this.select_tab(super::Tab::Code, cx)));
        self.rail(marker, 23.0, content.into_any_element(), last, cx)
    }

    fn render_verdict(&mut self, event: &Event, outcome: model::Outcome, detail: &Detail, last: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let newest = self
            .slot(cx)
            .and_then(|s| s.activity.clone())
            .and_then(|a| model::newest_commit_at(&a.commits));
        let stale = model::verdict_stale(&event.at, newest);
        // `ReviewVerdictEvent`'s Add to chat and reactions.
        let comment = event.comment.clone();
        let chat = (event.body.is_some() && self.attach_target(cx).is_some())
            .then_some(comment.clone())
            .flatten()
            .map(|c| {
                parts::xs_button(SharedString::from(format!("pr-verdict-chat-{}", c.id)), Some(Lucide::MessageSquarePlus), t_jsx("Add to chat"), Variant::Ghost, true, cx)
                    .flex_none()
                    .on_click(cx.listener(move |this, _, window, cx| this.add_to_chat(None, c.clone(), window, cx)))
                    .into_any_element()
            });
        let reactions = comment.as_ref().and_then(|c| {
            let can_react = crate::model::pr_review::can_react(detail, &c.kind);
            self.reaction_bar_for(&c.id, &c.reactions, can_react, cx)
        });
        let marker = self.marker(event.actor.as_ref(), parts::outcome_icon(outcome), false, window, cx);
        let tone = if stale { theme.muted_foreground.opacity(0.7) } else { parts::outcome_tone(outcome, cx) };
        let mut segments = vec![div().child(crate::ui::pages::ago(&event.at)).into_any_element()];
        if let Some(path) = &event.path {
            segments.push(
                h_flex()
                    .min_w_0()
                    .gap_1()
                    .child(svg().path("icons/file-code-2.svg").size(px(12.)).flex_none().text_color(theme.muted_foreground))
                    .child(div().truncate().child(path.clone()))
                    .into_any_element(),
            );
        }
        let content = v_flex()
            .child(
                h_flex()
                    .min_w_0()
                    .flex_wrap()
                    .gap_2()
                    .py(px(6.))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                h_flex()
                                    .flex_wrap()
                                    .gap(px(6.))
                                    .tw_xs()
                                    .child(
                                        div()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.foreground)
                                            .child(event.actor.as_ref().map_or("ghost".to_owned(), |a| a.login.clone())),
                                    )
                                    .child(
                                        div()
                                            .id(SharedString::from(format!("pr-verdict-{}", event.id)))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(tone)
                                            .when(stale, |d| d.tooltip(tip(outcome.stale_label())))
                                            .child(outcome.label().to_lowercase()),
                                    ),
                            )
                            .child(
                                parts::meta_line(segments, cx)
                                    .mt(px(2.))
                                    .flex_wrap()
                                    .tw_2xs()
                                    .text_color(theme.muted_foreground),
                            ),
                    )
                    .children(chat)
                    .children(reactions.map(|r| r.ml_auto().justify_end()))
                    .children(Self::open_on_host(&event.id, event.url.as_ref(), cx)),
            )
            .children(Self::body(event, cx));
        self.rail(marker, 24.0, content.into_any_element(), last, cx)
    }

    /// `ConversationGroup`: loose comments in a row, folded until opened.
    fn render_group(&mut self, events: &[Event], _detail: &Detail, last: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let Some(first) = events.first() else {
            return div().into_any_element();
        };
        let key = first.id.clone();
        let open = self.open_groups.contains(&key);
        let mut actors: Vec<&model::Actor> = Vec::new();
        for event in events {
            if let Some(actor) = &event.actor
                && !actors.iter().any(|a| a.login == actor.login)
            {
                actors.push(actor);
            }
        }
        let marker = self.marker(actors.first().copied(), Lucide::MessageSquare, !open, window, cx);
        let toggle_key = key.clone();
        let trigger = h_flex()
            .id(SharedString::from(format!("pr-group-{key}")))
            .w_full()
            .min_w_0()
            .gap_3()
            .py_2()
            .cursor_pointer()
            .text_color(if open { theme.foreground } else { theme.muted_foreground })
            .when(!open, |d| d.opacity(0.55).hover(|s| s.opacity(1.)))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .tw_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(t_with(
                                "{count, plural, one {{formatted} comment} other {{formatted} comments}}",
                                &[
                                    ("count", &events.len().to_string()),
                                    ("formatted", &crate::model::usage::format_count_local(events.len() as f64)),
                                ],
                            )),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(10.))
                            .line_height(px(14.))
                            .text_color(theme.muted_foreground)
                            .child(format!(
                                "{} · {}",
                                t_with(
                                    "{count, plural, one {{formatted} author} other {{formatted} authors}}",
                                    &[
                                        ("count", &actors.len().to_string()),
                                        ("formatted", &crate::model::usage::format_count_local(actors.len() as f64)),
                                    ],
                                ),
                                crate::ui::pages::ago(&first.at)
                            )),
                    ),
            )
            .child(
                lucide(if open { Lucide::ChevronUp } else { Lucide::ChevronDown })
                    .size(px(14.))
                    .flex_none()
                    .text_color(theme.muted_foreground),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.open_groups.remove(&toggle_key) {
                    this.open_groups.insert(toggle_key.clone());
                }
                cx.notify();
            }));
        let cards = open.then(|| {
            v_flex().mt_1().gap_1().children(events.iter().map(|event| self.conversation_card(event, _detail, None, false, window, cx)))
        });
        let content = v_flex().child(trigger).children(cards);
        self.rail(marker, 24.0, content.into_any_element(), last, cx)
    }

    /// `ConversationCard`: one comment inside an opened conversation or thread, with its
    /// pencil, the thread's Resolve, Add to chat and reactions.
    fn conversation_card(&self, event: &Event, detail: &Detail, thread: Option<&model::TimelineThread>, reply: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let login = event.actor.as_ref().map_or("ghost".to_owned(), |a| a.login.clone());
        let avatar = crate::ui::avatar::avatar(&login, event.actor.as_ref().and_then(|a| a.avatar_url.as_deref()), 16., window, cx);
        let comment = event.comment.clone();
        let editable = comment.as_ref().filter(|c| crate::model::pr_review::can_edit_comment(detail, &c.kind, c.can_edit, c.author.as_ref()));
        let editing = self.comment_editor.as_ref().filter(|(id, _, _)| *id == event.id).map(|(_, e, _)| e.clone());
        let group = SharedString::from(format!("pr-event-card-{}", event.id));
        let edit = editable.filter(|_| editing.is_none()).map(|c| {
            let (id, kind, body) = (c.id.clone(), c.kind.clone(), c.body.clone());
            super::editing::edit_button(SharedString::from(format!("pr-event-edit-{id}")), group.clone(), t("Edit comment"), cx)
                .on_click(cx.listener(move |this, _, window, cx| this.edit_comment(&id, &kind, &body, window, cx)))
                .into_any_element()
        });
        let resolve = thread.filter(|t| crate::model::pr_review::can_resolve_thread(detail, t.can_resolve)).map(|thread| {
            let pending = self.resolving.contains(&thread.id);
            let (id, resolved) = (thread.id.clone(), thread.is_resolved);
            parts::xs_button(SharedString::from(format!("pr-event-resolve-{id}")), None, if resolved { t("Unresolve") } else { t("Resolve") }, Variant::Ghost, !pending, cx)
                .flex_none()
                .when(!pending, |b| b.on_click(cx.listener(move |this, _, _, cx| this.set_thread_resolved(&id, !resolved, cx))))
                .into_any_element()
        });
        let chat = (event.body.is_some() && !reply && self.attach_target(cx).is_some())
            .then_some(comment.clone())
            .flatten()
            .map(|c| {
                parts::xs_button(SharedString::from(format!("pr-event-chat-{}", c.id)), Some(Lucide::MessageSquarePlus), t_jsx("Add to chat"), Variant::Ghost, true, cx)
                    .flex_none()
                    .on_click(cx.listener(move |this, _, window, cx| this.add_to_chat(None, c.clone(), window, cx)))
                    .into_any_element()
            });
        let reactions = comment.as_ref().and_then(|c| {
            let can_react = crate::model::pr_review::can_react(detail, &c.kind);
            self.reaction_bar_for(&c.id, &c.reactions, can_react, cx)
        });
        v_flex()
            .id(group.clone())
            .group(group.clone())
            .px_2()
            .py_2()
            .rounded(px(6.))
            .child(
                h_flex()
                    .min_w_0()
                    .flex_wrap()
                    .gap(px(6.))
                    .tw_xs()
                    .child(avatar)
                    // `<T>{actor} <span>reviewed</span></T>`: the name and the verb in the language's order.
                    .children(
                        crate::i18n::t_parts(if event.kind == EventKind::Review {
                            "{1} <span>reviewed</span>"
                        } else {
                            "{1} <span>commented</span>"
                        })
                        .into_iter()
                        .filter_map(|part| match part {
                            crate::i18n::Rich::Value(_) => Some(
                                div().font_weight(FontWeight::SEMIBOLD).text_color(theme.foreground).child(login.clone()),
                            ),
                            crate::i18n::Rich::Text(text) if text.trim().is_empty() => None,
                            crate::i18n::Rich::Text(text) => {
                                Some(div().text_color(theme.muted_foreground).child(text.trim().to_owned()))
                            }
                            crate::i18n::Rich::Element { children, .. } => Some(
                                div().text_color(theme.muted_foreground).child(
                                    children
                                        .into_iter()
                                        .filter_map(|c| match c {
                                            crate::i18n::Rich::Text(text) => Some(text),
                                            _ => None,
                                        })
                                        .collect::<String>(),
                                ),
                            ),
                        }),
                    )
                    .child(div().tw_2xs().text_color(theme.muted_foreground).child(crate::ui::pages::ago(&event.at)))
                    .child(div().flex_1())
                    .children(edit)
                    .children(resolve)
                    .children(chat)
                    .children(reactions.map(|r| r.justify_end()))
                    .children(Self::open_on_host(&event.id, event.url.as_ref(), cx)),
            )
            .map(|d| match editing {
                Some(editor) => d.child(div().pt_3().child(editor)),
                None => d.children(Self::body(event, cx).map(|b| div().child(b))),
            })
            .into_any_element()
    }

    /// `ReviewThreadEvent`: a remark on a file, its replies under it; resolved threads fold.
    fn render_thread(&mut self, event: &Event, _detail: &Detail, last: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let Some(thread) = event.thread.as_ref() else {
            return div().into_any_element();
        };
        let dismissed = model::review_outcome(event.review_state.as_deref()) == Some(model::Outcome::Dismissed);
        let expanded = self
            .thread_toggles
            .get(&thread.id)
            .copied()
            .unwrap_or(!thread.is_resolved && !dismissed);
        let replies = thread.replies.len() as u64 + thread.more_replies;
        let marker = self.marker(event.actor.as_ref(), Lucide::MessageSquare, false, window, cx);
        let id = thread.id.clone();
        let foreground = theme.foreground;
        let mut summary = h_flex()
            .id(SharedString::from(format!("pr-thread-{id}")))
            .w_full()
            .min_w_0()
            .gap_2()
            .px_2()
            .py_2()
            .tw_2xs()
            .text_color(theme.muted_foreground)
            .cursor_pointer()
            .hover(move |s| s.text_color(foreground))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(event.actor.as_ref().map_or("ghost".to_owned(), |a| a.login.clone())),
            );
        if let Some(path) = &thread.path {
            summary = summary.child(
                h_flex()
                    .min_w_0()
                    .gap_1()
                    .child(svg().path("icons/file-code-2.svg").size(px(12.)).flex_none().text_color(theme.muted_foreground))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_family(theme.mono_font_family.clone())
                            .child(match thread.line {
                                Some(line) => format!("{path}:{line}"),
                                None => path.clone(),
                            }),
                    ),
            );
        }
        if thread.is_resolved {
            summary = summary.child(
                h_flex()
                    .flex_none()
                    .gap_1()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(crate::theme::extra(cx).success_foreground)
                    .child(lucide(Lucide::CircleCheck).size(px(12.)))
                    .child(t_jsx_ctx("Resolved", "review thread state")),
            );
        } else if dismissed {
            summary = summary.child(div().flex_none().font_weight(FontWeight::MEDIUM).child(t_jsx("Review dismissed")));
        }
        if thread.is_outdated {
            summary = summary.child(div().flex_none().font_weight(FontWeight::MEDIUM).child(t_jsx_ctx("Outdated", "review thread state")));
        }
        if replies > 0 {
            summary = summary.child(div().flex_none().child(t_with(
                "{count, plural, one {{formatted} reply} other {{formatted} replies}}",
                &[
                    ("count", &replies.to_string()),
                    ("formatted", &crate::model::usage::format_count_local(replies as f64)),
                ],
            )));
        }
        let summary = summary
            .child(
                lucide(Lucide::ChevronDown)
                    .size(px(14.))
                    .ml_auto()
                    .flex_none()
                    .when(expanded, |i| i.rotate(percentage(0.5))),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.thread_toggles.insert(id.clone(), !expanded);
                cx.notify();
            }));
        let body = expanded.then(|| {
            v_flex()
                .child(self.conversation_card(event, _detail, Some(thread), false, window, cx))
                .when(!thread.replies.is_empty(), |d| {
                    d.child(
                        v_flex()
                            .ml_2()
                            .gap_1()
                            .border_l_1()
                            .border_color(theme.border.opacity(0.6))
                            .pl_3()
                            .children(thread.replies.iter().map(|reply| self.conversation_card(reply, _detail, None, true, window, cx))),
                    )
                })
        });
        let content = v_flex()
            .rounded(px(8.))
            .border_1()
            .border_color(theme.border.opacity(0.6))
            .child(summary)
            .children(body.map(|b| div().px_2().pb_2().child(b)));
        self.rail(marker, 16.0, content.into_any_element(), last, cx)
    }
}
