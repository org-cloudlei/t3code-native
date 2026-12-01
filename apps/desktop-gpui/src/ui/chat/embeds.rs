//! The timeline's side of media and citations: a sent message's pictures, `html_render` pages,
//! the Cite button over a selected response, and bringing a quoted response into view.

use super::ChatView;
use crate::model::thread::TurnItem;
use crate::model::timeline::Row;
use crate::ui::citation::{self, Reveal, Source};
use crate::ui::markdown::Place;
use crate::ui::media;
use gpui_kit::*;

impl ChatView {
    /// Where this timeline's messages resolve their paths and media.
    pub(super) fn place(&self, cx: &App) -> Place {
        Place::of_thread(self.thread.read(cx).thread_id.as_deref(), cx)
    }

    /// The pictures and videos a sent message shows, above its bubble or alone.
    pub(super) fn user_media(
        &self,
        turn: &TurnItem,
        above_text: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        let attachments = media::attachments::of_message(&turn.raw);
        media::attachments::block(&turn.id, &attachments, above_text, window, cx)
    }

    /// The page a completed `html_render` call published, in place of its tool row.
    pub(super) fn html_render(
        &self,
        turn: &TurnItem,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        let reference = media::html_render::reference(&turn.raw)?;
        let thread = self.thread.read(cx).thread_id.clone();
        let width = match self.html_lane.get() {
            Some((width, _)) => px(width),
            None => self.lane_width.get(),
        };
        Some(media::html_render::frame(
            &turn.id,
            &reference,
            thread.as_deref(),
            width,
            window,
            cx,
        ))
    }

    /// The messages laid out last frame, as citations of their text would name them.
    fn cite_sources(&self, cx: &App) -> Vec<Source> {
        let detail = self.thread.read(cx).detail.clone();
        let thread_id = self.thread.read(cx).thread_id.clone().unwrap_or_default();
        let environment = citation::environment_id(cx);
        self.rows
            .iter()
            .enumerate()
            .filter(|(index, _)| self.list.bounds_for_item(*index).is_some())
            .filter_map(|(_, row)| {
                let (item, citable, prefix) = match row {
                    Row::Assistant { item, .. } => (*item, true, "msg"),
                    Row::User { item, .. } => (*item, false, "msg"),
                    Row::Plan { item } => (*item, false, "plan"),
                    _ => return None,
                };
                let turn = detail.items.get(item)?;
                Some(Source {
                    entry: format!("{prefix}-{}", turn.id),
                    message: citable.then(|| {
                        (
                            environment.clone(),
                            thread_id.clone(),
                            super::entry_id(turn).to_owned(),
                        )
                    }),
                })
            })
            .collect()
    }

    pub(super) fn cite_pressed(&mut self, position: Point<Pixels>, primary: bool, cx: &mut Context<Self>) {
        if self.cite.pressed(position, primary) {
            cx.notify();
        }
    }

    /// A release that may have ended a selection, which the drag has already painted: the button
    /// shows once the release's own effects have run (`observeSelectionActions` waits too).
    pub(super) fn cite_released(
        &mut self,
        position: Point<Pixels>,
        multi_click: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.cite.released() {
            return;
        }
        // A double or triple click anchors the button under the selection.
        let pointer = (!multi_click).then_some(position);
        cx.defer_in(window, move |this, window, cx| {
            let sources = this.cite_sources(cx);
            this.cite.show(&sources, pointer, window);
            cx.notify();
        });
    }

    pub(super) fn cite_scrolled(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(scroll) = self.cite.scrolled() else {
            return;
        };
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(citation::SCROLL_SETTLE).await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.cite.settled(scroll) {
                    let sources = this.cite_sources(cx);
                    this.cite.show(&sources, None, window);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The Cite button, which puts the selection into the composer as a citation.
    pub(super) fn render_cite(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let composer = self.composer.clone();
        let view = cx.entity().downgrade();
        let dismiss = cx.entity().downgrade();
        self.cite.render(
            move |citation, anchor, entry, window, cx| {
                let inserted = composer.update(cx, |composer, cx| {
                    composer.cite(citation, anchor, entry, window, cx)
                });
                if !inserted {
                    crate::state::Stores::get(cx).show_toast(
                        crate::state::Toast::warning(crate::i18n::t("The composer is not ready")).description(
                            crate::i18n::t("Try citing the selection after the connection or pending input is resolved."),
                        ),
                        cx,
                    );
                }
                let _ = view.update(cx, |_, cx| cx.notify());
            },
            move |_, cx| {
                let _ = dismiss.update(cx, |this, cx| {
                    this.cite.dismiss();
                    cx.notify();
                });
            },
            window,
            cx,
        )
    }

    /// `AssistantCitationSource`: brings a quote the route was opened for into view, one frame
    /// at a time, and marks it.
    pub(super) fn reveal_citation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(thread_id) = self.thread.read(cx).thread_id.clone() else {
            return;
        };
        if let Some(quote) = citation::take_reveal(&thread_id, cx) {
            self.cite.start_reveal(quote);
        }
        let Some(message) = self.cite.revealing().map(str::to_owned) else {
            return;
        };
        if self.cite_in_history(&message, cx) {
            return;
        }
        let detail = self.thread.read(cx).detail.clone();
        let row = self.find_row(&message, &detail);
        let entry = row.and_then(|row| match self.rows.get(row)? {
            Row::Assistant { item, .. } => detail
                .items
                .get(*item)
                .map(|turn| format!("msg-{}", turn.id)),
            _ => None,
        });
        let laid_out = row.is_some_and(|row| self.list.bounds_for_item(row).is_some());
        let view = cx.entity_id();
        let (reveal, again) =
            self.cite
                .step_reveal(row, entry.as_deref(), laid_out, view, window, cx);
        match reveal {
            Some(Reveal::Row(row)) => {
                self.list.scroll_to(ListOffset {
                    item_ix: row,
                    offset_in_item: px(0.),
                });
            }
            Some(Reveal::By(delta)) => self.list.scroll_by(delta),
            None => {}
        }
        if again {
            cx.on_next_frame(window, |_, _, cx| cx.notify());
        }
    }
}
