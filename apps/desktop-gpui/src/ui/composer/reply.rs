//! Replying to a response: `replyToResponse` and the "Replying to" notice
//! (`replyBannerItems` in `chat/ChatComposer.tsx`, drawn as `ComposerBannerStack`'s `NoticeCard`).

use super::ComposerView;
use super::notices::{Notice, Variant, glyph};
use crate::model::prompt;
use crate::state::Route;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::ActiveTheme;
use gpui_kit::*;
use serde_json::Value;

impl ComposerView {
    /// `replyToResponse`: an open question owns the composer, and its answer would not carry
    /// the reply.
    pub fn reply_to(&mut self, record: Value, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.has_question(cx) || !matches!(self.route(cx), Route::Thread(_)) {
            return false;
        }
        self.replies.insert(self.route_key.clone(), record);
        self.focus(window, cx);
        cx.notify();
        true
    }

    /// The notice above the composer while a reply waits for the next message.
    pub(super) fn reply_notice(&self, cx: &mut Context<Self>) -> Option<Notice> {
        if self.has_question(cx) {
            return None;
        }
        let record = self.replies.get(&self.route_key)?;
        let citation = record.get("citation")?;
        let label = prompt::citation_label(citation.get("text").and_then(Value::as_str)?);
        let source_thread = citation
            .get("threadId")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let foreground = cx.theme().foreground;
        let stores = self.stores.clone();
        let key = self.route_key.clone();
        let source = div()
            .id("reply-source")
            .truncate()
            .cursor_pointer()
            .hover(move |d| d.text_color(foreground))
            .child(label)
            .on_click(move |_, _, cx| {
                // `assistantCitationNavigation`: to the cited thread.
                if let Some(thread) = &source_thread
                    && stores.shell.read(cx).shell.thread(thread).is_some()
                {
                    stores.navigate(Route::Thread(thread.clone()), cx);
                }
            });
        Some(
            Notice::new(
                "reply-to",
                glyph(Lucide::Reply, cx),
                crate::i18n::t_ctx("Replying to", "banner title; the message being replied to follows"),
            )
                .variant(Variant::Default)
                .description(source.into_any_element())
                .dismiss(
                    crate::i18n::t("Cancel reply"),
                    cx.listener(move |this, _, _, cx| {
                        this.replies.remove(&key);
                        cx.notify();
                    }),
                ),
        )
    }
}
