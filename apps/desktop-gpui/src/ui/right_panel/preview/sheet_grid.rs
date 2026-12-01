//! `SpreadsheetGrid`'s pointer, keyboard and painting rules over a painted sheet frame: a press
//! selects a cell (a header its row or column, the corner every cell), a drag extends it, and a
//! click on a link follows it. The selection, the selected headers and the select-all corner draw
//! as `sheet-paint` draws them on the canvas.

use super::office::Tracks;
use super::sheet::{self, Addr, Range, Selection};
use gpui_kit::*;

/// `paintHeaders`' sizes: the row numbers' width and the column letters' height.
pub const HEADER_WIDTH: f32 = 44.;
pub const HEADER_HEIGHT: f32 = 20.;

/// `sheet-paint`'s colours: Excel's light headers and green selection on the sheet's white paper.
pub struct Colours {
    pub header: Hsla,
    pub label: Hsla,
    pub line: Hsla,
    pub edge: Hsla,
    pub corner: Hsla,
    pub selected_header: Hsla,
    pub selected_label: Hsla,
    pub accent: Hsla,
    pub selection: Hsla,
}

pub fn colours() -> Colours {
    Colours {
        header: rgb(0xf5f5f5).into(),
        label: rgb(0x5c5c5c).into(),
        line: rgb(0xd4d4d4).into(),
        edge: rgb(0xbdbdbd).into(),
        corner: rgb(0xc8c8c8).into(),
        selected_header: rgb(0xd3ecdd).into(),
        selected_label: rgb(0x185c37).into(),
        accent: rgb(0x217346).into(),
        selection: rgba(0x2173461f).into(),
    }
}

/// What a press went down on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Header {
    Cell,
    Row,
    Column,
    All,
}

/// A press that is still down: what it pressed, and the cell when a plain click could follow a
/// link there.
#[derive(Clone, Copy, Debug)]
pub struct Drag {
    pub header: Header,
    pub pressed: Option<Addr>,
}

/// A point over the grid: the cell under it (clamped into the cells) and where it is relative to
/// the cells' corner, negative over the headers.
pub struct Hit {
    pub cell: Addr,
    pub x: f32,
    pub y: f32,
}

/// `hit`: the cell at `(x, y)` from the cells' corner, the frame having moved by `shift` since
/// it was painted.
pub fn hit(tracks: &Tracks, x: f32, y: f32, size: (f32, f32), shift: (f32, f32)) -> Option<Hit> {
    let cx = x.clamp(0., (size.0 - 1.).max(0.)) - shift.0;
    let cy = y.clamp(0., (size.1 - 1.).max(0.)) - shift.1;
    let col = tracks.columns.iter().find(|(_, start, end)| cx >= *start && cx < *end)?.0;
    let row = tracks.rows.iter().find(|(_, start, end)| cy >= *start && cy < *end)?.0;
    Some(Hit { cell: Addr { row, col }, x, y })
}

/// The cell a press selects: the first cell of the merged cell it lands in.
pub fn at(cell: Addr, merges: &[Range]) -> Selection {
    let merge = merges.iter().find(|merge| merge.contains(cell));
    sheet::selection_at(merge.map_or(cell, |merge| Addr { row: merge.top, col: merge.left }))
}

/// What a press at `hit` selects, before any drag.
pub fn press(hit: &Hit, shift: bool, selection: Selection, merges: &[Range]) -> (Selection, Drag) {
    let header = match (hit.x < 0., hit.y < 0.) {
        (true, true) => Header::All,
        (true, false) => Header::Row,
        (false, true) => Header::Column,
        (false, false) => Header::Cell,
    };
    let pressed = (header == Header::Cell && !shift).then_some(hit.cell);
    let cell = hit.cell;
    let next = match header {
        Header::All => Selection { anchor: sheet::LAST, focus: Addr::default() },
        Header::Row => Selection {
            anchor: Addr { row: cell.row, col: sheet::LAST.col },
            focus: Addr { row: cell.row, col: 0 },
        },
        Header::Column => Selection {
            anchor: Addr { row: sheet::LAST.row, col: cell.col },
            focus: Addr { row: 0, col: cell.col },
        },
        Header::Cell if shift => sheet::extend_to(selection, cell),
        Header::Cell => at(cell, merges),
    };
    (next, Drag { header, pressed })
}

