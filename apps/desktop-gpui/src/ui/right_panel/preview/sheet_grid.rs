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
    use super::{Follow, Header, Tracks, drag_to, hit, link_at, place, press, range_rect};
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
}
