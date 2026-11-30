//! A card's lines from its layout (`SidebarThreadRow`'s card branch): the items each line
//! holds, lines that fold when a thread has nothing for them, and the top line's status slot.
//! The sidebar's cards and Appearance's preview build their item nodes and hand them here.

use crate::model::row_layout::{self, Item, Layout, Line, Token};
use crate::ui::widgets::Typography;
use gpui_kit::component::h_flex;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::collections::HashMap;

/// What the card puts beside the layout's items.
pub struct Parts {
    /// Item nodes by token key; a missing key is an item this thread has nothing for.
    pub nodes: HashMap<String, AnyElement>,
    /// After a leading project icon on the top line: the pin and host-pressure marks.
    pub after_leading: Vec<AnyElement>,
    /// The end of the top line: the time or status with the hover controls over it.
    pub slot: Option<AnyElement>,
    pub secondary_label: Hsla,
}

/// A time that ends the top line sits in the status slot, where hover swaps it for controls.
pub fn time_in_slot(layout: &Layout) -> bool {
    layout.line(Line::Top).last().is_some_and(|t| t.item == Item::Time)
}

/// A hidden time leaves the status in the corner, so a status never goes missing.
pub fn status_in_slot(layout: &Layout) -> bool {
    time_in_slot(layout) || !layout.shows(Item::Time)
}

/// A spacer on the title's line takes the free space, so the title keeps its natural width.
pub fn title_stretches(layout: &Layout) -> bool {
    !layout.lines[..3].iter().any(|line| {
        line.iter().any(|t| t.item == Item::Title) && line.iter().any(|t| t.item == Item::Spacer)
    })
}

pub fn title_wraps(layout: &Layout) -> bool {
    layout.form_of(Item::Title) == Some(row_layout::Form::Wrap)
}

/// `sidebarRowItemFlexClassName` on an item's node.
pub fn flexed(token: &Token, stretches: bool, node: Div) -> Div {
    match token.item {
        Item::Spacer => node.flex_1().min_w_0(),
        Item::Title => node
            .min_w(px(48.))
            .flex_basis(px(0.))
            .flex_grow(100.)
            .when(!stretches, |d| d.flex_shrink(1.)),
        Item::ProjectName => node.min_w_0().flex_basis(px(0.)).flex_grow(100.),
        Item::Branch | Item::Environment if token.form != Some(row_layout::Form::Compact) => {
            node.min_w_0().flex_basis(px(0.)).flex_grow(100.)
        }
        _ => node.flex_none(),
    }
}

/// The card's three lines, each `None` when it folds away.
pub fn lines(layout: &Layout, mut parts: Parts) -> Vec<AnyElement> {
    let title_line = layout.title_line();
    let mut nodes = std::mem::take(&mut parts.nodes);
    let has = |t: &Token| nodes.contains_key(&t.key);
    let resolved = row_layout::resolve_lines(
        [
            layout.line(Line::Top),
            layout.line(Line::Middle),
            layout.line(Line::Bottom),
        ],
        title_line,
        &layout.keep,
        has,
    );
    let wraps = title_wraps(layout);
    let grows = wraps && title_line != Line::Top && layout.keep.is_empty();
    let mut take = |tokens: &[Token]| -> Vec<AnyElement> {
        tokens
            .iter()
            .filter_map(|t| nodes.remove(&t.key))
            .collect()
    };
    let mut out = Vec::new();
    if let Some(top) = &resolved[0] {
        let slot_time = time_in_slot(layout);
        let tokens: Vec<Token> = top
            .iter()
            .filter(|t| !(slot_time && t.item == Item::Time && Some(*t) == layout.line(Line::Top).last()))
            .cloned()
            .collect();
        let leading = usize::from(tokens.first().is_some_and(|t| t.item == Item::ProjectIcon));
        let first = take(&tokens[..leading]);
        let rest = take(&tokens[leading..]);
        out.push(
            h_flex()
                .min_w_0()
                .gap_1p5()
                .map(|d| {
                    if wraps && title_line == Line::Top {
                        d.h(px(40.)).items_start()
                    } else {
                        d.h(px(20.))
                    }
                })
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_1p5()
                        .overflow_hidden()
                        .children(first)
                        .children(std::mem::take(&mut parts.after_leading))
                        .children(rest),
                )
                .children(parts.slot.take())
                .into_any_element(),
        );
    }
    if let Some(middle) = &resolved[1] {
        let nodes = take(middle);
        out.push(
            h_flex()
                .mt_1()
                .min_w_0()
                .gap_1p5()
                .overflow_hidden()
                .map(|d| {
                    if wraps && title_line == Line::Middle {
                        if grows {
                            d.min_h(px(20.)).items_start()
                        } else {
                            d.h(px(40.)).items_start()
                        }
                    } else {
                        d.h(px(20.))
                    }
                })
                .children(nodes)
                .into_any_element(),
        );
    }
    if let Some(bottom) = &resolved[2] {
        let nodes = take(bottom);
        out.push(
            h_flex()
                .mt_0p5()
                .min_h(px(16.))
                .min_w_0()
                .gap_1p5()
                .overflow_hidden()
                .tw_xs()
                .text_color(parts.secondary_label)
                .when(title_line == Line::Bottom, |d| {
                    if wraps {
                        if grows {
                            d.min_h(px(20.)).items_start()
                        } else {
                            d.h(px(40.)).items_start()
                        }
                    } else {
                        d.h(px(20.))
                    }
                })
                .children(nodes)
                .into_any_element(),
        );
    }
    out
}