/// A drag's move: the selection's focus follows the cell under the pointer.
pub fn drag_to(drag: Drag, hit: &Hit, selection: Selection) -> Option<Selection> {
    if drag.header == Header::All {
        return None;
    }
    Some(sheet::extend_to(
        selection,
        Addr {
            row: if drag.header == Header::Column { 0 } else { hit.cell.row },
            col: if drag.header == Header::Row { 0 } else { hit.cell.col },
        },
    ))
}

/// `rangeRect`: where the visible part of `range` sits in the frame.
pub fn range_rect(tracks: &Tracks, range: Range) -> Option<Bounds<f32>> {
    let span = |list: &[(u32, f32, f32)], low: u32, high: u32| {
        let inside: Vec<&(u32, f32, f32)> =
            list.iter().filter(|(index, ..)| *index >= low && *index <= high).collect();
        Some((inside.first()?.1, inside.last()?.2))
    };
    let (x0, x1) = span(&tracks.columns, range.left, range.right)?;
    let (y0, y1) = span(&tracks.rows, range.top, range.bottom)?;
    Some(Bounds {
        origin: point(x0, y0),
        size: size(x1 - x0, y1 - y0),
    })
}

/// `paintSelection`: the range tinted around its active cell, and its 2px outline, as divs in the
/// cells' coordinates.
pub fn selection_marks(tracks: &Tracks, range: Range, active: Range, shift: (f32, f32)) -> Vec<AnyElement> {
    let colours = colours();
    let Some(outer) = range_rect(tracks, range) else {
        return Vec::new();
    };
    let inner = range_rect(tracks, active);
    let place = |rect: Bounds<f32>| {
        div()
            .absolute()
            .left(px(rect.origin.x + shift.0))
            .top(px(rect.origin.y + shift.1))
            .w(px(rect.size.width.max(0.)))
            .h(px(rect.size.height.max(0.)))
    };
    let mut marks = Vec::new();
    if inner != Some(outer) {
        // Even-odd fill: the range less its active cell.
        let pieces = match inner {
            Some(cell) => {
                let (left, top) = (outer.origin.x, outer.origin.y);
                let (right, bottom) = (left + outer.size.width, top + outer.size.height);
                let (cl, ct) = (cell.origin.x.max(left), cell.origin.y.max(top));
                let (cr, cb) = ((cell.origin.x + cell.size.width).min(right), (cell.origin.y + cell.size.height).min(bottom));
                vec![
                    (left, top, right, ct),
                    (left, cb, right, bottom),
                    (left, ct, cl, cb),
                    (cr, ct, right, cb),
                ]
            }
            None => vec![(outer.origin.x, outer.origin.y, outer.origin.x + outer.size.width, outer.origin.y + outer.size.height)],
        };
        for (l, t, r, b) in pieces {
            if r > l && b > t {
                marks.push(place(Bounds { origin: point(l, t), size: size(r - l, b - t) }).bg(colours.selection).into_any_element());
            }
        }
    }
    let ring = Bounds {
        origin: point(outer.origin.x - 1., outer.origin.y - 1.),
        size: size(outer.size.width + 2., outer.size.height + 2.),
    };
    marks.push(place(ring).border_2().border_color(colours.accent).into_any_element());
    marks
}

/// `reveal`'s `place`: the scroll that brings a cell from `start` to `next` into a view of
/// `visible` at `current`.
pub fn place(start: f32, next: f32, current: f32, visible: f32) -> f32 {
    if start < current {
        start
    } else if next > current + visible {
        next - visible
    } else {
        current
    }
}

/// `frozenSize`: where a frame's frozen panes end, its columns' then its rows', as the offset of
/// the first track past them. Without panes the first track can start before the frame.
pub fn frozen_size(tracks: &Tracks, frozen: Frozen) -> (f32, f32) {
    let pane = |list: &[(u32, f32, f32)], count: u32| {
        if count == 0 {
            return 0.;
        }
        let edge = list.iter().find(|(index, ..)| *index >= count).map(|track| track.1);
        edge.or(list.last().map(|track| track.2)).unwrap_or(0.).max(0.)
    };
    (pane(&tracks.columns, frozen.cols), pane(&tracks.rows, frozen.rows))
}

/// A sheet's frozen rows and columns.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Frozen {
    pub rows: u32,
    pub cols: u32,
}

