//! `TimelineMinimap`: one strip per user message in the timeline's left gutter. Strips for
//! messages on screen are darker; hovering fans out a fisheye and previews the turn, and a click
//! jumps there. Layout constants are `MessagesTimeline.logic.ts`'s.

use super::widgets::Typography;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

const ITEM_SPACING: f32 = 8.;
pub const MIN_ITEMS: usize = 2;
const PERSISTENT_GUTTER: f32 = 48.;
const HIT_STRIP_LEFT: f32 = 32.;
const HIT_STRIP_MAX_WIDTH: f32 = 40.;
const MIN_MARK_SPACING: f32 = 5.;

/// A user message and the turn's final answer, for the preview.
pub struct Item {
    pub row: usize,
    pub user: String,
    pub assistant: Option<String>,
    pub in_view: bool,
}

/// `resolveTimelineMinimapHeightStyle`: 8px per gap, capped at the timeline height less 14.75rem
/// (never under 4rem).
pub fn rail_height(items: usize, timeline_height: Pixels) -> Pixels {
    let natural = px(((items.max(1) - 1) as f32 * ITEM_SPACING).max(1.));
    natural.min((timeline_height - px(236.)).max(px(64.)))
}

/// `resolveTimelineMinimapTopPercent`, as a fraction.
fn top_fraction(index: usize, count: usize) -> f32 {
    if count <= 1 {
        0.
    } else {
        index.min(count - 1) as f32 / (count - 1) as f32
    }
}

/// `resolveTimelineMinimapMarkCount`: strips merge once they would sit closer than 5px.
pub fn mark_count(items: usize, rail: Pixels) -> usize {
    if rail <= px(0.) {
        return items;
    }
    let capacity = (rail / px(MIN_MARK_SPACING)).floor() as usize + 1;
    items.min(capacity.max(2))
}

/// `resolveTimelineMinimapMarkIndex`.
pub fn mark_index(item: usize, items: usize, marks: usize) -> usize {
    if marks >= items {
        item
    } else {
        ((item as f32 / (items - 1) as f32) * (marks - 1) as f32).round() as usize
    }
}

/// `resolveTimelineMinimapIndexFromPointer`.
pub fn index_from_pointer(items: usize, rail_top: Pixels, rail: Pixels, y: Pixels) -> Option<usize> {
    if items == 0 || rail <= px(0.) {
        return None;
    }
    if items == 1 {
        return Some(0);
    }
    let progress = ((y - rail_top) / rail).clamp(0., 1.);
    Some(((progress * (items - 1) as f32).round() as usize).min(items - 1))
}

/// `resolveTimelineMinimapHitStrip`: the hover target in the gutter beside the lane.
pub fn hit_strip(side_gutter: Pixels) -> (Pixels, Pixels) {
    let gutter = side_gutter.max(px(0.)).floor();
    if gutter < px(HIT_STRIP_LEFT + 14.) {
        return (px(0.), gutter.min(px(8.)));
    }
    (
        px(HIT_STRIP_LEFT),
        px(HIT_STRIP_MAX_WIDTH).min(gutter - px(HIT_STRIP_LEFT)),
    )
}

pub fn persistent(side_gutter: Pixels) -> bool {
    side_gutter >= px(PERSISTENT_GUTTER)
}

