//! What clicking a composer chip opens (`ContextChipPopover`): a skill's description and its
//! instructions (`SkillChipPopover`), a model's provider and source (`ModelMentionChip`), and a
//! review comment's file, lines, note and diff (`ComposerReviewCommentDetails`).

use super::ComposerView;
use super::chip;
use crate::i18n::{t, t_ctx_with, t_jsx, t_with};
use crate::ui::dialog::Variant;
use crate::ui::markdown::syntax;
use crate::ui::popup;
use crate::ui::widgets::Typography;
use gpui_kit::component::input::InlineTokenClickEvent;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::Value;
use std::ops::Range;
use std::rc::Rc;

/// `PopoverPopup width="lg"`.
const WIDTH: f32 = 384.;
/// `ReadOnlySourcePreview`'s lines.
const CODE_SIZE: f32 = 13.;
const CODE_LINE: f32 = 20.;

#[derive(Clone)]
pub(super) enum Details {
    Skill {
        label: String,
        description: Option<String>,
        /// The instructions file, when the provider names one.
        path: Option<String>,
    },
    Model {
        label: String,
        provider: String,
        source: String,
    },
    Review(Rc<Review>),
}

/// A review comment's record, with its diff split into highlighted lines once.
pub(super) struct Review {
    file_path: String,
    section: String,
    range: String,
    text: String,
    diff: SharedString,
    lines: Vec<Range<usize>>,
    highlights: syntax::Highlights,
}

/// The open popover: the chip it hangs off (by its token's start and id) and what it shows.
pub(super) struct Open {
    start: usize,
    id: SharedString,
    anchor: Bounds<Pixels>,
    details: Details,
}

/// `reviewCommentSectionText`: the record keeps English section titles; known ones translate.
pub fn section_text(title: &str) -> String {
    match title {
        "File comment" => t("File comment"),
        "Review guide" => t("Review guide"),
        _ => match title.strip_prefix("PR #").and_then(|rest| rest.strip_suffix(" review")) {
            Some(number) if !number.is_empty() && number.chars().all(|c| c.is_ascii_digit()) => {
                t_with("PR #{number} review", &[("number", number)])
            }
            _ => title.to_owned(),
        },
    }
}

/// `reviewCommentRangeText`: "+12 to +15" or "L3 to L9" in the UI's words.
pub fn range_text(label: &str) -> String {
    let bound = |part: &str| {
        let rest = part.strip_prefix(['+', '-']).unwrap_or(part);
        let digits = rest.strip_prefix('L').unwrap_or(rest);
        !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
    };
    match label.split_once(" to ") {
        Some((start, end)) if bound(start) && bound(end) => t_ctx_with(
            "{start} to {end}",
            "a range of lines in a file or diff",
            &[("start", start), ("end", end)],
        ),
        _ => label.to_owned(),
    }
}

fn split_lines(text: &str) -> Vec<Range<usize>> {
    let mut lines = Vec::new();
    let mut start = 0;
    for (index, byte) in text.bytes().enumerate() {
        if byte == b'\n' {
            lines.push(start..index);
            start = index + 1;
        }
    }
    lines.push(start..text.len());
    lines
}

impl Review {
    fn new(record: &Value, dark: bool) -> Self {
        let text = |key: &str| record.get(key).and_then(Value::as_str).unwrap_or_default();
        let diff: SharedString = text("diff").trim().to_owned().into();
        let lines = if diff.is_empty() { Vec::new() } else { split_lines(&diff) };
        let highlights = syntax::highlight(&"diff".into(), &diff, dark);
        Self {
            file_path: text("filePath").to_owned(),
            section: section_text(text("sectionTitle")),
            range: range_text(text("rangeLabel")),
            text: text("text").trim().to_owned(),
            diff,
            lines,
            highlights,
        }
    }

