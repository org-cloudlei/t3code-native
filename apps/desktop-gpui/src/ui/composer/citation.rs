//! Citations in the composer: inserting a selected passage as a chip (`citeAssistantText`) and
//! the chip's comment editor (`AssistantCitationChip`, `AssistantCitationCommentEditor`).

use super::ComposerView;
use crate::ui::markdown::{Citation, links};
use crate::ui::widgets::Typography;
use crate::ui::{citation, dialog, popup};
use gpui_kit::component::input::{self, InputEvent, Textarea, TextareaState};
use gpui_kit::component::{ActiveTheme, Sizable, h_flex};
use gpui_kit::component::input::InlineTokenClickEvent;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

/// `ASSISTANT_CITATION_MAX_COMMENT_LENGTH`, in UTF-16 units.
const MAX_COMMENT_UNITS: usize = 8_000;
/// `PopoverPopup width="md"`.
const WIDTH: f32 = 320.;

/// An open comment editor: the citation it edits, the text box, and what it is anchored to.
pub(super) struct Editor {
    citation: Citation,
    input: Entity<TextareaState>,
    /// The source selection's last line (the editor opens under it), or the chip (above it).
    anchor: Bounds<Pixels>,
    below: bool,
    /// The response's markdown, marked while the editor is open.
    entry: Option<String>,
    /// Dictation into the comment.
    voice: Entity<super::voice::VoiceField>,
    _subscription: Subscription,
}

impl ComposerView {
    /// `citeAssistantText`: the passage as a chip at the caret, then its comment editor under the
    /// source. An open question owns the composer, and its answer would not carry the quote.
    pub fn cite(
        &mut self,
        citation: Citation,
        anchor: Bounds<Pixels>,
        entry: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.has_question(cx) {
            return false;
        }
        let markdown = citation.markdown();
        let value = self.input.read(cx).value().to_string();
        let cursor = self.input.read(cx).cursor().min(value.len());
        let lead = cursor > 0
            && !value[..cursor]
                .chars()
                .next_back()
                .is_some_and(char::is_whitespace);
        // `extendReplacementRangeForTrailingSpace`: the space after the chip is not doubled.
        let end = if value[cursor..].starts_with(' ') {
            cursor + 1
        } else {
            cursor
        };
        let text = format!("{}{markdown} ", if lead { " " } else { "" });
        self.replace_range(cursor, end, &text, window, cx);
        self.open_citation_editor(citation, anchor, true, Some(entry), window, cx);
        true
    }

    /// A click on a citation chip: its pencil opens the comment editor, its label the source.
    pub(super) fn open_citation_chip(
        &mut self,
        href: String,
        event: &InlineTokenClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(citation) = links::citation(&href) else {
            return;
        };
        let bounds = event.bounds();
        // `ContextChipAction`: the last `1em` (and its `0.17em` margin) of the chip.
        let pencil = bounds.right() - px(14. * 1.17);
        let position = event.click().position();
        if position.x >= pencil {
            self.open_citation_editor(citation, bounds, false, None, window, cx);
        } else {
            citation::reveal(&citation, window, cx);
        }
    }

    fn open_citation_editor(
        &mut self,
        citation: Citation,
        anchor: Bounds<Pixels>,
        below: bool,
        entry: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_citation_editor(cx);
        let comment = citation.comment.clone().unwrap_or_default();
        let input = cx.new(|cx| {
            let mut state = TextareaState::new(window, cx)
                .auto_grow(2, 7)
                .placeholder(crate::i18n::t("Add an optional comment..."));
            state.set_value(comment, window, cx);
            state
        });
        let subscription = cx.subscribe(&input, |_, _, event: &InputEvent, cx| {
            if let InputEvent::Change = event {
                cx.notify();
            }
        });
        input.update(cx, |state, cx| state.focus(window, cx));
        let route = self.route(cx);
        let environment = match &route {
            crate::state::Route::Thread(id) => self.stores.thread_env(id, cx),
            _ => self.stores.view_env(cx),
        };
        let voice = super::voice::text_field(
            &input,
            super::voice::Sync {
                owner: serde_json::json!([
                    "citation",
                    environment.as_str(),
                    citation.thread_id,
                    citation.message_id,
                    citation.message_id,
                    citation.start,
                    citation.end
                ])
                .to_string(),
                label: None,
                environment,
                project: None,
                disabled: false,
                presented: true,
            },
            cx,
        );
        if let Some(entry) = &entry {
            citation::mark_for_comment(entry, &citation, cx);
        }
        self.citation_editor = Some(Editor {
            citation,
            input,
            anchor,
            below,
            entry,
            voice,
            _subscription: subscription,
        });
        cx.notify();
    }

    fn close_citation_editor(&mut self, cx: &mut Context<Self>) {
        if let Some(editor) = self.citation_editor.take()
            && let Some(entry) = &editor.entry
        {
            citation::clear_comment_mark(entry);
        }
        cx.notify();
    }

