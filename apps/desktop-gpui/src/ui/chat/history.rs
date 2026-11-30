//! The timeline on a bounded window: "Load earlier turns" (`TimelineHistoryControl`), the work
//! a fold loads when it opens (`useDeferredWorkLoading`), keeping the rows in view where they
//! were when older ones arrive above them, and paging toward what find and citations name.

use super::{ChatView, RevealKey, entry_id};
use crate::model::thread::ThreadDetail;
use crate::model::timeline::Row;
use crate::state::LoadEarlier;
use crate::ui::widgets::Typography;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::collections::HashSet;
use std::hash::{Hash, Hasher};

/// `MAX_CITATION_PAGES`.
const MAX_CITATION_PAGES: u8 = 20;

/// Loads a timeline started for its bounded window.
#[derive(Default)]
pub(super) struct Paging {
    /// Collapsed work groups whose work is on its way, by anchor.
    work_loading: HashSet<String>,
    /// Folds whose work failed to load, by run, until clicked again.
    work_failed: HashSet<String>,
    /// The pages find asked for its selected match, by the window's first row then
    /// (`requestedPagesRef`).
    find_pages: Option<(RevealKey, HashSet<String>)>,
    /// The quote being revealed: its message, the pages asked for it, and whether one is on its
    /// way (`loadCitedHistory`).
    cite: Option<(String, u8, bool)>,
}

/// What a row stands for, apart from where its items sit: `sync_rows` tells older rows arriving
/// above from any other change by these.
pub(super) fn row_ids(rows: &[Row], detail: &ThreadDetail) -> Vec<u64> {
    let item = |index: &usize| detail.items.get(*index).map_or("", |t| t.id.as_str());
    rows.iter()
        .map(|row| {
            let mut hash = std::collections::hash_map::DefaultHasher::new();
            match row {
                Row::User { item: i, .. } => ("user", item(i)).hash(&mut hash),
                Row::Assistant { item: i, .. } => ("assistant", item(i)).hash(&mut hash),
                Row::Plan { item: i } => ("plan", item(i)).hash(&mut hash),
                Row::Work(entry) => ("work", item(&entry.item)).hash(&mut hash),
                Row::WorkGroup { key, .. } => ("group", key.as_str()).hash(&mut hash),
                Row::WorkLive { .. } => "live".hash(&mut hash),
                Row::Event { item: i, .. } => ("event", item(i)).hash(&mut hash),
                Row::Approval { request_id } => ("approval", request_id.as_str()).hash(&mut hash),
                Row::WorkingFor { .. } => "working".hash(&mut hash),
                Row::Thinking { .. } => "thinking".hash(&mut hash),
                Row::TurnFold { run_id, .. } => ("fold", run_id.as_str()).hash(&mut hash),
                Row::History { .. } => "history".hash(&mut hash),
                Row::ContextDivider => "divider".hash(&mut hash),
                Row::Footer { .. } => "footer".hash(&mut hash),
                Row::WorktreeSetup { .. } => "worktree".hash(&mut hash),
            }
            hash.finish()
        })
        .collect()
}

/// The rows that stay at the head as pages arrive: the history control and the divider.
pub(super) fn lead(rows: &[Row]) -> usize {
    rows.iter()
        .take_while(|r| matches!(r, Row::History { .. } | Row::ContextDivider))
        .count()
}

impl ChatView {
    /// The control above the window, while there is older history or the last page failed.
    pub(super) fn history_row(&self, cx: &App) -> Option<Row> {
        let history = &self.thread.read(cx).detail.history;
        history.shows_control().then(|| Row::History {
            loading: history.loading,
            error: history.error.clone(),
        })
    }

    /// Marks the folds whose work failed, which their rows say.
    pub(super) fn mark_work_errors(&self, rows: &mut [Row]) {
        for row in rows {
            if let Row::TurnFold { run_id, work_error, .. } = row {
                *work_error = self.paging.work_failed.contains(run_id);
            }
        }
    }