/// One side of `shiftGrid`: the tracks past the panes move by `by`, never under the panes; without
/// panes every track moves.
fn shift_axis(list: &[(u32, f32, f32)], count: u32, edge: f32, by: f32) -> Vec<(u32, f32, f32)> {
    let fixed = (count > 0).then(|| list.iter().position(|(index, ..)| *index >= count));
    let at = |position: usize, offset: f32| match fixed {
        None => offset + by,
        Some(None) => offset,
        Some(Some(fixed)) if position <= fixed => offset,
        Some(Some(_)) => edge.max(offset + by),
    };
    list.iter().enumerate().map(|(position, (index, start, end))| (*index, at(position, *start), at(position + 1, *end))).collect()
}

/// `shiftGrid`: a frame's tracks at another scroll position, `shift` from where it was painted, as
/// its cells move on screen: the frozen panes stay put and the tracks past them follow the scroll.
pub fn shift_tracks(tracks: &Tracks, frozen: Frozen, panes: (f32, f32), shift: (f32, f32)) -> Tracks {
    if shift == (0., 0.) {
        return tracks.clone();
    }
    Tracks {
        columns: shift_axis(&tracks.columns, frozen.cols, panes.0, shift.0),
        rows: shift_axis(&tracks.rows, frozen.rows, panes.1, shift.1),
        links: tracks.links.clone(),
    }
}

/// `hit` over a shifted frame: nothing in the gap a frame moved back leaves past the panes.
pub fn hit_shifted(shifted: &Tracks, x: f32, y: f32, size: (f32, f32), panes: (f32, f32), shift: (f32, f32)) -> Option<Hit> {
    if (x >= panes.0 && x < panes.0 + shift.0) || (y >= panes.1 && y < panes.1 + shift.1) {
        return None;
    }
    hit(shifted, x, y, size, (0., 0.))
}

/// Which way a header edge resizes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    Row,
    Column,
}

/// `resizeHit`: the track whose far edge is within 4px of a point over the headers, from the
/// cells' corner, and where that edge is.
pub fn resize_hit(tracks: &Tracks, x: f32, y: f32) -> Option<(Axis, u32, f32)> {
    let (axis, list, at) = match (x >= 0., y >= 0.) {
        (true, false) => (Axis::Column, &tracks.columns, x),
        (false, true) => (Axis::Row, &tracks.rows, y),
        _ => return None,
    };
    list.iter()
        .find(|(_, start, end)| *end > 0. && end - start > 0. && (at - end).abs() <= 4.)
        .map(|(index, _, end)| (axis, *index, *end))
}

/// `sheet-sizing`: the narrowest a resized track gets, the widest column in digits, and the
/// tallest row in pixels.
const MINIMUM_TRACK: f64 = 16.;
const MAXIMUM_COLUMN: f64 = 255.;
const MAXIMUM_ROW: f64 = 409.5 * 4. / 3.;

/// `columnDigitWidth`: the default cell font's widest digit, in CSS pixels, as BetterOffice's
/// screen geometry advances digits at 96 DPI.
pub fn column_digit_width(family: Option<&str>, points: Option<f64>) -> f64 {
    let advance = match family.unwrap_or_default().trim().to_lowercase().as_str() {
        "arial" | "helvetica" | "liberation sans" | "arimo" => 0.5562,
        "times new roman" | "liberation serif" | "tinos" => 0.5,
        "courier new" | "liberation mono" | "cousine" => 0.6001,
        "cambria" | "caladea" | "century gothic" => 0.554,
        "aptos" => 0.534,
        "verdana" => 0.6362,
        "tahoma" => 0.5464,
        "trebuchet ms" => 0.524,
        "arial narrow" => 0.456,
        "consolas" => 0.5498,
        _ => 1038. / 2048.,
    };
    let size = points.filter(|points| points.is_finite() && *points > 0.).unwrap_or(11.);
    (advance * size * (4. / 3.)).round().max(1.)
}

/// The worker's `resize`: a track `current` pixels long made `delta` longer, within its limits,
/// as the width in digits or the height in points the workbook stores; `None` for a delta that
/// is not a number.
pub fn resized(axis: Axis, current: f64, delta: f64, digit: f64) -> Option<f64> {
    if !delta.is_finite() {
        return None;
    }
    let target = current + delta;
    Some(match axis {
        Axis::Column => MINIMUM_TRACK.max((MAXIMUM_COLUMN * digit).min(target.round())) / digit,
        Axis::Row => MINIMUM_TRACK.max(MAXIMUM_ROW.min(target)) * 0.75,
    })
}

