//! The Excel preview's selection (`Spreadsheet`'s grid with BetterOffice's headless
//! `selectionAt`, `extendTo` and `selectionKeyReducer`, and `sheet-cells.ts`): ranges grow over
//! merged cells and moves skip hidden rows and columns as Excel's do. Copying writes the cells as
//! they show, as `toTsv` does, and links resolve as `safeExternalHyperlink` and
//! `parseHyperlinkLocation` read them.

/// A zero-based cell.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Addr {
    pub row: u32,
    pub col: u32,
}

/// An inclusive range of cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Range {
    pub top: u32,
    pub left: u32,
    pub bottom: u32,
    pub right: u32,
}

impl Range {
    pub fn contains(&self, cell: Addr) -> bool {
        cell.row >= self.top && cell.row <= self.bottom && cell.col >= self.left && cell.col <= self.right
    }

    fn overlaps(&self, other: &Range) -> bool {
        self.left <= other.right && self.right >= other.left && self.top <= other.bottom && self.bottom >= other.top
    }

    fn union(&self, other: &Range) -> Range {
        Range {
            top: self.top.min(other.top),
            left: self.left.min(other.left),
            bottom: self.bottom.max(other.bottom),
            right: self.right.max(other.right),
        }
    }

    pub fn cells(&self) -> u64 {
        u64::from(self.bottom - self.top + 1) * u64::from(self.right - self.left + 1)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    pub anchor: Addr,
    pub focus: Addr,
}

/// The sheet's last cell: row 1,048,576 in column XFD.
pub const LAST: Addr = Addr { row: 1_048_575, col: 16_383 };

pub fn selection_at(cell: Addr) -> Selection {
    Selection { anchor: cell, focus: cell }
}

pub fn normalize(selection: Selection) -> Range {
    let Selection { anchor, focus } = selection;
    Range {
        top: anchor.row.min(focus.row),
        bottom: anchor.row.max(focus.row),
        left: anchor.col.min(focus.col),
        right: anchor.col.max(focus.col),
    }
}

/// `extendTo`: the anchor stays, the focus moves.
pub fn extend_to(selection: Selection, cell: Addr) -> Selection {
    Selection { anchor: selection.anchor, focus: cell }
}

fn collapsed(selection: Selection) -> bool {
    selection.anchor == selection.focus
}

/// `coverMerges`: grows a range until it covers every merged cell it touches.
pub fn cover_merges(range: Range, merges: &[Range]) -> Range {
    let mut grown = range;
    for _ in 0..2 {
        let next = merges
            .iter()
            .fold(grown, |current, merge| if current.overlaps(merge) { current.union(merge) } else { current });
        if next == grown {
            return next;
        }
        grown = next;
    }
    // Each overlap inequality turns true once as the range grows, so sorted edges are swept once.
    struct Sweep {
        position: usize,
        edges: Vec<(i64, usize)>,
        direction: i64,
        edge: fn(&Range) -> u32,
        range_edge: fn(&Range) -> u32,
    }
    let sweep = |merge_edge: fn(&Range) -> u32, range_edge: fn(&Range) -> u32, direction: i64| {
        let mut edges: Vec<(i64, usize)> = merges
            .iter()
            .enumerate()
            .map(|(index, merge)| (direction * i64::from(merge_edge(merge)), index))
            .collect();
        edges.sort_by_key(|(value, _)| *value);
        Sweep { position: 0, edges, direction, edge: merge_edge, range_edge }
    };
    let mut sweeps = [
        sweep(|r| r.top, |r| r.bottom, 1),
        sweep(|r| r.bottom, |r| r.top, -1),
        sweep(|r| r.left, |r| r.right, 1),
        sweep(|r| r.right, |r| r.left, -1),
    ];
    let mut crossed = vec![0u8; merges.len()];
    loop {
        let mut changed = false;
        for sweep in &mut sweeps {
            let _ = sweep.edge;
            while let Some(&(value, index)) = sweep.edges.get(sweep.position) {
                if value > sweep.direction * i64::from((sweep.range_edge)(&grown)) {
                    break;
                }
                crossed[index] += 1;
                if crossed[index] == 4 {
                    let next = grown.union(&merges[index]);
                    changed |= next != grown;
                    grown = next;
                }
                sweep.position += 1;
            }
        }
        if !changed {
            return grown;
        }
    }
}

/// One step along an axis: past the merge's far edge in the direction of the move.
fn past(from: u32, to: u32, low: u32, high: u32) -> i64 {
    match to.cmp(&from) {
        std::cmp::Ordering::Greater => i64::from(high) + 1,
        std::cmp::Ordering::Less => i64::from(low) - 1,
        std::cmp::Ordering::Equal => i64::from(from),
    }
}

/// `settleMerges`: landing in a merged cell selects its first cell, and a step that stays inside
/// the merged cell it started from steps past it.
pub fn settle_merges(previous: Selection, next: Selection, merges: &[Range]) -> Selection {
    if !collapsed(next) {
        return next;
    }
    let Some(merge) = merges.iter().find(|merge| merge.contains(next.focus)) else {
        return next;
    };
    if !collapsed(previous) || !merge.contains(previous.focus) {
        return selection_at(Addr { row: merge.top, col: merge.left });
    }
    let cell = Addr {
        row: past(previous.focus.row, next.focus.row, merge.top, merge.bottom).clamp(0, i64::from(LAST.row)) as u32,
        col: past(previous.focus.col, next.focus.col, merge.left, merge.right).clamp(0, i64::from(LAST.col)) as u32,
    };
    let landed = merges.iter().find(|merge| merge.contains(cell));
    selection_at(landed.map_or(cell, |merge| Addr { row: merge.top, col: merge.left }))
}

/// A run of hidden rows or columns, inclusive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub start: u32,
    pub end: u32,
}