    /// Older rows arrived above those shown (a page, or the control changing): splices them in
    /// front and keeps the rows that were in view where they were, as the web's list keeps its
    /// first visible item (`maintainVisibleContentPosition`). False for any other change.
    pub(super) fn prepend_rows(&mut self, rows: &[Row], ids: &[u64]) -> bool {
        let (old_lead, new_lead) = (lead(&self.rows), lead(rows));
        let old_body = &self.row_ids[old_lead.min(self.row_ids.len())..];
        let new_body = &ids[new_lead..];
        if old_body.is_empty() || new_body.len() < old_body.len() {
            return false;
        }
        let inserted = new_body.len() - old_body.len();
        if new_body[inserted..] != *old_body
            || (inserted == 0 && self.rows[..old_lead] == rows[..new_lead])
        {
            return false;
        }
        let following = self.list.is_following_tail();
        let top = self.list.logical_scroll_top();
        // How far below the list's top the first row of the old body sat.
        let gap = self
            .list
            .bounds_for_item(old_lead)
            .map(|bounds| bounds.top() - self.list.viewport_bounds().top());
        self.list.splice(0..old_lead, new_lead);
        self.list.splice(new_lead..new_lead, inserted);
        let body = new_lead + inserted;
        if !following && top.item_ix < old_lead {
            match gap {
                // Only the control changed (it shows "Loading…"): the view stays as it was.
                _ if inserted == 0 && new_lead == old_lead => self.list.scroll_to(top),
                Some(gap) if body > 0 && gap > px(0.) => self.list.scroll_to_item_end(body - 1, gap),
                _ => self.list.scroll_to(ListOffset {
                    item_ix: body,
                    offset_in_item: px(0.),
                }),
            }
        }
        // The timeline's end can change with the page; re-measure it.
        if self.rows.last() != rows.last() && !rows.is_empty() {
            let last = rows.len() - 1;
            self.list.splice(last..last + 1, 1);
        }
        true
    }

    /// `useDeferredWorkLoading`: an open fold loads the work its collapsed groups stand for.
    pub(super) fn load_deferred_work(&mut self, cx: &mut Context<Self>) {
        let wanted: Vec<(String, String)> = self
            .rows
            .iter()
            .filter_map(|row| match row {
                Row::TurnFold {
                    run_id,
                    expanded: true,
                    deferred,
                    work_error: false,
                    ..
                } => Some(deferred.iter().map(move |anchor| (run_id.clone(), anchor.clone()))),
                _ => None,
            })
            .flatten()
            .filter(|(_, anchor)| !self.paging.work_loading.contains(anchor))
            .collect();
        for (run_id, anchor) in wanted {
            self.paging.work_loading.insert(anchor.clone());
            let task = self.thread.update(cx, |store, cx| {
                store.load_earlier(None, Some(anchor.clone()), cx)
            });
            cx.spawn(async move |this, cx| {
                let result = task.await;
                let _ = this.update(cx, |this, cx| {
                    this.paging.work_loading.remove(&anchor);
                    if matches!(result, LoadEarlier::Error(_)) {
                        this.paging.work_failed.insert(run_id);
                        this.sync_rows(cx);
                    }
                });
            })
            .detach();
        }
    }

    /// A fold click: retries work that failed to load in an open fold, else folds or unfolds.
    pub(super) fn click_fold(&mut self, run_id: &str, expanded: bool, cx: &mut Context<Self>) {
        if self.paging.work_failed.remove(run_id) && expanded {
            self.sync_rows(cx);
            return;
        }
        self.thread.update(cx, |store, cx| store.toggle_fold(run_id, cx));
    }

    /// `TimelineHistoryControl`.
    pub(super) fn render_history(
        &self,
        loading: bool,
        error: Option<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let line = || div().h(px(1.)).flex_1().bg(theme.border.opacity(0.7));
        let foreground = theme.foreground;
        let thread = self.thread.clone();
        let has_more = self.thread.read(cx).detail.history.has_more;
        let control = v_flex()
            .gap(px(6.))
            .when(has_more, |column| {
                column.child(
                    h_flex()
                        .id("load-earlier-turns")
                        .w_full()
                        .items_center()
                        .gap_3()
                        .py(px(6.))
                        .tw_xs()
                        .text_color(theme.muted_foreground)
                        .when(!loading, |button| button.cursor_pointer())
                        .hover(move |s| s.text_color(foreground))
                        .child(line())
                        .child(div().flex_none().child(if loading {
                            "Loading earlier turns…"
                        } else {
                            "Load earlier turns"
                        }))
                        .child(line())
                        .when(!loading, |button| {
                            button.on_click(move |_, _, cx| {
                                thread
                                    .update(cx, |store, cx| store.load_earlier(None, None, cx))
                                    .detach();
                            })
                        }),
                )
            })
            .children(error.map(|error| {
                div()
                    .w_full()
                    .text_center()
                    .tw_xs()
                    .text_color(theme.muted_foreground)
                    .child(error)
            }));
        Self::lane(control, 8.)
    }