/// Office Open XML's `_xHHHH_` escapes in a name.
pub fn unescape_name(name: &str) -> String {
    let mut out = String::new();
    let mut rest = name;
    while let Some(at) = rest.find("_x") {
        let code = rest.get(at + 2..at + 6).filter(|hex| hex.chars().all(|c| c.is_ascii_hexdigit()));
        match code.filter(|_| rest.as_bytes().get(at + 6) == Some(&b'_')).and_then(|hex| u32::from_str_radix(hex, 16).ok()).and_then(char::from_u32) {
            Some(c) => {
                out.push_str(&rest[..at]);
                out.push(c);
                rest = &rest[at + 7..];
            }
            None => {
                out.push_str(&rest[..at + 2]);
                rest = &rest[at + 2..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// The link a click on `cell` follows: a web address, or a cell on this or another sheet.
pub enum Follow {
    Web(String),
    Cell(String, Addr),
}

pub fn link_at(tracks: &Tracks, cell: Addr, sheet_name: &str) -> Option<Follow> {
    let (_, target, location) = tracks.links.iter().find(|(range, ..)| range.contains(cell))?;
    if let Some(url) = sheet::external_link(target.as_deref(), location.as_deref()) {
        return Some(Follow::Web(url));
    }
    let (name, at) = sheet::parse_location(location.as_deref()?, sheet_name)?;
    Some(Follow::Cell(name, at))
}

#[cfg(test)]
mod tests {
    use super::{Axis, Follow, Frozen, Header, Tracks, column_digit_width, drag_to, frozen_size, hit, hit_shifted, link_at, place, press, range_rect, resize_hit, resized, shift_tracks, unescape_name};
    use crate::ui::right_panel::preview::sheet::{self, Addr, Range};

    fn tracks() -> Tracks {
        Tracks {
            columns: vec![(0, 0., 64.), (1, 64., 128.), (3, 128., 192.)],
            rows: vec![(4, 0., 20.), (5, 20., 40.)],
            links: vec![(
                Range { top: 5, left: 1, bottom: 5, right: 1 },
                Some("https://example.com".into()),
                None,
            )],
        }
    }

    #[test]
    fn presses_select_cells_headers_and_everything() {
        let tracks = tracks();
        let found = hit(&tracks, 70., 25., (192., 40.), (0., 0.)).unwrap();
        assert_eq!(found.cell, Addr { row: 5, col: 1 });
        let (selection, drag) = press(&found, false, sheet::selection_at(Addr::default()), &[]);
        assert_eq!(selection, sheet::selection_at(Addr { row: 5, col: 1 }));
        assert_eq!(drag.pressed, Some(Addr { row: 5, col: 1 }));
        let header = hit(&tracks, -5., 25., (192., 40.), (0., 0.)).unwrap();
        let (row, drag) = press(&header, false, selection, &[]);
        assert_eq!(drag.header, Header::Row);
        assert_eq!(sheet::normalize(row), Range { top: 5, left: 0, bottom: 5, right: sheet::LAST.col });
        let moved = drag_to(drag, &hit(&tracks, 130., 5., (192., 40.), (0., 0.)).unwrap(), row).unwrap();
        assert_eq!(sheet::normalize(moved), Range { top: 4, left: 0, bottom: 5, right: sheet::LAST.col });
        let corner = hit(&tracks, -5., -5., (192., 40.), (0., 0.)).unwrap();
        assert_eq!(press(&corner, false, selection, &[]).1.header, Header::All);
        // The merged cell's first cell takes the press.
        let merges = [Range { top: 4, left: 0, bottom: 5, right: 1 }];
        assert_eq!(press(&found, false, selection, &merges).0, sheet::selection_at(Addr { row: 4, col: 0 }));
    }

    #[test]
    fn ranges_cover_their_visible_tracks() {
        let tracks = tracks();
        let rect = range_rect(&tracks, Range { top: 4, left: 1, bottom: 9, right: 3 }).unwrap();
        assert_eq!((rect.origin.x, rect.origin.y, rect.size.width, rect.size.height), (64., 0., 128., 40.));
        assert!(range_rect(&tracks, Range { top: 0, left: 5, bottom: 1, right: 9 }).is_none());
        assert_eq!(place(10., 30., 50., 100.), 10.);
        assert_eq!(place(160., 200., 50., 100.), 100.);
        assert_eq!(place(60., 90., 50., 100.), 50.);
        assert!(matches!(link_at(&tracks, Addr { row: 5, col: 1 }, "Sheet1"), Some(Follow::Web(url)) if url == "https://example.com/"));
        assert!(link_at(&tracks, Addr { row: 4, col: 1 }, "Sheet1").is_none());
    }

    #[test]
    fn frozen_panes_stay_while_the_cells_past_them_follow_the_scroll() {
        // Column A and row 1 frozen; the cells past them from C5.
        let tracks = Tracks {
            columns: vec![(0, 0., 64.), (2, 64., 128.), (3, 128., 192.)],
            rows: vec![(0, 0., 20.), (4, 20., 40.), (5, 40., 60.)],
            links: Vec::new(),
        };
        let frozen = Frozen { rows: 1, cols: 1 };
        let panes = frozen_size(&tracks, frozen);
        assert_eq!(panes, (64., 20.));
        assert_eq!(frozen_size(&tracks, Frozen::default()), (0., 0.));
        assert_eq!(frozen_size(&tracks, Frozen { rows: 9, cols: 9 }), (192., 60.));
        // Scrolled 10px further on: the panes stay, the tracks past them move back under them.
        let shifted = shift_tracks(&tracks, frozen, panes, (-10., -30.));
        assert_eq!(shifted.columns, vec![(0, 0., 64.), (2, 64., 118.), (3, 118., 182.)]);
        assert_eq!(shifted.rows, vec![(0, 0., 20.), (4, 20., 20.), (5, 20., 30.)]);
        // Scrolled back: the frame's first scrolling track stretches over the gap, which takes no
        // clicks.
        let back = shift_tracks(&tracks, frozen, panes, (16., 0.));
        assert_eq!(back.columns, vec![(0, 0., 64.), (2, 64., 144.), (3, 144., 208.)]);
        assert!(hit_shifted(&back, 70., 30., (300., 100.), panes, (16., 0.)).is_none());
        assert_eq!(hit_shifted(&back, 90., 30., (300., 100.), panes, (16., 0.)).unwrap().cell.col, 2);
        assert_eq!(hit_shifted(&back, 30., 30., (300., 100.), panes, (16., 0.)).unwrap().cell.col, 0);
        // Without panes every track moves.
        let all = shift_tracks(&tracks, Frozen::default(), (0., 0.), (5., 0.));
        assert_eq!(all.columns[0], (0, 5., 69.));
    }

    #[test]
    fn header_edges_resize_their_track() {
        let tracks = Tracks {
            columns: vec![(0, 0., 64.), (2, 64., 128.)],
            rows: vec![(4, 0., 20.), (5, 20., 40.)],
            links: Vec::new(),
        };
        assert_eq!(resize_hit(&tracks, 61., -5.), Some((Axis::Column, 0, 64.)));
        assert_eq!(resize_hit(&tracks, 131., -5.), Some((Axis::Column, 2, 128.)));
        assert_eq!(resize_hit(&tracks, 90., -5.), None);
        assert_eq!(resize_hit(&tracks, -5., 22.), Some((Axis::Row, 4, 20.)));
        assert_eq!(resize_hit(&tracks, -5., -5.), None);
        assert_eq!(resize_hit(&tracks, 64., 10.), None);
        // `resizes a column in pixels using the workbook's default font`.
        assert_eq!(column_digit_width(Some("Calibri"), Some(22.)), 15.);
        assert_eq!(column_digit_width(Some(&unescape_name("_x0056_erdana")), Some(22.)), 19.);
        assert_eq!(column_digit_width(None, None), 7.);
        let digit = 15.;
        assert_eq!(resized(Axis::Column, 450., 35., digit), Some(485. / 15.));
        assert_eq!(resized(Axis::Column, 485., 10_000., digit), Some(255.));
        assert_eq!(resized(Axis::Column, 485., -10_000., digit), Some(16. / 15.));
        assert_eq!(resized(Axis::Row, 20., 40., digit), Some(45.));
        assert_eq!(resized(Axis::Row, 20., -10_000., digit), Some(12.));
        assert_eq!(resized(Axis::Row, 20., f64::NAN, digit), None);
        assert_eq!(unescape_name("A_x0020_B_x00zz_"), "A B_x00zz_");
    }
}
