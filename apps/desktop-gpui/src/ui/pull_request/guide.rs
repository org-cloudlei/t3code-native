//! The Guide tab (`PullRequestGuideTab.tsx`, `pullRequest/guide/*`), shown when the
//! environment's `reviewGuidesEnabled` is on: the empty and writing states, the rewrite banner,
//! and the tour (`GuideTour`) of stops on a rail (`GuideRail`), each stop's summary, attention
//! callout, excerpts with their lettered notes and pending comments (`GuideExcerpt`), notes
//! (`GuideNotes`), other files, questions to ask an agent, and Next / Finish review. A run the
//! reader starts is watched (`guideRunStore`), and its outcome announced when a later read sees
//! it settle (`PullRequestGuideRunCoordinator`).

use super::code::Place;
use super::review::Mode;
use super::{PullRequestDetailView, Tab, parts};
use crate::i18n::{t, t_text, t_with};
use crate::model::change_request::{Detail, Reference};
use crate::i18n::t_jsx;
use crate::model::pr_review::{self as logic, CodeRow, Guide, GuideExcerpt, GuideResult, GuideStop};
use crate::state::{Page, Route, Stores, Toast};
use crate::ui::dialog::Variant;
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// `@min-[56rem]/guide`: the rail sits beside the stop from this width.
const RAIL_WIDTH: f32 = 896.;
/// `@min-[90rem]/guide`: the notes get their own column.
const NOTES_WIDTH: f32 = 1440.;

/// `GuideRunWatch`: a run this reader started, until a read sees it settle.
#[derive(Clone)]
struct Watch {
    title: Option<String>,
    previous_at: Option<String>,
    previous_failed: Option<String>,
}

/// `GuideProgress`: where the reader is in a guide and which stops they have read.
#[derive(Clone, Default)]
pub struct Progress {
    pub position: usize,
    pub seen: HashSet<usize>,
}

#[derive(Default)]
struct Runs {
    watches: HashMap<String, Watch>,
    progress: HashMap<String, Progress>,
    /// Guides a toast asked to show, by reference key.
    open: HashSet<String>,
    /// Guide tabs on screen, by reference key.
    shown: HashSet<String>,
}

impl gpui_kit::Global for Runs {}

fn runs(cx: &mut App) -> &mut Runs {
    if !cx.has_global::<Runs>() {
        cx.set_global(Runs::default());
    }
    cx.global_mut::<Runs>()
}

pub fn watch(reference: &Reference, title: Option<String>, previous_at: Option<String>, previous_failed: Option<String>, cx: &mut App) {
    runs(cx)
        .watches
        .entry(reference.key())
        .or_insert(Watch { title, previous_at, previous_failed });
}

pub fn set_shown(reference: &Reference, shown: bool, cx: &mut App) {
    let key = reference.key();
    let runs = runs(cx);
    if shown {
        runs.shown.insert(key);
    } else {
        runs.shown.remove(&key);
    }
}

/// A toast's Open guide asked this pull request to show its guide.
pub fn take_open_request(reference: &Reference, cx: &mut App) -> bool {
    runs(cx).open.remove(&reference.key())
}

/// `onGuide`: a read that sees the watched run settle announces it, unless the guide shows.
pub fn on_read(reference: &Reference, result: &GuideResult, cx: &mut App) {
    let key = reference.key();
    let Some(watch) = runs(cx).watches.get(&key).cloned() else { return };
    if result.running() {
        return;
    }
    let failure = match &result.run {
        Some(logic::GuideRun::Failed { failed_at, detail, .. }) if Some(failed_at) != watch.previous_failed.as_ref() => Some(detail.clone()),
        _ => None,
    };
    let written = failure.is_none() && result.guide.as_ref().is_some_and(|g| Some(&g.generated_at) != watch.previous_at.as_ref());
    runs(cx).watches.remove(&key);
    if failure.is_none() && !written {
        return;
    }
    if runs(cx).shown.contains(&key) {
        return;
    }
    let body = watch.title.unwrap_or_else(|| format!("{} #{}", reference.repository, reference.number));
    let (title, description) = match &failure {
        None => (t("Review guide ready"), body),
        Some(failure) => (t("Review guide failed"), format!("{body}: {failure}")),
    };
    let reference = reference.clone();
    let mut toast = if failure.is_none() { Toast::success(title) } else { Toast::error(title) }.description(description);
    toast.hide_copy = true;
    let toast = toast.action(t("Open guide"), move |id, _, cx| {
        let stores = Stores::get(cx);
        stores.close_toast(id, cx);
        runs(cx).open.insert(reference.key());
        stores.navigate(Route::Page(Page::PullRequests), cx);
        crate::ui::right_panel::update(&stores, crate::state::PULL_REQUESTS_PANEL, cx, |panel| {
            panel.open_pull_request(&reference, None)
        });
    });
    Stores::get(cx).show_toast(toast, cx);
}

fn progress_key(reference: &Reference, guide: &Guide) -> String {
    format!("{}:{}", reference.key(), guide.head_sha)
}