/// Hidden rows and columns.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Hidden {
    pub rows: Vec<Span>,
    pub columns: Vec<Span>,
}

/// Where a move along one axis lands once past any hidden span it ended in.
fn clear(from: u32, to: u32, spans: &[Span], last: u32) -> u32 {
    let Some(span) = spans.iter().find(|span| to >= span.start && to <= span.end) else {
        return to;
    };
    if to == from {
        return to;
    }
    let next = if to > from { i64::from(span.end) + 1 } else { i64::from(span.start) - 1 };
    if next < 0 || next > i64::from(last) {
        return from;
    }
    clear(from, next as u32, spans, last)
}

/// `skipHidden`: the focus moves off hidden rows and columns, on in the direction it moved.
pub fn skip_hidden(from: Addr, selection: Selection, hidden: &Hidden, merges: &[Range]) -> Selection {
    let focus = Addr {
        row: clear(from.row, selection.focus.row, &hidden.rows, LAST.row),
        col: clear(from.col, selection.focus.col, &hidden.columns, LAST.col),
    };
    if focus == selection.focus {
        return selection;
    }
    if collapsed(selection) {
        let merge = merges.iter().find(|merge| merge.contains(focus));
        let visible = merge.filter(|merge| {
            !hidden.rows.iter().any(|span| merge.top >= span.start && merge.top <= span.end)
                && !hidden.columns.iter().any(|span| merge.left >= span.start && merge.left <= span.end)
        });
        return selection_at(visible.map_or(focus, |merge| Addr { row: merge.top, col: merge.left }));
    }
    Selection { anchor: selection.anchor, focus }
}

/// The reducer's limits: the used rows and columns (or as far as the focus is), and a page.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub rows: u32,
    pub cols: u32,
    pub rows_per_page: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Direction {
    Up,
    Down,
    Left,
    Right,
}