    fn line(&self, index: usize) -> (SharedString, Vec<(Range<usize>, HighlightStyle)>) {
        let range = self.lines[index].clone();
        let text: SharedString = self.diff[range.clone()].trim_end_matches('\r').to_owned().into();
        let first = self.highlights.partition_point(|(r, _)| r.end <= range.start);
        let styles = self.highlights[first..]
            .iter()
            .take_while(|(r, _)| r.start < range.end)
            .filter_map(|(r, style)| {
                let start = r.start.max(range.start) - range.start;
                let end = (r.end.min(range.end) - range.start).min(text.len());
                (start < end).then_some((start..end, *style))
            })
            .collect();
        (text, styles)
    }
}

impl ComposerView {
    /// What a click on this chip opens, if it opens a popover.
    fn chip_details(&self, event: &InlineTokenClickEvent, cx: &App) -> Option<Details> {
        let id = event.token().id();
        if let Some(name) = chip::token_skill(id) {
            let skill = self
                .provider_catalog(cx)
                .0
                .into_iter()
                .find(|skill| skill.name == name && skill.user_invocable)?;
            return Some(Details::Skill {
                label: skill.label().to_owned(),
                // `skillPopoverDescription`.
                description: skill.description.clone().or(skill.short_description.clone()),
                path: Some(skill.path.clone()).filter(|path| !path.is_empty()),
            });
        }
        if let Some((instance, model)) = chip::token_model(id) {
            let config = &self.stores.view_config(cx).read(cx).config;
            let provider = config.provider(instance)?;
            let option = provider.model(model)?;
            return Some(Details::Model {
                label: crate::ui::model_picker::model_display_name(&option.name, option.sub_provider.as_deref()),
                provider: option.sub_provider.clone().unwrap_or_else(|| provider.display_name.clone()),
                source: event.token().text().to_string(),
            });
        }
        if matches!(chip::token_icon(id), chip::ChipIcon::ReviewComment | chip::ChipIcon::PullRequest(_)) {
            let record = self.thread_record(chip::token_context_id(id)?)?;
            // A pull request with its metadata opens the pull request instead.
            if record.get("pullRequest").is_some_and(Value::is_object) {
                return None;
            }
            return Some(Details::Review(Rc::new(Review::new(record, cx.theme().is_dark()))));
        }
        None
    }

    /// A click on a skill, model or review comment chip toggles its popover.
    pub(super) fn toggle_chip_popover(&mut self, event: &InlineTokenClickEvent, cx: &mut Context<Self>) -> bool {
        let start = event.range().start;
        if self.chip_popover.as_ref().is_some_and(|open| open.start == start && open.id == *event.token().id()) {
            self.chip_popover = None;
            cx.notify();
            return true;
        }
        let Some(details) = self.chip_details(event, cx) else {
            return false;
        };
        self.chip_popover = Some(Open {
            start,
            id: event.token().id().clone(),
            anchor: event.bounds(),
            details,
        });
        cx.notify();
        true
    }

    pub(super) fn close_chip_popover(&mut self, cx: &mut Context<Self>) -> bool {
        let open = self.chip_popover.take().is_some();
        if open {
            cx.notify();
        }
        open
    }

    /// The popover over its chip, while the chip is still in the prompt.
    pub(super) fn render_chip_popover(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let open = self.chip_popover.as_ref()?;
        let present = self
            .input
            .read(cx)
            .tokens()
            .iter()
            .any(|span| span.range().start == open.start && *span.token().id() == open.id);
        if !present {
            return None;
        }
        let theme = cx.theme().clone();
        let body: AnyElement = match &open.details {
            Details::Skill { label, description, path } => {
                let path = path.clone();
                v_flex()
                    .gap_3()
                    .p_2()
                    .tw_sm()
                    .child(div().font_weight(FontWeight::MEDIUM).child(label.clone()))
                    .child(div().child(
                        description.clone().unwrap_or_else(|| t("No description is available for this skill.")),
                    ))
                    .when_some(path, |d, path| {
                        d.child(
                            h_flex().child(
                                crate::ui::pull_request::parts::sm_button(
                                    "skill-chip-instructions",
                                    t_jsx("View instructions"),
                                    Variant::Outline,
                                    true,
                                    cx,
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.close_chip_popover(cx);
                                    crate::ui::right_panel::open_file(&this.stores, &path, cx);
                                })),
                            ),
                        )
                    })
                    .into_any_element()
            }
            Details::Model { label, provider, source } => v_flex()
                .gap_1()
                .p_2()
                .tw_sm()
                .child(div().font_weight(FontWeight::MEDIUM).child(label.clone()))
                .child(div().text_color(theme.muted_foreground).child(provider.clone()))
                .child(
                    div()
                        .font_family(theme.mono_font_family.clone())
                        .tw_xs()
                        .text_color(theme.muted_foreground)
                        .child(source.clone()),
                )
                .into_any_element(),
            Details::Review(review) => review_details(review.clone(), cx),
        };
        let anchor = open.anchor;
        let popover = popup::surface(cx)
            .id("composer-chip-popover")
            .w(px(WIDTH))
            .max_w(px(f32::MAX))
            .py_2()
            .px_3()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            // A press on the chip itself toggles the popover through its click.
            .on_mouse_down_out(cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                if !anchor.contains(&event.position) {
                    this.close_chip_popover(cx);
                }
            }))
            .child(body);
        Some(
            deferred(
                anchored()
                    .position(point(anchor.center().x, anchor.top() - px(4.)))
                    .anchor(Anchor::BottomCenter)
                    .snap_to_window_with_margin(px(16.))
                    .child(popover),
            )
            .with_priority(3)
            .into_any_element(),
        )
    }
}