impl PullRequestDetailView {
    /// `reviewGuidesEnabled`, from the environment's settings.
    pub(super) fn guides_enabled(&self, cx: &App) -> bool {
        self.stores
            .config
            .read(cx)
            .config
            .settings
            .get("reviewGuidesEnabled")
            .and_then(serde_json::Value::as_bool)
            == Some(true)
    }

    fn progress(&self, guide: &Guide, cx: &mut App) -> Progress {
        runs(cx).progress.get(&progress_key(&self.reference, guide)).cloned().unwrap_or_default()
    }

    /// `goTo`: moving forward marks the stop left as read.
    fn go_to_stop(&mut self, guide: &Guide, next: usize, cx: &mut Context<Self>) {
        let key = progress_key(&self.reference, guide);
        let progress = runs(cx).progress.entry(key).or_default();
        if next > progress.position {
            let at = progress.position;
            progress.seen.insert(at);
        }
        progress.position = next;
        self.guide_rail_open = false;
        self.guide_scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
    }

    fn step_stop(&mut self, delta: i64, cx: &mut Context<Self>) {
        let Some(guide) = self.guide(cx) else { return };
        let count = guide.stops.len();
        if count == 0 {
            return;
        }
        let position = self.progress(&guide, cx).position.min(count - 1) as i64;
        let next = (position + delta).clamp(0, count as i64 - 1) as usize;
        self.go_to_stop(&guide, next, cx);
    }

    fn guide(&self, cx: &App) -> Option<Guide> {
        self.slot(cx).and_then(|s| s.guide.as_ref()).and_then(|g| g.guide.clone())
    }

    pub(super) fn write_guide(&mut self, cx: &mut Context<Self>) {
        let title = self.detail(cx).map(|d| d.title.clone());
        let reference = self.reference.clone();
        let had = self.guide(cx).is_some();
        self.store.update(cx, |store, cx| store.write_guide(&reference, title, cx));
        if !had {
            self.select_tab(Tab::Guide, cx);
        }
    }

    /// `running`: starting, or a read that says a run is under way.
    pub(super) fn guide_running(&self, cx: &App) -> bool {
        self.slot(cx).is_some_and(|s| {
            s.guide_starting || (s.guide_error.is_none() && s.guide.as_ref().is_some_and(GuideResult::running))
        })
    }

    pub(super) fn render_guide(&mut self, detail: &Detail, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let slot = self.slot(cx);
        let result = slot.and_then(|s| s.guide.clone());
        let error = slot.and_then(|s| s.guide_error.clone());
        let pending = slot.is_some_and(|s| s.guide_pending);
        let running = self.guide_running(cx);
        let failure = result.as_ref().and_then(|r| r.failure().map(str::to_owned));
        let write_button = |label: String, small: bool, cx: &mut Context<Self>| {
            let label = if running { t("Reading the change...") } else { label };
            let button = if small {
                parts::xs_button("pr-guide-write", Some(Lucide::ScrollText), label, Variant::Outline, !running, cx)
            } else {
                parts::sm_button("pr-guide-write", "", Variant::Outline, !running, cx)
                    .child(lucide(if running { Lucide::LoaderCircle } else { Lucide::ScrollText }).size(px(14.)).text_color(theme.muted_foreground))
                    .child(label)
            };
            button.when(!running, |b| b.on_click(cx.listener(|this, _, _, cx| this.write_guide(cx))))
        };
        let Some(guide) = result.as_ref().and_then(|r| r.guide.clone()) else {
            if pending && result.is_none() {
                return div()
                    .min_h(px(192.))
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(lucide(Lucide::LoaderCircle).size(px(16.)).text_color(theme.muted_foreground))
                    .into_any_element();
            }
            let (title, text) = if running {
                (
                    t("Writing a review guide"),
                    error.clone().unwrap_or_else(|| t("An agent is reading the change. A large one takes a few minutes. You can leave; you will be told when it is ready.")),
                )
            } else if failure.is_none() {
                (
                    t("No review guide yet"),
                    error.clone().unwrap_or_else(|| t("A guide is a tour of the change: stops through the code in reading order, with the calls only a maintainer can make.")),
                )
            } else {
                (t("Could not write a review guide"), t("Check the review guide model in Settings → Source control & issues."))
            };
            return v_flex()
                .id("pr-guide-empty")
                .size_full()
                .items_center()
                .justify_center()
                .gap_2()
                .overflow_y_scroll()
                .px_4()
                .py_10()
                .child(div().tw_sm().font_weight(FontWeight::MEDIUM).text_color(theme.foreground).child(title))
                .child(div().max_w(px(448.)).text_center().tw_xs().text_color(theme.muted_foreground).child(text))
                .child(write_button(if failure.is_none() { t("Write guide") } else { t("Try again") }, false, cx))
                .when_some(failure.filter(|_| !running), |d, failure| d.child(self.render_failure_details(&failure, cx)))
                .into_any_element();
        };
        let stale = result.as_ref().is_some_and(GuideResult::stale);
        let banner = (stale || failure.is_some() || running).then(|| {
            let extra = crate::theme::extra(cx);
            let (border, fill, icon_color) = if running {
                (theme.info.opacity(0.32), theme.info.opacity(0.08), extra.info_foreground)
            } else {
                (extra.warning.opacity(0.32), extra.warning.opacity(0.08), extra.warning_foreground)
            };
            v_flex()
                .rounded(px(8.))
                .border_1()
                .border_color(border)
                .bg(fill)
                .px_3()
                .py_2()
                .tw_xs()
                .child(
                    h_flex()
                        .gap_2()
                        .child(lucide(if running { Lucide::LoaderCircle } else { Lucide::TriangleAlert }).size(px(16.)).flex_none().text_color(icon_color))
                        .child(div().flex_1().min_w_0().text_color(theme.foreground).child(if running {
                            t("Rewriting this guide. You will be told when the new one is ready.")
                        } else if failure.is_none() {
                            t("Written before the latest push.")
                        } else {
                            t("Could not rewrite this guide. Check the review guide model in Settings → Source control.")
                        }))
                        .when(!running, |d| d.child(write_button(t("Rewrite"), true, cx))),
                )
                .when_some(failure.clone().filter(|_| !running), |d, failure| d.child(self.render_failure_details(&failure, cx)))
        });
        self.render_tour(detail, &guide, banner.map(IntoElement::into_any_element), window, cx)
    }

