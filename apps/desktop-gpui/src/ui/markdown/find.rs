//! Find in thread inside a message (`threadFindHighlights.ts`): every match of the query painted
//! in the search-match colors and the selected one in the active colors, without changing the
//! layout or the copied text. While find is open each painted flow also reports its text and
//! lines, which is how find scrolls to a match and starts from what the viewport shows.

use super::parse::{CHIP_ICON, Inline};
use crate::model::thread_find;
use crate::ui::composer::chip::ChipIcon;
use gpui_kit::{Hsla, Pixels, SharedString};
use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

/// `::highlight(t3-thread-find)` and `::highlight(t3-thread-find-active)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FindColors {
    pub background: Hsla,
    pub foreground: Hsla,
    pub active_background: Hsla,
    pub active_foreground: Hsla,
}

/// What find paints in one message (one timeline entry).
#[derive(Clone)]
pub struct FindMarks {
    /// The trimmed query, folded by [`thread_find::fold`]; empty while nothing is found.
    pub query: SharedString,
    /// The selected match, by its place among this message's matches.
    pub active: Option<usize>,
    pub colors: FindColors,
    pub probe: Rc<FindProbe>,
    /// The entry the server names matches by: a message id, or a plan's item id.
    pub entry: SharedString,
}

/// The matches of `folded_query` in a flow, as the web collects them from the DOM: chip icons
/// split the text, and a thread chip is not searched (the server skips composer context links).
pub fn ranges(inline: &Inline, folded_query: &str) -> Vec<Range<usize>> {
    if folded_query.is_empty() || inline.text.is_empty() {
        return Vec::new();
    }
    let text = inline.text.as_ref();
    if inline.chips.is_empty() {
        return thread_find::occurrences(text, folded_query);
    }
    let icon = CHIP_ICON.len_utf8();
    let mut skipped: Vec<Range<usize>> = Vec::new();
    for chip in inline.chips.iter() {
        let mut end = chip.at + icon;
        if matches!(chip.icon, ChipIcon::Thread(_)) {
            end = inline
                .spans
                .iter()
                .find(|span| span.range.contains(&chip.at))
                .map_or(end, |span| span.range.end.max(end));
        }
        skipped.push(chip.at..end.min(text.len()));
    }
    let mut out = Vec::new();
    let mut start = 0;
    for skip in skipped.iter().chain(std::iter::once(&(text.len()..text.len()))) {
        if skip.start > start {
            out.extend(
                thread_find::occurrences(&text[start..skip.start], folded_query)
                    .into_iter()
                    .map(|range| range.start + start..range.end + start),
            );
        }
        start = start.max(skip.end);
    }
    out
}

/// One painted flow, as find reads it back.
pub struct Probed {
    pub entry: SharedString,
    pub inline: Inline,
    /// Each line's text and the window y its text spans (the font's ascent to descent).
    pub lines: Vec<(Range<usize>, Pixels, Pixels)>,
}

impl Probed {
    fn extent(&self, range: &Range<usize>) -> Option<(Pixels, Pixels)> {
        let first = self.lines.iter().find(|(line, ..)| line.end > range.start)?;
        let last = self
            .lines
            .iter()
            .rev()
            .find(|(line, ..)| line.start < range.end)
            .unwrap_or(first);
        Some((first.1, last.2))
    }
}

/// The last frame's painted flows of the messages find marks.
#[derive(Default)]
pub struct FindProbe {
    flows: RefCell<Vec<Probed>>,
}

impl FindProbe {
    pub fn clear(&self) {
        self.flows.borrow_mut().clear();
    }

    pub(super) fn push(&self, flow: Probed) {
        self.flows.borrow_mut().push(flow);
    }

    /// Whether any of `entry`'s text painted.
    pub fn painted(&self, entry: &str) -> bool {
        self.flows.borrow().iter().any(|flow| flow.entry == entry)
    }

    /// The window y range of `entry`'s `occurrence`th match of `folded_query`, when its text
    /// painted. The frame may have painted another query's marks; the text is the same.
    pub fn bounds(
        &self,
        entry: &str,
        folded_query: &str,
        occurrence: usize,
    ) -> Option<(Pixels, Pixels)> {
        let mut skipped = 0;
        for flow in self.flows.borrow().iter().filter(|flow| flow.entry == entry) {
            let found = ranges(&flow.inline, folded_query);
            if let Some(range) = found.get(occurrence - skipped) {
                return flow.extent(range);
            }
            skipped += found.len();
        }
        None
    }

    /// `readThreadFindPosition` within a painted entry: the first of `query`'s matches whose
    /// text ends below `top`, else how many it has.
    pub fn first_below(&self, entry: &str, folded_query: &str, top: Pixels) -> usize {
        let mut count = 0;
        for flow in self.flows.borrow().iter().filter(|flow| flow.entry == entry) {
            for range in ranges(&flow.inline, folded_query) {
                if flow.extent(&range).is_some_and(|(_, bottom)| bottom > top) {
                    return count;
                }
                count += 1;
            }
        }
        count
    }
}

/// A message's matches for one query, flow by flow in reading order: a frame renders the same
/// flows in the same order, so each is searched once per query and parse.
#[derive(Default)]
pub(super) struct Cache {
    doc: usize,
    query: SharedString,
    flows: Vec<Rc<[Range<usize>]>>,
}

impl Cache {
    pub(super) fn ranges(
        &mut self,
        doc: usize,
        query: &SharedString,
        index: usize,
        inline: &Inline,
    ) -> Rc<[Range<usize>]> {
        if self.doc != doc || self.query != *query {
            self.doc = doc;
            self.query = query.clone();
            self.flows.clear();
        }
        if let Some(found) = self.flows.get(index) {
            return found.clone();
        }
        let found: Rc<[Range<usize>]> = ranges(inline, query).into();
        if index == self.flows.len() {
            self.flows.push(found.clone());
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::super::parse::{self, Block, UserChips};
    use super::*;

    fn first_inline(source: &str, chips: Option<&UserChips>) -> Inline {
        let doc = match chips {
            Some(chips) => parse::parse_user(source, chips),
            None => parse::parse(source),
        };
        match doc.blocks.into_iter().next() {
            Some(Block::Paragraph(inline) | Block::Plain(inline)) => inline,
            _ => panic!("a paragraph"),
        }
    }

    fn found(inline: &Inline, query: &str) -> Vec<String> {
        ranges(inline, &thread_find::fold(query))
            .into_iter()
            .map(|range| inline.text[range].to_owned())
            .collect()
    }

    #[test]
    fn inline_code_and_marks_do_not_split_a_match() {
        let inline = first_inline("I added `clamp` and **cl**amp", None);
        assert_eq!(found(&inline, "clamp"), ["clamp", "clamp"]);
        assert_eq!(found(&inline, "added clamp"), ["added clamp"]);
    }

    #[test]
    fn chips_are_searched_by_label_and_thread_chips_not_at_all() {
        let chips = UserChips {
            skills: vec![("review".into(), "Review".into())],
            threads: vec![("ctx1".into(), "Review notes".into(), None)],
            ..UserChips::default()
        };
        let inline = first_inline("$review then [notes](t3-context://v1/thread/ctx1) review", Some(&chips));
        assert_eq!(found(&inline, "review"), ["Review", "review"]);
    }
}