/// The strip column, positioned in a container that spans the timeline (and the header above it).
#[allow(clippy::too_many_arguments)]
pub fn render(
    items: &[Item],
    active: Option<usize>,
    side_gutter: Pixels,
    container_height: Pixels,
    visible: bool,
    on_hover: impl Fn(Option<usize>, &mut App) + 'static,
    on_select: impl Fn(usize, &mut App) + 'static,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let rail = rail_height(items.len(), container_height);
    let marks = mark_count(items.len(), rail);
    let (strip_left, strip_width) = hit_strip(side_gutter);
    let active_mark = active.map(|a| mark_index(a, items.len(), marks));
    let muted = theme.muted_foreground;
    let ink = theme.foreground.opacity(0.55);
    let rail_top = (container_height - rail) / 2.;
    let count = items.len();
    let on_hover = std::rc::Rc::new(on_hover);
    let leave = on_hover.clone();
    let mut rail_el = div()
        .id("minimap-rail")
        .absolute()
        .left(strip_left)
        .w(strip_width)
        .top(rail_top)
        .h(rail)
        .cursor_pointer()
        .on_mouse_move(move |event, _, cx| {
            on_hover(index_from_pointer(count, rail_top, rail, event.position.y), cx)
        })
        .on_hover(move |hovered, _, cx| {
            if !*hovered {
                leave(None, cx)
            }
        })
        .on_mouse_down(MouseButton::Left, move |event, _, cx| {
            if let Some(index) = index_from_pointer(count, rail_top, rail, event.position.y) {
                on_select(index, cx);
            }
        });
    for mark in 0..marks {
        let in_view = items
            .iter()
            .enumerate()
            .any(|(i, item)| item.in_view && mark_index(i, items.len(), marks) == mark);
        let distance = active_mark.map(|a| a.abs_diff(mark));
        let scale = match distance {
            Some(0) => 1.,
            Some(1) => 0.667,
            Some(2) => 0.417,
            _ => 0.333,
        };
        let base = if distance == Some(0) {
            muted.opacity(0.6)
        } else {
            muted.opacity(0.25)
        };
        if !visible {
            continue;
        }
        rail_el = rail_el.child(
            div()
                .absolute()
                .left_0()
                .top(rail * top_fraction(mark, marks) - px(1.))
                .h(px(2.))
                .w(px(24. * scale))
                .rounded_full()
                .bg(base)
                .when(in_view, |strip| {
                    strip.child(div().size_full().rounded_full().bg(ink))
                }),
        );
    }
    let preview = active.and_then(|index| items.get(index)).map(|item| {
        let top = rail_top + rail * top_fraction(active.unwrap_or(0), items.len());
        // `-translate-y-1/2` around the strip; the card's height is its lines, estimated.
        let answer_lines = item
            .assistant
            .as_ref()
            .map(|text| (text.chars().count() as f32 / 42.).ceil().clamp(1., 3.))
            .unwrap_or(0.);
        let height = 26. + 20. + if answer_lines > 0. { 4. + answer_lines * 20. } else { 0. };

        div()
            .absolute()
            .left(strip_left + px(32.))
            .top(top)
            .w(px(320.))
            .child(
                div()
                    .relative()
                    .top(px(-height / 2.))
                    .child(
                        v_flex()
                            .rounded(px(12.))
                            .p_3()
                            .border_1()
                            .border_color(theme.foreground.opacity(0.1))
                            .map(|d| super::popup::glass_backdrop(d, cx))
                            .shadow_xl()
                            .text_color(theme.popover_foreground)
                            .child(
                                div()
                                    .tw_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .truncate()
                                    .child(if item.user.is_empty() {
                                        crate::i18n::t_jsx("User message")
                                    } else {
                                        item.user.clone()
                                    }),
                            )
                            .when_some(item.assistant.clone(), |card, text| {
                                card.child(
                                    div()
                                        .mt_1()
                                        .tw_sm()
                                        .line_clamp(3)
                                        .text_ellipsis()
                                        .text_color(theme.muted_foreground)
                                        .child(text),
                                )
                            }),
                    ),
            )
    });
    h_flex()
        .absolute()
        .left_0()
        .top_0()
        .w(px(72.))
        .h(container_height)
        .child(rail_el)
        .children(preview)
}

/// `markdownPlainText` for previews: markup dropped, whitespace folded, bounded to 1,500 chars.
pub fn plain_text(markdown: &str) -> String {
    let mut out = String::new();
    for line in markdown.chars().take(1500).collect::<String>().lines() {
        let line = line
            .trim_start_matches(|c: char| c == '#' || c == '>' || c == '-' || c == '*' || c.is_whitespace())
            .trim_start_matches(|c: char| c.is_ascii_digit() || c == '.');
        if line.trim_start().starts_with("```") || line.trim() == "---" {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(line.trim());
    }
    out.replace(['*', '`', '_'], "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::{hit_strip, index_from_pointer, mark_count, mark_index, plain_text, rail_height};
    use gpui_kit::px;

    #[test]
    fn layout_follows_the_web() {
        assert_eq!(rail_height(2, px(780.)), px(8.));
        assert_eq!(rail_height(200, px(780.)), px(544.));
        assert_eq!(mark_count(10, px(72.)), 10);
        assert_eq!(mark_count(200, px(40.)), 9);
        assert_eq!(mark_index(199, 200, 9), 8);
        assert_eq!(index_from_pointer(3, px(100.), px(16.), px(108.)), Some(1));
        assert_eq!(hit_strip(px(54.)), (px(32.), px(22.)));
        assert_eq!(hit_strip(px(12.)), (px(0.), px(8.)));
    }

    #[test]
    fn previews_drop_markup() {
        assert_eq!(plain_text("# Done\n\nI added `clamp` and **tests**."), "Done I added clamp and tests.");
    }
}