    /// Cancel: the editor closes and the composer takes focus back.
    fn cancel_citation_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_citation_editor(cx);
        self.focus(window, cx);
    }

    /// `withAssistantCitationComment`: the chip's citation rewritten with the comment. Returns
    /// false while the comment is too long.
    fn save_citation_comment(&mut self, send: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(editor) = &self.citation_editor else {
            return false;
        };
        // `submitAfterDictation`: a running dictation lands in the comment, then it saves.
        if editor.voice.read(cx).blocks_submission(cx) {
            let voice = editor.voice.clone();
            let composer = cx.entity().downgrade();
            let save: crate::voice::session::Submit = std::rc::Rc::new(move |_, window, cx| {
                let _ = composer.update(cx, |this, cx| this.save_citation_comment(send, window, cx));
            });
            voice.update(cx, |voice, cx| voice.submit_after_dictation(save, window, cx));
            return true;
        }
        let comment = editor.input.read(cx).value().to_string();
        if comment.encode_utf16().count() > MAX_COMMENT_UNITS {
            return false;
        }
        let old = editor.citation.markdown();
        let mut next = editor.citation.clone();
        let trimmed = comment.trim();
        next.comment = (!trimmed.is_empty()).then(|| trimmed.to_owned());
        let value = self.input.read(cx).value().to_string();
        if let Some(start) = value.find(&old)
            && next != editor.citation
        {
            self.replace_range(start, start + old.len(), &next.markdown(), window, cx);
        }
        self.close_citation_editor(cx);
        self.focus(window, cx);
        if send {
            self.submit(false, window, cx);
        }
        true
    }

    /// The comment editor's popover, under the cited source or above its chip.
    pub(super) fn render_citation_editor(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let editor = self.citation_editor.as_ref()?;
        let theme = cx.theme().clone();
        let comment = editor.input.read(cx).value().to_string();
        let too_long = comment.encode_utf16().count() > MAX_COMMENT_UNITS;
        let anchor = editor.anchor;
        let (position, corner) = if editor.below {
            (point(anchor.right(), anchor.bottom() + px(4.)), Anchor::TopRight)
        } else {
            (point(anchor.right(), anchor.top() - px(4.)), Anchor::BottomRight)
        };
        let save_label = if too_long {
            crate::i18n::t("Shorten comment")
        } else {
            crate::i18n::t_ctx("Save", "verb, saves the comment")
        };
        let dictating = editor.voice.read(cx).blocks_submission(cx);
        let preparing = editor.voice.read(cx).preparing(cx);
        let preview = super::voice::text_field_preview(&editor.voice, cx);
        let body = popup::surface(cx)
            .id("citation-comment-editor")
            .w(px(WIDTH))
            .p_2()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            // A press elsewhere keeps what was typed (`resolveAssistantCitationCommentDismissal`).
            .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                // The voice setup dialog sits outside the popover and keeps it open.
                if this.citation_editor.as_ref().is_some_and(|e| e.voice.read(cx).setup.open) {
                    return;
                }
                if !this.save_citation_comment(false, window, cx) {
                    this.close_citation_editor(cx);
                }
            }))
            // The text box binds these keys as actions, which dispatch before key-down
            // listeners: Enter saves, mod+Enter saves and sends, Shift+Enter breaks the line.
            .capture_action(cx.listener(|this, action: &input::Enter, window, cx| {
                if action.shift {
                    return;
                }
                cx.stop_propagation();
                this.save_citation_comment(action.secondary, window, cx);
            }))
            .capture_action(cx.listener(|this, _: &input::Escape, window, cx| {
                cx.stop_propagation();
                if let Some(editor) = &this.citation_editor
                    && editor.voice.read(cx).state(cx).phase != crate::voice::state::Phase::Idle
                {
                    editor.voice.update(cx, |voice, cx| voice.cancel(cx));
                    return;
                }
                this.cancel_citation_comment(window, cx);
            }))
            .child(
                div().px_1().py(px(6.)).child(
                    Textarea::new(&editor.input)
                        .appearance(false)
                        .xsmall()
                        .tw_sm()
                        .w_full()
                        .min_h(px(64.))
                        .max_h(px(160.))
                        .readonly(dictating),
                ),
            )
            .when(too_long, |d| {
                d.child(
                    div()
                        .pt_1()
                        .tw_xs()
                        .text_color(theme.danger)
                        .child(crate::i18n::t_text(
                            "Comments can contain up to {1} characters.",
                            &[&crate::i18n::number(MAX_COMMENT_UNITS)],
                            None,
                        )),
                )
            })
            .children(preview.map(|preview| div().mt_2().child(preview)))
            .child(
                h_flex()
                    .mt_2()
                    .flex_wrap()
                    .justify_end()
                    .gap_2()
                    .child(editor.voice.clone())
                    .child(
                        xs_button("citation-comment-cancel", crate::i18n::t_jsx("Cancel"), dialog::Variant::Outline, true, cx)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.cancel_citation_comment(window, cx)
                            })),
                    )
                    .child(
                        xs_button(
                            "citation-comment-save",
                            save_label,
                            dialog::Variant::Primary,
                            !preparing && (!too_long || dictating),
                            cx,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.save_citation_comment(false, window, cx);
                        })),
                    ),
            );
        Some(
            deferred(
                anchored()
                    .position(position)
                    .anchor(corner)
                    .snap_to_window_with_margin(px(8.))
                    .child(body),
            )
            .with_priority(3)
            .into_any_element(),
        )
    }
}

/// `Button size="xs"`: 24px tall, `text-xs`.
fn xs_button(
    id: &'static str,
    label: String,
    variant: dialog::Variant,
    enabled: bool,
    cx: &App,
) -> Stateful<Div> {
    dialog::button_with(id, None, label, variant, enabled, cx)
        .h(px(24.))
        .px(px(7.))
        .gap(px(6.))
        .tw_xs()
}
