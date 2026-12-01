//! `PullRequestChip`'s `PullRequestLinkPreview`: resting the pointer on a pull request chip a
//! project here can read opens its live card above the chip after a moment; the card stays while
//! the pointer is on the chip or the card, and closes a moment after it leaves both. A failed
//! read shows `PullRequestContextDetails` in the card instead.

use super::ComposerView;
use super::chip;
use super::chip_tips::{PullCard, pull_details};
use crate::model::change_request::Reference;
use crate::ui::pull_request::link_preview::{self, CLOSE_DELAY, OPEN_DELAY, Shown};
use gpui_kit::component::input::InlineTokenHoverEvent;
use gpui_kit::*;

pub(super) struct Hover {
    start: usize,
    id: SharedString,
    anchor: Bounds<Pixels>,
    reference: Reference,
    fallback: PullCard,
    shown: bool,
    over_card: bool,
    /// The open or close waiting to happen.
    timer: Option<Task<()>>,
    _reads: Option<Subscription>,
}

impl ComposerView {
    /// The pointer entered or left a chip.
    pub(super) fn hover_chip(&mut self, event: &InlineTokenHoverEvent, cx: &mut Context<Self>) {
        let start = event.range().start;
        let same = self
            .pr_hover
            .as_ref()
            .is_some_and(|hover| hover.start == start && hover.id == *event.token().id());
        if !event.is_hovered() {
            if same {
                self.leave_pull_request(cx);
            }
            return;
        }
        if same {
            if let Some(hover) = &mut self.pr_hover {
                hover.anchor = event.bounds();
                hover.timer = None;
            }
            return;
        }
        let card = chip::token_context_id(event.token().id())
            .and_then(|context_id| self.thread_record(context_id))
            .and_then(|record| self.pull_card(record, cx));
        let Some((reference, fallback)) = card.and_then(|card| Some((card.target.clone()?, card))) else {
            self.close_pull_request(cx);
            return;
        };
        let timer = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(OPEN_DELAY).await;
            let _ = this.update(cx, |this, cx| this.show_pull_request(cx));
        });
        self.pr_hover = Some(Hover {
            start,
            id: event.token().id().clone(),
            anchor: event.bounds(),
            reference,
            fallback,
            shown: false,
            over_card: false,
            timer: Some(timer),
            _reads: None,
        });
        cx.notify();
    }

    fn show_pull_request(&mut self, cx: &mut Context<Self>) {
        let Some(hover) = &mut self.pr_hover else { return };
        hover.shown = true;
        hover.timer = None;
        let store = link_preview::store(cx);
        let reference = hover.reference.clone();
        hover._reads = Some(cx.observe(&store, |_, _, cx| cx.notify()));
        store.update(cx, |store, cx| store.ensure(&reference, cx));
        cx.notify();
    }

    /// The pointer left the chip or the card: an open card lingers, a waiting one never opens.
    fn leave_pull_request(&mut self, cx: &mut Context<Self>) {
        let Some(hover) = &mut self.pr_hover else { return };
        if !hover.shown {
            self.close_pull_request(cx);
            return;
        }
        hover.timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(CLOSE_DELAY).await;
            let _ = this.update(cx, |this, cx| {
                if this.pr_hover.as_ref().is_some_and(|hover| !hover.over_card) {
                    this.close_pull_request(cx);
                }
            });
        }));
    }

    pub(super) fn close_pull_request(&mut self, cx: &mut Context<Self>) {
        if self.pr_hover.take().is_some() {
            cx.notify();
        }
    }

    /// The card above its chip, once it opened and has something to show.
    pub(super) fn render_pull_request_preview(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let hover = self.pr_hover.as_ref().filter(|hover| hover.shown)?;
        let present = self
            .input
            .read(cx)
            .tokens()
            .iter()
            .any(|span| span.range().start == hover.start && *span.token().id() == hover.id);
        if !present {
            return None;
        }
        let shown = link_preview::store(cx).read(cx).shown(&hover.reference);
        let content = match shown {
            Shown::Card(preview) => link_preview::card(&preview, window, cx).into_any_element(),
            Shown::Nothing => {
                let summary = link_preview::summary(&hover.reference, cx)?;
                link_preview::card(&summary, window, cx).into_any_element()
            }
            Shown::Failed => match link_preview::summary(&hover.reference, cx) {
                Some(summary) => link_preview::card(&summary, window, cx).into_any_element(),
                None => div().p_3().child(pull_details(&hover.fallback, cx)).into_any_element(),
            },
        };
        let anchor = hover.anchor;
        let card = link_preview::popup(content, cx)
            .id("composer-pull-request-preview")
            .occlude()
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                let Some(hover) = &mut this.pr_hover else { return };
                hover.over_card = *hovered;
                if *hovered {
                    hover.timer = None;
                } else {
                    this.leave_pull_request(cx);
                }
            }));
        Some(
            deferred(
                anchored()
                    .position(point(anchor.center().x, anchor.top() - px(6.)))
                    .anchor(Anchor::BottomCenter)
                    .snap_to_window_with_margin(px(16.))
                    .child(card),
            )
            .with_priority(3)
            .into_any_element(),
        )
    }
}