/// `ComposerReviewCommentDetails`.
fn review_details(review: Rc<Review>, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let extra = crate::theme::extra(cx);
    let lines = review.lines.len();
    let digits = lines.to_string().len().max(2);
    let gutter = (digits as f32 * CODE_SIZE * 0.6 + 17.).round();
    let mono = theme.mono_font_family.clone();
    let (muted, foreground) = (theme.muted_foreground, theme.foreground);
    let source = (lines > 0).then(|| {
        let review = review.clone();
        v_flex()
            .h(px(256.))
            .min_h_0()
            .overflow_hidden()
            .rounded(px(6.))
            .border_1()
            .border_color(theme.border)
            .child(div().h(px(8.)).flex_none())
            .child(
                uniform_list("review-comment-diff", lines, move |range, _, _| {
                    range
                        .map(|index| {
                            let (text, highlights) = review.line(index);
                            h_flex()
                                .w_full()
                                .items_start()
                                .font_family(mono.clone())
                                .tw(CODE_SIZE, CODE_LINE)
                                .child(
                                    div()
                                        .w(px(gutter))
                                        .flex_none()
                                        .pr(px(9.))
                                        .text_right()
                                        .text_color(muted)
                                        .child((index + 1).to_string()),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .pl_2()
                                        .pr_3()
                                        .whitespace_nowrap()
                                        .overflow_hidden()
                                        .text_color(foreground)
                                        .child(StyledText::new(text).with_highlights(highlights)),
                                )
                                .into_any_element()
                        })
                        .collect()
                })
                .flex_1()
                .min_h_0(),
            )
    });
    v_flex()
        .gap_2()
        .overflow_hidden()
        .rounded(px(8.))
        .border_1()
        .border_color(theme.border.opacity(0.7))
        .bg(theme.background.opacity(0.7))
        .p_3()
        .child(
            v_flex()
                .gap_1()
                .child(
                    div()
                        .truncate()
                        .tw_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.foreground)
                        .child(review.file_path.clone()),
                )
                .child(
                    div()
                        .tw_2xs()
                        .text_color(extra.secondary_label)
                        .child(format!("{} · {}", review.section, review.range)),
                ),
        )
        .when(!review.text.is_empty(), |d| {
            d.child(crate::ui::markdown::markdown("review-comment-popover-text", &review.text))
        })
        .children(source)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{range_text, section_text};

    #[test]
    fn review_labels_read_in_the_ui_language() {
        assert_eq!(section_text("File comment"), "File comment");
        assert_eq!(section_text("PR #12 review"), "PR #12 review");
        assert_eq!(section_text("src/a.ts"), "src/a.ts");
        assert_eq!(range_text("+12 to +15"), "+12 to +15");
        assert_eq!(range_text("L3 to L9"), "L3 to L9");
        assert_eq!(range_text("comment"), "comment");
        assert_eq!(range_text("x to y"), "x to y");
    }
}