    /// "Technical details": the run's failure, folded.
    fn render_failure_details(&self, failure: &str, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let open = self.guide_details_open;
        let foreground = theme.foreground;
        v_flex()
            .w_full()
            .max_w(px(512.))
            .tw_xs()
            .text_color(theme.muted_foreground)
            .child(
                h_flex()
                    .id("pr-guide-details")
                    .gap_1()
                    .cursor_pointer()
                    .hover(move |s| s.text_color(foreground))
                    .child(lucide(if open { Lucide::ChevronDown } else { Lucide::ChevronRight }).size(px(12.)))
                    .child(t_jsx("Technical details"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.guide_details_open = !this.guide_details_open;
                        cx.notify();
                    })),
            )
            .when(open, |d| {
                d.child(
                    div()
                        .id("pr-guide-details-text")
                        .mt_2()
                        .max_h(px(160.))
                        .overflow_y_scroll()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.muted.opacity(0.4))
                        .p_3()
                        .font_family(theme.mono_font_family.clone())
                        .child(failure.to_owned()),
                )
            })
            .into_any_element()
    }

    fn render_tour(&mut self, detail: &Detail, guide: &Guide, banner: Option<AnyElement>, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let width = f32::from(self.guide_width.get());
        let wide = width >= RAIL_WIDTH;
        let progress = self.progress(guide, cx);
        let count = guide.stops.len();
        let position = progress.position.min(count.saturating_sub(1));
        let stop = guide.stops.get(position).cloned();
        let width_cell = self.guide_width.clone();
        let rail = wide.then(|| div().w(px(256.)).flex_none().child(self.render_rail(guide, position, &progress.seen, true, cx)));
        let main = v_flex()
            .flex_1()
            .min_w_0()
            .gap_4()
            .children(banner)
            .child(match stop {
                None => div()
                    .tw_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(t_jsx("This change has no files to tour."))
                    .into_any_element(),
                Some(stop) => self.render_stop(detail, guide, &stop, position, count, &progress, wide, width >= NOTES_WIDTH, window, cx),
            });
        div()
            .size_full()
            .relative()
            .child(
                div()
                    .id("pr-guide-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.guide_scroll)
                    .track_focus(&self.guide_focus)
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                        let keys = &event.keystroke;
                        // `isEditableFocused`: a field inside the guide keeps its letters.
                        if !this.guide_focus.is_focused(window)
                            || keys.modifiers.platform
                            || keys.modifiers.control
                            || keys.modifiers.alt
                            || keys.modifiers.shift
                        {
                            return;
                        }
                        match keys.key.as_str() {
                            "j" => this.step_stop(1, cx),
                            "k" => this.step_stop(-1, cx),
                            _ => return,
                        }
                        cx.stop_propagation();
                    }))
                    // A press on the tour focuses it for J and K, unless it landed in a field.
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| {
                        let inner = window
                            .focused(cx)
                            .is_some_and(|f| f != this.guide_focus && this.guide_focus.contains(&f, window));
                        if !inner {
                            this.guide_focus.focus(window, cx);
                        }
                    }))
                    .child(
                        h_flex()
                            .w_full()
                            .max_w(px(1600.))
                            .mx_auto()
                            .items_start()
                            .gap_6()
                            .px_4()
                            .py_4()
                            .children(rail)
                            .child(main),
                    )
                    .child(canvas(move |bounds, _, _| width_cell.set(bounds.size.width), |_, _, _, _| {}).absolute().inset_0()),
            )
            .child(crate::ui::widgets::scrollbar("pr-guide-scrollbar", &self.guide_scroll, cx))
            .into_any_element()
    }

    /// `GuideRail`: how many stops are read, then each stop.
    fn render_rail(&self, guide: &Guide, position: usize, seen: &HashSet<usize>, show_count: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let extra = crate::theme::extra(cx);
        let accent = theme.accent;
        let guide = Rc::new(guide.clone());
        v_flex()
            .gap_4()
            .when(show_count, |d| {
                d.child(div().tw_xs().text_color(theme.muted_foreground).child(t_with(
                    "{total, plural, one {{reviewed} of {total} read} other {{reviewed} of {total} read}}",
                    &[("reviewed", &crate::i18n::number(seen.len())), ("total", &crate::i18n::number(guide.stops.len()))],
                )))
            })
            .child(v_flex().gap(px(2.)).children(guide.stops.iter().enumerate().map(|(index, stop)| {
                let active = index == position;
                let read = seen.contains(&index);
                let guide = guide.clone();
                h_flex()
                    .id(("pr-guide-stop", index))
                    .w_full()
                    .items_start()
                    .gap_2()
                    .rounded(px(6.))
                    .px_2()
                    .py(px(6.))
                    .cursor_pointer()
                    .map(|d| if active { d.bg(accent).text_color(theme.accent_foreground) } else { d.hover(move |s| s.bg(accent.opacity(0.5))) })
                    .child(
                        div()
                            .size(px(20.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .border_1()
                            .border_color(if read { theme.success.opacity(0.4) } else { theme.border })
                            .text_size(px(11.))
                            .text_color(if read { extra.success_foreground } else { theme.muted_foreground })
                            .child(if read {
                                lucide(Lucide::Check).size(px(12.)).into_any_element()
                            } else {
                                div().child((index + 1).to_string()).into_any_element()
                            }),
                    )
                    .child(
                        v_flex()
                            .min_w_0()
                            .gap(px(2.))
                            .child(div().tw_sm().text_color(theme.foreground).child(stop.title.clone()))
                            .child(
                                h_flex()
                                    .flex_wrap()
                                    .gap(px(6.))
                                    .tw_xs()
                                    .text_color(theme.muted_foreground)
                                    .when(stop.attention.is_some(), |d| {
                                        d.child(
                                            div()
                                                .h(px(16.))
                                                .px(px(3.))
                                                .rounded(px(4.))
                                                .bg(extra.warning_foreground.opacity(0.08))
                                                .text_size(px(10.))
                                                .line_height(px(16.))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(extra.warning_foreground)
                                                .child(t_jsx("Look closely")),
                                        )
                                    })
                                    .child(logic::stop_subline(stop)),
                            ),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.go_to_stop(&guide, index, cx)))
            })))
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_stop(
        &mut self,
        detail: &Detail,
        guide: &Guide,
        stop: &GuideStop,
        index: usize,
        count: usize,
        progress: &Progress,
        wide: bool,
        notes_column: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let lettered: Vec<(String, logic::GuideNote)> =
            stop.notes.iter().enumerate().map(|(i, note)| (logic::note_marker(i), note.clone())).collect();
        let rail_open = self.guide_rail_open;
        let stop_label = t_text("Stop {1} of {2}", &[&(index + 1).to_string(), &count.to_string()], None);
        let header = h_flex()
            .justify_between()
            .gap_2()
            .child(if wide {
                div().tw_xs().text_color(theme.muted_foreground).child(stop_label).into_any_element()
            } else {
                parts::xs_button("pr-guide-rail-toggle", None, stop_label, Variant::GhostMuted, true, cx)
                    .child(lucide(if rail_open { Lucide::ChevronUp } else { Lucide::ChevronDown }).size(px(14.)).text_color(theme.muted_foreground))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.guide_rail_open = !this.guide_rail_open;
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .child(
                h_flex()
                    .gap_1()
                    .child(
                        parts::icon_xs("pr-guide-prev", Lucide::ChevronUp, Variant::Outline, cx)
                            .tooltip(tip(t("Previous stop")))
                            .when(index == 0, |b| b.opacity(0.64).cursor_not_allowed())
                            .when(index > 0, |b| b.on_click(cx.listener(|this, _, _, cx| this.step_stop(-1, cx)))),
                    )
                    .child(
                        parts::icon_xs("pr-guide-next", Lucide::ChevronDown, Variant::Outline, cx)
                            .tooltip(tip(t("Next stop")))
                            .when(index + 1 >= count, |b| b.opacity(0.64).cursor_not_allowed())
                            .when(index + 1 < count, |b| b.on_click(cx.listener(|this, _, _, cx| this.step_stop(1, cx)))),
                    )
                    .when(width_ok(f32::from(self.guide_width.get())), |d| {
                        d.child(h_flex().ml_1().gap(px(2.)).child(crate::ui::widgets::kbd("J", cx)).child(crate::ui::widgets::kbd("K", cx)))
                    }),
            );
        let mut article = v_flex().flex_1().min_w_0().gap_5().child(
            v_flex()
                .child(header)
                .when(!wide && rail_open, |d| d.child(div().pt_3().child(self.render_rail(guide, index, &progress.seen, false, cx)))),
        );
        article = article.child(
            v_flex()
                .max_w(px(960.))
                .gap_2()
                .child(div().tw(18., 28.).font_weight(FontWeight::SEMIBOLD).text_color(theme.foreground).child(stop.title.clone()))
                .when(!stop.summary.trim().is_empty(), |d| {
                    d.child(
                        div()
                            .tw_sm()
                            .text_color(theme.muted_foreground)
                            .child(crate::ui::markdown::markdown(format!("pr-guide-summary:{}:{index}", guide.head_sha), &stop.summary)),
                    )
                }),
        );
        if let Some(attention) = &stop.attention {
            article = article.child(
                h_flex()
                    .items_start()
                    .gap_2()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(theme.border)
                    .px_3()
                    .py_2()
                    .child(lucide(Lucide::Eye).size(px(16.)).mt(px(2.)).flex_none().text_color(theme.muted_foreground))
                    .child(
                        v_flex()
                            .min_w_0()
                            .gap(px(2.))
                            .child(div().tw_sm().font_weight(FontWeight::MEDIUM).child(logic::attention_label(&attention.kind)))
                            .child(
                                div()
                                    .tw_sm()
                                    .text_color(theme.muted_foreground)
                                    .child(crate::ui::markdown::markdown(format!("pr-guide-attention:{}:{index}", guide.head_sha), &attention.note)),
                            ),
                    ),
            );
        }
        if !stop.excerpts.is_empty() {
            let mut excerpts = v_flex().min_w_0().gap_4();
            for (excerpt_index, excerpt) in stop.excerpts.iter().enumerate() {
                excerpts = excerpts.child(self.render_excerpt(detail, guide, index, excerpt_index, excerpt, &lettered, window, cx));
            }
            article = article.child(excerpts);
        }
        if !notes_column {
            article = article.children(render_notes(&lettered, cx));
        }
        let excerpt_paths: HashSet<&str> = stop.excerpts.iter().map(|e| e.path.as_str()).collect();
        let others: Vec<&logic::GuideFile> = stop.files.iter().filter(|f| !excerpt_paths.contains(f.path.as_str())).collect();
        if !others.is_empty() {
            article = article.child(self.render_other_files(&others, !stop.excerpts.is_empty(), cx));
        }
        let can_ask = true;
        if !stop.questions.is_empty() || can_ask {
            let accent = theme.accent;
            let mut section = v_flex().gap(px(6.));
            if !stop.questions.is_empty() {
                section = section.child(div().tw_xs().font_weight(FontWeight::MEDIUM).text_color(theme.muted_foreground).child(t_jsx("Questions to consider")));
            }
            let mut questions = v_flex().items_start().gap(px(6.));
            for (q, question) in stop.questions.iter().enumerate() {
                let stop = stop.clone();
                let question = question.clone();
                questions = questions.child(
                    h_flex()
                        .id(("pr-guide-question", q))
                        .items_start()
                        .gap_2()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(theme.border.opacity(0.6))
                        .px_3()
                        .py(px(6.))
                        .tw_sm()
                        .text_color(theme.foreground)
                        .cursor_pointer()
                        .hover(move |s| s.bg(accent.opacity(0.5)))
                        .child(svg().path("icons/message-circle-question.svg").size(px(14.)).mt(px(3.)).flex_none().text_color(theme.muted_foreground))
                        .child(div().child(question.clone()))
                        .on_click(cx.listener(move |this, _, window, cx| this.ask_about_stop(&stop, index, &question, window, cx))),
                );
            }
            let stop_for_ask = stop.clone();
            questions = questions.child(
                parts::sm_button("pr-guide-ask", "", Variant::GhostMuted, true, cx)
                    .child(svg().path("icons/message-circle-question.svg").size(px(14.)).text_color(theme.muted_foreground))
                    .child(t_jsx("Ask about this stop"))
                    .on_click(cx.listener(move |this, _, window, cx| this.ask_about_stop(&stop_for_ask, index, "", window, cx))),
            );
            article = article.child(section.child(questions));
        }
        let next = guide.stops.get(index + 1).map(|s| s.title.clone());
        let can_review = !super::review::verdicts(detail).is_empty() || (detail.capabilities.comment && detail.viewer_permissions.comment);
        article = article.child(
            h_flex()
                .flex_wrap()
                .justify_end()
                .gap_3()
                .border_t_1()
                .border_color(theme.border.opacity(0.6))
                .pt_4()
                .map(|d| match next {
                    Some(title) => d.child(
                        crate::ui::dialog::button_with("pr-guide-next-stop", None, "", Variant::Primary, true, cx)
                            .max_w_full()
                            .h_auto()
                            .min_h(px(32.))
                            .py_1()
                            .child(div().min_w_0().child(t_text("Next: {1}", &[&title], None)))
                            .child(lucide(Lucide::ArrowRight).size(px(16.)).text_color(theme.primary_foreground))
                            .on_click(cx.listener(|this, _, _, cx| this.step_stop(1, cx))),
                    ),
                    None if can_review => {
                        let guide = guide.clone();
                        d.child(
                            crate::ui::dialog::button("pr-guide-finish", Some(Lucide::MessageSquare), t_jsx("Finish review"), Variant::Primary, cx)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let key = progress_key(&this.reference, &guide);
                                    runs(cx).progress.entry(key).or_default().seen.insert(index);
                                    this.open_composer(Some(Mode::Review), window, cx);
                                })),
                        )
                    }
                    None => d,
                }),
        );
        let notes = notes_column.then(|| render_notes(&lettered, cx)).flatten();
        h_flex()
            .w_full()
            .items_start()
            .gap_8()
            .child(article)
            .children(notes.map(|n| div().w(px(320.)).flex_none().child(n)))
            .into_any_element()
    }

    /// `askAboutGuideStop`: a question about the stop, in this thread or a new one, with the
    /// guide kept open beside it.
    fn ask_about_stop(&mut self, stop: &GuideStop, index: usize, question: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(detail) = self.detail(cx) else { return };
        let handoff = logic::guide_stop_handoff(&logic::Subject::of(&detail), index, stop, question);
        self.start_ask(handoff, window, cx);
    }

    /// `GuideExcerpt`: the lines the stop shows from the change, under their caption.
    #[allow(clippy::too_many_arguments)]
    fn render_excerpt(
        &mut self,
        detail: &Detail,
        guide: &Guide,
        stop_index: usize,
        excerpt_index: usize,
        excerpt: &GuideExcerpt,
        notes: &[(String, logic::GuideNote)],
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let slot = self.slot(cx);
        let diff = slot.and_then(|s| s.diff.clone());
        let loading = slot.is_some_and(|s| s.diff_pending);
        let rows = diff.as_ref().map(|d| file_rows(d, &excerpt.path)).unwrap_or_default();
        let shown = logic::excerpt_rows(&rows, excerpt);
        let caption = (!excerpt.caption.trim().is_empty())
            .then(|| div().tw_xs().text_color(theme.muted_foreground).child(excerpt.caption.clone()));
        let path = excerpt.path.clone();
        let body: AnyElement = if !shown.is_empty() {
            let key = format!("{}:{stop_index}:{excerpt_index}", guide.head_sha);
            let pending = self.pending_comments(cx);
            let can_comment = detail.capabilities.review.inline_comment && self.draft.is_none();
            let mut lines = v_flex().w_full();
            for (row_index, row) in shown.iter().enumerate() {
                let file = |_: usize, _: &App| None;
                let toggle: crate::ui::diff::Toggle = Rc::new(|_, _| {});
                let line = crate::ui::diff::DiffView::render_line(&row.line, 100_000 + row_index, true, &file, toggle, cx);
                let meta = row.right.clone().or_else(|| row.left.clone());
                let theme_primary = theme.primary;
                let group = SharedString::from(format!("pr-excerpt-line-{key}-{row_index}"));
                let mut line_el = div().id(group.clone()).relative().w_full().group(group.clone()).child(line);
                if let (true, Some(meta)) = (can_comment, meta.clone()) {
                    let place = Place::Guide(key.clone());
                    let fg = theme.primary_foreground;
                    line_el = line_el.child(
                        div()
                            .id(SharedString::from(format!("pr-excerpt-comment-{key}-{row_index}")))
                            .absolute()
                            .left(px(1.))
                            .top(px(2.))
                            .size(px(16.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(4.))
                            .cursor_pointer()
                            .text_color(transparent_black())
                            .group_hover(group.clone(), move |s| s.bg(theme_primary).text_color(fg))
                            .child(lucide(Lucide::Plus).size(px(12.)))
                            .tooltip(tip("Comment on this line"))
                            .on_click(cx.listener(move |this, _, window, cx| this.begin_comment(meta.clone(), place.clone(), window, cx))),
                    );
                }
                lines = lines.child(line_el);
                // Lettered notes, pending comments and the draft sit under their line.
                let line_no = if excerpt.side == "new" { row.right.as_ref().and_then(|m| m.new) } else { row.left.as_ref().and_then(|m| m.old) };
                let markers: Vec<&(String, logic::GuideNote)> = notes
                    .iter()
                    .filter(|(_, n)| n.path == excerpt.path && Some(n.line) == line_no)
                    .collect();
                if !markers.is_empty() {
                    lines = lines.child(
                        h_flex()
                            .flex_wrap()
                            .gap_3()
                            .px_3()
                            .py_1()
                            .tw_xs()
                            .children(markers.into_iter().map(|(marker, note)| {
                                h_flex().gap(px(6.)).child(note_marker(marker, cx)).child(div().text_color(theme.foreground).child(note.title.clone()))
                            })),
                    );
                }
                let anchors = row.anchors();
                for comment in pending.iter().filter(|c| {
                    c.path == excerpt.path
                        && logic::position_anchor(&c.position).is_some_and(|(l, s)| anchors.iter().any(|(_, al, as_)| *al == l && *as_ == s))
                }) {
                    lines = lines.child(self.render_pending_card(comment, cx));
                }
                let draft_here = self.draft.as_ref().is_some_and(|d| {
                    d.place == Place::Guide(key.clone()) && d.anchor().is_some_and(|a| anchors.contains(&a))
                });
                if draft_here {
                    lines = lines.child(self.render_draft(cx));
                }
            }
            let total = rows.iter().filter(|r| r.left.is_some() || r.right.is_some()).count();
            let count = shown.iter().filter(|r| r.left.is_some() || r.right.is_some()).count();
            v_flex()
                .min_w_0()
                .overflow_hidden()
                .rounded(px(8.))
                .border_1()
                .border_color(theme.border.opacity(0.6))
                .child(
                    h_flex()
                        .h(px(32.))
                        .px_3()
                        .gap_2()
                        .border_b_1()
                        .border_color(theme.border.opacity(0.6))
                        .tw_xs()
                        .child(div().min_w_0().truncate().font_family(theme.mono_font_family.clone()).text_color(theme.foreground).child(excerpt.path.clone()))
                        .child(div().flex_1())
                        .child(div().flex_none().text_color(theme.muted_foreground).child(if excerpt.side == "old" {
                            t_with(
                                "{total, plural, one {removed code, showing {shown} of {total} diff line} other {removed code, showing {shown} of {total} diff lines}}",
                                &[("shown", &crate::i18n::number(count)), ("total", &crate::i18n::number(total))],
                            )
                        } else {
                            t_with(
                                "{total, plural, one {showing {shown} of {total} diff line} other {showing {shown} of {total} diff lines}}",
                                &[("shown", &crate::i18n::number(count)), ("total", &crate::i18n::number(total))],
                            )
                        }))
                        .child(
                            parts::icon_xs(SharedString::from(format!("pr-excerpt-open-{stop_index}-{excerpt_index}")), Lucide::ArrowUpRight, Variant::GhostMuted, cx)
                                .tooltip(tip(t_with("Open {path} in Code", &[("path", &excerpt.path)])))
                                .on_click(cx.listener(move |this, _, _, cx| this.open_file_in_code(&path, cx))),
                        ),
                )
                .child(lines)
                .into_any_element()
        } else if loading || diff.is_none() {
            div()
                .rounded(px(8.))
                .border_1()
                .border_color(theme.border.opacity(0.6))
                .px_3()
                .py_2()
                .tw_xs()
                .text_color(theme.muted_foreground)
                .child(t_text("Loading {1}...", &[&excerpt.path], None))
                .into_any_element()
        } else {
            h_flex()
                .justify_between()
                .gap_3()
                .rounded(px(8.))
                .border_1()
                .border_color(theme.border.opacity(0.6))
                .px_3()
                .py_2()
                .tw_xs()
                .text_color(theme.muted_foreground)
                .child({
                    // The path in the code font, wherever the language puts it in the sentence.
                    let (text, ranges) = crate::ui::pages::rich_ranges(
                        "<span>{2}</span> lines {3}-{4} are not in the loaded diff.",
                        &["", &excerpt.path, &excerpt.start.to_string(), &excerpt.end.to_string()],
                    );
                    let path = ranges.into_iter().next().unwrap_or(0..0);
                    let run = |len: usize, family: SharedString, color: Hsla| TextRun {
                        len,
                        font: font(family),
                        color,
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    let runs = [
                        run(path.start, theme.font_family.clone(), theme.muted_foreground),
                        run(path.len(), theme.mono_font_family.clone(), theme.foreground),
                        run(text.len() - path.end, theme.font_family.clone(), theme.muted_foreground),
                    ];
                    div()
                        .min_w_0()
                        .truncate()
                        .child(StyledText::new(text).with_runs(runs.into_iter().filter(|r| r.len > 0).collect()))
                })
                .child(
                    parts::xs_button(SharedString::from(format!("pr-excerpt-code-{stop_index}-{excerpt_index}")), None, t_jsx("Open in Code"), Variant::Outline, true, cx)
                        .on_click(cx.listener(move |this, _, _, cx| this.open_file_in_code(&path, cx))),
                )
                .into_any_element()
        };
        v_flex().min_w_0().gap(px(6.)).children(caption).child(body).into_any_element()
    }

    /// "Also in this stop": the stop's other files, each opening its diff.
    fn render_other_files(&mut self, files: &[&logic::GuideFile], after_excerpts: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let diff = self.slot(cx).and_then(|s| s.diff.clone());
        let loading = self.slot(cx).is_some_and(|s| s.diff_pending);
        let accent = theme.accent;
        let mut list = v_flex().overflow_hidden().rounded(px(8.)).border_1().border_color(theme.border.opacity(0.6));
        for (index, file) in files.iter().enumerate() {
            let open = self.guide_files_open.contains(&file.path);
            let stat = diff.as_ref().and_then(|d| d.files.iter().find(|f| f.path == file.path).cloned());
            let path = file.path.clone();
            let row = h_flex()
                .id(("pr-guide-file", index))
                .w_full()
                .min_w_0()
                .gap_2()
                .px_3()
                .py_2()
                .tw_xs()
                .cursor_pointer()
                .hover(move |s| s.bg(accent.opacity(0.5)))
                .child(lucide(if open { Lucide::ChevronDown } else { Lucide::ChevronRight }).size(px(14.)).flex_none().text_color(theme.muted_foreground))
                .child(lucide(Lucide::File).size(px(14.)).flex_none().text_color(theme.muted_foreground))
                .child(div().min_w_0().truncate().font_family(theme.mono_font_family.clone()).text_color(theme.foreground).child(file.path.clone()))
                .when_some(file.note.clone().filter(|n| !n.trim().is_empty()), |d, note| {
                    d.child(div().ml_auto().min_w_0().truncate().text_color(theme.muted_foreground).child(note))
                })
                .children(stat.as_ref().and_then(|s| parts::diff_stat(s.additions, s.deletions, cx)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !this.guide_files_open.remove(&path) {
                        this.guide_files_open.insert(path.clone());
                    }
                    cx.notify();
                }));
            let mut item = v_flex().when(index > 0, |d| d.border_t_1().border_color(theme.border.opacity(0.6))).child(row);
            if open {
                item = item.child(match diff.as_ref().map(|d| file_rows(d, &file.path)).filter(|r| !r.is_empty()) {
                    Some(rows) => {
                        let mut lines = v_flex().w_full();
                        for (row_index, row) in rows.iter().enumerate() {
                            if row.left.is_none() && row.right.is_none() && !matches!(row.line, crate::model::diff::DiffLine::Hunk(_)) {
                                continue;
                            }
                            let file = |_: usize, _: &App| None;
                            let toggle: crate::ui::diff::Toggle = Rc::new(|_, _| {});
                            lines = lines.child(crate::ui::diff::DiffView::render_line(&row.line, 200_000 + row_index, true, &file, toggle, cx));
                        }
                        lines.into_any_element()
                    }
                    None => div()
                        .px_3()
                        .py_2()
                        .tw_xs()
                        .text_color(theme.muted_foreground)
                        .child(if loading { t("Loading the diff...") } else { t("This file is not in the loaded diff.") })
                        .into_any_element(),
                });
            }
            list = list.child(item);
        }
        v_flex()
            .gap(px(6.))
            .child(
                div()
                    .tw_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.muted_foreground)
                    .child(if after_excerpts { t("Also in this stop") } else { t("Files in this stop") }),
            )
            .child(list)
            .into_any_element()
    }

    /// `openFileInCode`: the whole change on the Code tab, with the file open.
    fn open_file_in_code(&mut self, path: &str, cx: &mut Context<Self>) {
        self.commit_scope = None;
        self.expanded.insert(path.to_owned());
        self.select_tab(Tab::Code, cx);
        self.rebuild(cx);
        if let Some(index) = self.code_items.iter().position(|item| {
            matches!(item, super::code::CodeItem::Row(row) if matches!(&self.code_rows[*row].line,
                crate::model::diff::DiffLine::File { index, .. }
                    if self.slot(cx).and_then(|s| s.diff.as_ref()).and_then(|d| d.files.get(*index)).is_some_and(|f| f.path == path)))
        }) {
            self.code_list.scroll_to_reveal_item(index);
        }
    }
}