/// `moveFocus` without hidden tracks or merges, as the grid calls the reducer.
fn move_focus(selection: Selection, direction: Direction, extend: bool, step: u32, limits: Limits) -> Selection {
    let vertical = matches!(direction, Direction::Up | Direction::Down);
    let back = matches!(direction, Direction::Up | Direction::Left);
    let from = if vertical { selection.focus.row } else { selection.focus.col };
    let count = if vertical { limits.rows } else { limits.cols };
    let delta = if back { -i64::from(step) } else { i64::from(step) };
    let to = (i64::from(from) + delta).clamp(0, i64::from(count.max(1)) - 1) as u32;
    let moved = if vertical {
        Addr { row: to, col: selection.focus.col }
    } else {
        Addr { row: selection.focus.row, col: to }
    };
    let focus = if to != from { moved } else { selection.focus };
    if extend { extend_to(selection, focus) } else { selection_at(focus) }
}

/// `selectionKeyReducer`'s moves, without a context, hidden tracks or merges: the keys the grid
/// moves its selection with. `None` for keys it leaves alone.
pub fn key_move(selection: Selection, key: &str, shift: bool, command: bool, limits: Limits) -> Option<Selection> {
    let direction = match key {
        "up" => Some(Direction::Up),
        "down" => Some(Direction::Down),
        "left" => Some(Direction::Left),
        "right" => Some(Direction::Right),
        _ => None,
    };
    if let Some(direction) = direction {
        if command {
            let focus = selection.focus;
            let edge = match direction {
                Direction::Up => Addr { row: 0, col: focus.col },
                Direction::Down => Addr { row: limits.rows.max(1) - 1, col: focus.col },
                Direction::Left => Addr { row: focus.row, col: 0 },
                Direction::Right => Addr { row: focus.row, col: limits.cols.max(1) - 1 },
            };
            return Some(if shift { extend_to(selection, edge) } else { selection_at(edge) });
        }
        return Some(move_focus(selection, direction, shift, 1, limits));
    }
    match key {
        "enter" => Some(move_focus(
            selection,
            if shift { Direction::Up } else { Direction::Down },
            false,
            1,
            limits,
        )),
        "home" => Some(selection_at(Addr { row: if command { 0 } else { selection.focus.row }, col: 0 })),
        "pagedown" => Some(move_focus(selection, Direction::Down, shift, limits.rows_per_page, limits)),
        "pageup" => Some(move_focus(selection, Direction::Up, shift, limits.rows_per_page, limits)),
        "a" if command => Some(Selection {
            anchor: Addr::default(),
            focus: Addr { row: limits.rows.max(1) - 1, col: limits.cols.max(1) - 1 },
        }),
        _ => None,
    }
}

/// `isSignedNumberDisplay`: a sign, then digits, spaces, separators, percent or currency.
pub fn is_signed_number_display(text: &str) -> bool {
    use unicode_properties::{GeneralCategory, UnicodeGeneralCategory};
    let mut chars = text.chars();
    if !matches!(chars.next(), Some('-' | '+')) {
        return false;
    }
    let rest: Vec<char> = chars.collect();
    let body_char =
        |c: char| c.is_ascii_digit() || c.is_whitespace() || matches!(c, '.' | ',' | '%') || c.general_category() == GeneralCategory::CurrencySymbol;
    let exponent = rest.iter().rposition(|c| matches!(c, 'e' | 'E')).filter(|at| {
        let tail = &rest[at + 1..];
        tail.len() >= 2 && matches!(tail[0], '-' | '+') && tail[1..].iter().all(char::is_ascii_digit)
    });
    let body = &rest[..exponent.unwrap_or(rest.len())];
    !body.is_empty() && body.iter().all(|c| body_char(*c))
}

/// `toTsv` over each cell's display text and whether it is a formula: a value Excel would read
/// as a formula starts with an apostrophe, and fields with tabs, breaks or quotes are quoted.
pub fn to_tsv(rows: &[Vec<(String, bool)>]) -> String {
    let field = |(input, formula): &(String, bool)| {
        let risky = !formula
            && input
                .chars()
                .next()
                .is_some_and(|c| matches!(c, '=' | '+' | '-' | '@' | '\t' | '\r' | '\n'));
        let value = if risky { format!("'{input}") } else { input.clone() };
        if value.contains(['\t', '\n', '\r', '"']) {
            format!("\"{}\"", value.replace('"', "\"\""))
        } else {
            value
        }
    };
    rows.iter()
        .map(|row| row.iter().map(field).collect::<Vec<_>>().join("\t"))
        .collect::<Vec<_>>()
        .join("\r\n")
}