    /// `WorkHistorySkeleton`, under a fold whose work is loading. The web breathes the bars;
    /// here they hold still.
    pub(super) fn work_skeleton(cx: &App) -> AnyElement {
        let bar = cx.theme().muted_foreground.opacity(0.15);
        v_flex()
            .gap_2()
            .px_1()
            .pb_1()
            .pt_3()
            .children([0.4, 0.6, 1. / 3.].into_iter().map(|width| {
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(div().size(px(12.)).flex_none().rounded(px(4.)).bg(bar))
                    .child(div().w(relative(width)).h(px(10.)).rounded_full().bg(bar))
            }))
            .into_any_element()
    }

    /// Find's match is in history the window has not loaded: page toward it, once per window
    /// start (`useThreadFindNavigation`).
    pub(super) fn find_in_history(&mut self, key: &RevealKey, entry: &str, cx: &mut Context<Self>) {
        let detail = self.thread.read(cx).detail.clone();
        if detail.items.iter().any(|turn| entry_id(turn) == entry) {
            return;
        }
        let history = &detail.history;
        if !history.has_more || history.loading || history.error.is_some() {
            return;
        }
        if self.paging.find_pages.as_ref().is_none_or(|(k, _)| k != key) {
            self.paging.find_pages = Some((key.clone(), HashSet::new()));
        }
        let first = detail.items.first().map_or("first".to_owned(), |t| t.id.clone());
        let Some((_, pages)) = self.paging.find_pages.as_mut() else { return };
        if !pages.insert(first) {
            return;
        }
        let thread = self.thread.clone();
        let entry = entry.to_owned();
        cx.defer(move |cx| {
            thread
                .update(cx, |store, cx| store.load_earlier(Some(entry), None, cx))
                .detach();
        });
    }

    /// `loadCitedHistory`: pages toward the quoted response until it is loaded, the thread runs
    /// out of history or loading fails. True while the reveal waits on history.
    pub(super) fn cite_in_history(&mut self, message: &str, cx: &mut Context<Self>) -> bool {
        let detail = self.thread.read(cx).detail.clone();
        if !detail.loaded {
            return true;
        }
        let held = detail.items.iter().find(|t| {
            matches!(t.kind.as_str(), "user_message" | "assistant_message")
                && t.str("messageId") == Some(message)
        });
        if held.is_some() {
            self.paging.cite = None;
            return false;
        }
        if self.paging.cite.as_ref().is_none_or(|(m, ..)| m != message) {
            self.paging.cite = Some((message.to_owned(), 0, false));
        }
        let Some((_, pages, in_flight)) = self.paging.cite.as_mut() else {
            return false;
        };
        if *in_flight || detail.history.loading {
            return true;
        }
        let failed = |stores: &crate::state::Stores, title: &str, description: &str, cx: &mut App| {
            stores.show_toast(crate::state::Toast::warning(title.to_owned()).description(description.to_owned()), cx);
        };
        if !detail.history.has_more {
            self.cite.cancel_reveal();
            self.paging.cite = None;
            failed(
                &self.stores,
                "The cited response is unavailable",
                "It may have been removed. The selected text is still saved in your citation.",
                cx,
            );
            return true;
        }
        if *pages >= MAX_CITATION_PAGES {
            self.cite.cancel_reveal();
            self.paging.cite = None;
            failed(&self.stores, COULD_NOT_LOAD.0, COULD_NOT_LOAD.1, cx);
            return true;
        }
        *pages += 1;
        *in_flight = true;
        let message = message.to_owned();
        let thread = self.thread.clone();
        cx.spawn(async move |this, cx| {
            let task = thread.update(cx, |store, cx| store.load_earlier(Some(message.clone()), None, cx));
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Some((_, _, in_flight)) = this.paging.cite.as_mut() {
                    *in_flight = false;
                }
                let stop = match &result {
                    LoadEarlier::Error(_) => Some(COULD_NOT_LOAD),
                    // A noop page means nothing older is left to load.
                    LoadEarlier::Noop => Some((
                        "The cited response is unavailable",
                        "It may have been removed. The selected text is still saved in your citation.",
                    )),
                    _ => None,
                };
                if let Some((title, description)) = stop
                    && this.cite.revealing() == Some(message.as_str())
                {
                    this.cite.cancel_reveal();
                    this.paging.cite = None;
                    this.stores.show_toast(
                        crate::state::Toast::warning(title.to_owned()).description(description.to_owned()),
                        cx,
                    );
                }
                cx.notify();
            });
        })
        .detach();
        true
    }
}

const COULD_NOT_LOAD: (&str, &str) = (
    "Could not load the cited response",
    "Load earlier turns, then click the citation to try again. Your saved quote is unchanged.",
);