fn width_ok(width: f32) -> bool {
    width >= 480.
}

/// One file's numbered rows, unified and expanded.
fn file_rows(diff: &crate::model::diff::DiffPreview, path: &str) -> Vec<CodeRow> {
    let Some(index) = diff.files.iter().position(|f| f.path == path) else { return Vec::new() };
    let expanded = HashSet::from([path.to_owned()]);
    let paths: Vec<String> = diff.files.iter().map(|f| f.path.clone()).collect();
    let lines = diff.lines(&expanded);
    let rows = logic::code_rows(&lines, &paths, false);
    // The file's own rows: after its header, until the next one.
    let start = rows
        .iter()
        .position(|r| matches!(r.line, crate::model::diff::DiffLine::File { index: i, .. } if i == index))
        .map_or(0, |i| i + 1);
    rows[start..]
        .iter()
        .take_while(|r| !matches!(r.line, crate::model::diff::DiffLine::File { .. }))
        .cloned()
        .collect()
}

/// `GuideNoteMarker`.
fn note_marker(marker: &str, cx: &App) -> Div {
    let info = crate::theme::extra(cx).info_foreground;
    div()
        .size(px(18.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(info.opacity(0.16))
        .text_size(px(9.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(info)
        .child(marker.to_owned())
}

/// `GuideNotes`.
fn render_notes(notes: &[(String, logic::GuideNote)], cx: &App) -> Option<AnyElement> {
    if notes.is_empty() {
        return None;
    }
    let theme = cx.theme();
    Some(
        v_flex()
            .min_w_0()
            .gap_2()
            .child(
                h_flex()
                    .justify_between()
                    .gap_2()
                    .tw_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.foreground)
                    .child(t_jsx("Notes on this stop"))
                    .child(
                        div()
                            .font_weight(FontWeight::NORMAL)
                            .text_color(theme.muted_foreground)
                            .child(t_with(
                                "{count, plural, one {{count} note} other {{count} notes}}",
                                &[("count", &crate::i18n::number(notes.len()))],
                            )),
                    ),
            )
            .child(v_flex().gap_3().children(notes.iter().map(|(marker, note)| {
                h_flex()
                    .items_start()
                    .min_w_0()
                    .gap_2()
                    .child(note_marker(marker, cx))
                    .child(
                        v_flex()
                            .min_w_0()
                            .gap(px(2.))
                            .child(
                                h_flex()
                                    .flex_wrap()
                                    .gap_x_2()
                                    .tw_xs()
                                    .child(div().font_weight(FontWeight::MEDIUM).text_color(theme.foreground).child(note.title.clone()))
                                    .child(
                                        div()
                                            .truncate()
                                            .font_family(theme.mono_font_family.clone())
                                            .text_size(px(11.))
                                            .text_color(theme.muted_foreground)
                                            .child(format!("{}:{}", note.path.rsplit('/').next().unwrap_or(&note.path), note.line)),
                                    ),
                            )
                            .when(!note.body.trim().is_empty(), |d| {
                                d.child(div().tw_xs().text_color(theme.muted_foreground).child(note.body.clone()))
                            }),
                    )
            })))
            .into_any_element(),
    )
}