/// `safeExternalHyperlink` then `externalUrl`: a web or mail address with the link's location as
/// its fragment, when the window may open it.
pub fn external_link(target: Option<&str>, location: Option<&str>) -> Option<String> {
    let raw = target?;
    let cleaned: String = raw.chars().filter(|c| !matches!(c, '\t' | '\n' | '\r')).collect();
    let cleaned = cleaned.trim_start_matches(|c: char| c <= '\u{20}');
    let scheme = cleaned.split_once(':')?.0.to_ascii_lowercase();
    let valid = scheme.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        && scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'));
    if !valid || !matches!(scheme.as_str(), "http" | "https" | "mailto" | "tel") {
        return None;
    }
    url::Url::parse(cleaned).ok()?;
    let mut url = url::Url::parse(raw.trim()).ok()?;
    if let Some(location) = location
        && url.fragment().is_none()
    {
        url.set_fragment(Some(location.trim_start_matches('#')));
    }
    super::external_url(url.as_str())
}

/// `parseHyperlinkLocation`: a link to a cell, on its sheet or the current one.
pub fn parse_location(location: &str, current: &str) -> Option<(String, Addr)> {
    let location = location.strip_prefix('#').unwrap_or(location);
    let (sheet, cell) = match location.rfind('!') {
        Some(at) => (&location[..at], &location[at + 1..]),
        None => (current, location),
    };
    let cell = cell.split(':').next().unwrap_or(cell);
    let cell = cell.strip_prefix('$').unwrap_or(cell);
    let letters: String = cell.chars().take_while(char::is_ascii_alphabetic).collect();
    let digits = cell[letters.len()..].strip_prefix('$').unwrap_or(&cell[letters.len()..]);
    if letters.is_empty() || letters.len() > 3 || digits.is_empty() || digits.starts_with('0') || !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let col = letters.to_ascii_uppercase().bytes().fold(0u64, |total, b| total * 26 + u64::from(b - b'A' + 1));
    let row: u64 = digits.parse().ok()?;
    if !(1..=16_384).contains(&col) || !(1..=1_048_576).contains(&row) {
        return None;
    }
    let sheet = if sheet.len() >= 2 && sheet.starts_with('\'') && sheet.ends_with('\'') {
        sheet[1..sheet.len() - 1].replace("''", "'")
    } else {
        sheet.to_owned()
    };
    (!sheet.is_empty()).then(|| (sheet, Addr { row: row as u32 - 1, col: col as u32 - 1 }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn range(top: u32, bottom: u32, left: u32, right: u32) -> Range {
        Range { top, left, bottom, right }
    }

    #[test]
    fn cover_merges_expands_a_long_merge_chain() {
        for reversed in [false, true] {
            let count = 15_000;
            let mut merges: Vec<Range> = (0..count).map(|i| range(i, i + 1, i % 2, i % 2)).collect();
            if reversed {
                merges.reverse();
            }
            let start = range(count, count, 0, 1);
            assert_eq!(cover_merges(start, &merges), Range { top: 0, ..start });
        }
    }

    #[test]
    fn cover_merges_revisits_merges_reached_through_expansion() {
        let merges = [
            range(1, 1, 0, 2),
            range(1, 2, 3, 3),
            range(3, 3, 3, 5),
            range(2, 5, 2, 2),
            range(6, 7, 6, 7),
        ];
        let start = range(3, 3, 2, 3);
        assert_eq!(cover_merges(start, &merges), range(1, 5, 0, 5));
        assert_eq!(cover_merges(start, &[]), start);
        assert_eq!(cover_merges(range(6, 6, 0, 0), &merges), range(6, 6, 0, 0));
    }

    fn arrow_left_from_d1(columns: Vec<Span>) -> Selection {
        let merges = [range(0, 0, 0, 1)];
        let from = selection_at(Addr { row: 0, col: 3 });
        let next = settle_merges(from, selection_at(Addr { row: 0, col: 2 }), &merges);
        skip_hidden(from.focus, next, &Hidden { rows: Vec::new(), columns }, &merges)
    }

    #[test]
    fn skip_hidden_selects_the_first_cell_of_a_merge_across_a_hidden_column() {
        assert_eq!(arrow_left_from_d1(vec![Span { start: 2, end: 2 }]), selection_at(Addr { row: 0, col: 0 }));
    }

    #[test]
    fn skip_hidden_stays_on_the_visible_cell_when_the_merge_starts_hidden() {
        assert_eq!(
            arrow_left_from_d1(vec![Span { start: 0, end: 0 }, Span { start: 2, end: 2 }]),
            selection_at(Addr { row: 0, col: 1 })
        );
    }

    #[test]
    fn keys_move_within_the_used_cells() {
        let limits = Limits { rows: 3, cols: 2, rows_per_page: 10 };
        let at = selection_at(Addr { row: 1, col: 0 });
        assert_eq!(key_move(at, "down", false, false, limits), Some(selection_at(Addr { row: 2, col: 0 })));
        assert_eq!(
            key_move(selection_at(Addr { row: 2, col: 0 }), "down", false, false, limits),
            Some(selection_at(Addr { row: 2, col: 0 }))
        );
        assert_eq!(
            key_move(at, "right", true, false, limits),
            Some(Selection { anchor: at.anchor, focus: Addr { row: 1, col: 1 } })
        );
        assert_eq!(key_move(at, "up", false, true, limits), Some(selection_at(Addr { row: 0, col: 0 })));
        assert_eq!(key_move(at, "pagedown", false, false, limits), Some(selection_at(Addr { row: 2, col: 0 })));
        assert_eq!(
            key_move(at, "a", false, true, limits),
            Some(Selection { anchor: Addr::default(), focus: Addr { row: 2, col: 1 } })
        );
        assert_eq!(key_move(at, "end", false, false, limits), None);
        assert_eq!(key_move(at, "x", false, false, limits), None);
    }

    #[test]
    fn copies_read_as_tsv() {
        let rows = vec![
            vec![("Region".to_owned(), false), ("=SUM(A1)".to_owned(), false)],
            vec![("-12".to_owned(), true), ("a\tb \"c\"".to_owned(), false)],
        ];
        assert_eq!(to_tsv(&rows), "Region\t'=SUM(A1)\r\n-12\t\"a\tb \"\"c\"\"\"");
        assert!(is_signed_number_display("-1,234.50"));
        assert!(is_signed_number_display("+12%"));
        assert!(is_signed_number_display("-€ 3"));
        assert!(is_signed_number_display("-1.5E+10"));
        assert!(!is_signed_number_display("-abc"));
        assert!(!is_signed_number_display("12"));
    }

    #[test]
    fn links_resolve_like_the_headless_helpers() {
        assert_eq!(external_link(Some("https://example.com/a"), Some("top")).as_deref(), Some("https://example.com/a#top"));
        assert_eq!(external_link(Some("mailto:a@b.c"), None).as_deref(), Some("mailto:a@b.c"));
        assert_eq!(external_link(Some("tel:123"), None), None);
        assert_eq!(external_link(Some("javascript:alert(1)"), None), None);
        assert_eq!(external_link(Some("file:///etc/passwd"), None), None);
        assert_eq!(parse_location("#Sheet2!B3", "Sheet1"), Some(("Sheet2".into(), Addr { row: 2, col: 1 })));
        assert_eq!(parse_location("'It''s'!$A$1:B2", "Sheet1"), Some(("It's".into(), Addr { row: 0, col: 0 })));
        assert_eq!(parse_location("C10", "Data"), Some(("Data".into(), Addr { row: 9, col: 2 })));
        assert_eq!(parse_location("Name", "Data"), None);
        assert_eq!(parse_location("XFE1", "Data"), None);
    }
}
