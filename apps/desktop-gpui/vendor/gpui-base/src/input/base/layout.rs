use std::{ops::Range, rc::Rc};

use gpui::{Bounds, Pixels, ShapedLine, TextAlign, px};

use super::{
    WrappingIndent,
    display_map::{DisplayMap, LineLayout},
};

#[derive(Clone, Default)]
pub(crate) struct WhitespaceIndicators {
    pub(crate) space: ShapedLine,
    pub(crate) tab: ShapedLine,
}

/// Room reserved under a buffer line (`EditorState::set_block_gaps`), after its last
/// display row.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct GapRow {
    pub(crate) line: usize,
    /// The display row the gap follows.
    pub(crate) row: usize,
    pub(crate) height: Pixels,
    /// The height of this gap and of every gap above it.
    pub(crate) through: Pixels,
}

/// One layout's gaps, sorted by row. An input without gaps holds none, and its rows map to
/// `y` exactly as they would without them.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct GapRows(Option<Rc<[GapRow]>>);

impl GapRows {
    /// Places `gaps` (sorted by line) after their lines' last display rows. Gaps on lines
    /// folded away are left out. Reuses `previous` when no gap moved.
    pub(crate) fn resolve(
        gaps: &[(usize, Pixels)],
        display_map: &DisplayMap,
        previous: &GapRows,
    ) -> Self {
        if gaps.is_empty() {
            return Self(None);
        }
        let mut through = px(0.);
        let rows = gaps.iter().filter_map(move |&(line, height)| {
            let row = display_map.buffer_line_last_display_row(line)?;
            through += height;
            Some(GapRow {
                line,
                row,
                height,
                through,
            })
        });
        if previous.rows().iter().copied().eq(rows.clone()) {
            return previous.clone();
        }
        let rows: Rc<[GapRow]> = rows.collect();
        Self((!rows.is_empty()).then_some(rows))
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_none()
    }

    pub(crate) fn rows(&self) -> &[GapRow] {
        self.0.as_deref().unwrap_or_default()
    }

    /// The height of every gap.
    pub(crate) fn total(&self) -> Pixels {
        self.rows().last().map_or(px(0.), |gap| gap.through)
    }

    /// The height of the gaps above the top of `row`.
    pub(crate) fn above(&self, row: usize) -> Pixels {
        let rows = self.rows();
        match rows.partition_point(|gap| gap.row < row) {
            0 => px(0.),
            n => rows[n - 1].through,
        }
    }

    /// Where `gap` starts in the content, from the top of the first row.
    fn top_f64(gap: &GapRow, line_height: f64) -> f64 {
        (gap.row as f64 + 1.) * line_height + f64::from(f32::from(gap.through - gap.height))
    }

    /// The gap at `y` in the content, measured from the top of the first row.
    pub(crate) fn at_y_f64(&self, y: f64, line_height: f64) -> Option<&GapRow> {
        let rows = self.rows();
        let n = rows.partition_point(|gap| Self::top_f64(gap, line_height) <= y);
        let gap = rows.get(n.checked_sub(1)?)?;
        (y < Self::top_f64(gap, line_height) + f64::from(f32::from(gap.height))).then_some(gap)
    }

    /// `y` in the content with the gaps taken out, so it measures whole rows. A `y` inside a
    /// gap becomes the top of the row below it.
    pub(crate) fn collapse_y_f64(&self, y: f64, line_height: f64) -> f64 {
        let rows = self.rows();
        let n = rows.partition_point(|gap| Self::top_f64(gap, line_height) <= y);
        let Some(gap) = n.checked_sub(1).and_then(|ix| rows.get(ix)) else {
            return y;
        };
        let through = f64::from(f32::from(gap.through));
        let below = Self::top_f64(gap, line_height) + f64::from(f32::from(gap.height));
        y.max(below) - through
    }
}

#[derive(Clone)]
pub(super) struct LastLayout {
    pub(super) visible_range: Range<usize>,
    pub(super) visible_buffer_lines: Vec<usize>,
    pub(super) visible_line_byte_offsets: Vec<usize>,
    pub(super) visible_top: Pixels,
    pub(super) anchor_display_row: usize,
    pub(super) visible_range_offset: Range<usize>,
    pub(super) lines: Rc<Vec<LineLayout>>,
    pub(super) line_height: Pixels,
    /// The block gaps rows are laid out around.
    pub(super) gaps: GapRows,
    pub(super) wrap_width: Option<Pixels>,
    pub(super) wrapping_indent: WrappingIndent,
    pub(super) line_number_width: Pixels,
    /// Width of one space in the editor font.
    ///
    /// Past the end of a line there are no glyphs to hit-test against, so this is the
    /// step used to measure how far past the end a pointer sits.
    pub(super) space_width: Pixels,
    pub(super) cursor_bounds: Option<Bounds<Pixels>>,
    pub(super) text_align: TextAlign,
    pub(super) content_width: Pixels,
}

impl LastLayout {
    pub(crate) fn line(&self, row: usize) -> Option<&LineLayout> {
        let pos = self.visible_buffer_lines.binary_search(&row).ok()?;
        self.lines.get(pos)
    }

    /// The height of the gaps between the anchor row and `display_row`.
    fn gaps_from_anchor(&self, display_row: usize) -> Pixels {
        if self.gaps.is_empty() {
            return px(0.);
        }
        self.gaps.above(display_row) - self.gaps.above(self.anchor_display_row)
    }

    pub(super) fn local_row_y(&self, row_offset: isize) -> Pixels {
        self.visible_top
            + self.line_height * (row_offset as f32)
            + self.gaps_from_anchor(self.anchor_display_row.saturating_add_signed(row_offset))
    }

    pub(super) fn display_row_y(&self, display_row: usize) -> Pixels {
        let delta = display_row as f64 - self.anchor_display_row as f64;
        self.visible_top
            + px((f64::from(f32::from(self.line_height)) * delta) as f32)
            + self.gaps_from_anchor(display_row)
    }

    /// The gap at `y`, measured like [`Self::local_row_y`].
    pub(super) fn gap_at(&self, y: Pixels) -> Option<&GapRow> {
        if self.gaps.is_empty() {
            return None;
        }
        let line_height = f64::from(f32::from(self.line_height));
        let anchor_top = self.anchor_display_row as f64 * line_height
            + f64::from(f32::from(self.gaps.above(self.anchor_display_row)));
        self.gaps.at_y_f64(
            f64::from(f32::from(y - self.visible_top)) + anchor_top,
            line_height,
        )
    }

    /// The top of `gap`, measured like [`Self::local_row_y`].
    pub(super) fn gap_top(&self, gap: &GapRow) -> Pixels {
        self.display_row_y(gap.row) + self.line_height
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Gaps of `(line, row, height)`, sorted by row.
    fn gap_rows(gaps: &[(usize, usize, f32)]) -> GapRows {
        let mut through = px(0.);
        let rows: Rc<[GapRow]> = gaps
            .iter()
            .map(|&(line, row, height)| {
                through += px(height);
                GapRow {
                    line,
                    row,
                    height: px(height),
                    through,
                }
            })
            .collect();
        GapRows(Some(rows))
    }

    #[test]
    fn rows_map_to_y_and_back_around_gaps() {
        // 20px rows, 30px after row 2 and 10px after row 6.
        let gaps = gap_rows(&[(2, 2, 30.), (5, 6, 10.)]);
        assert_eq!(gaps.total(), px(40.));
        for (row, above) in [(0, 0.), (2, 0.), (3, 30.), (6, 30.), (7, 40.), (99, 40.)] {
            assert_eq!(gaps.above(row), px(above), "above row {row}");
        }
        // Row 2 ends at 60 and row 3 starts at 90.
        assert_eq!(gaps.at_y_f64(59.9, 20.), None);
        assert_eq!(gaps.at_y_f64(60., 20.).map(|gap| gap.line), Some(2));
        assert_eq!(gaps.at_y_f64(89.9, 20.).map(|gap| gap.line), Some(2));
        assert_eq!(gaps.at_y_f64(90., 20.), None);
        // Row 6 ends at 170, row 7 starts at 180.
        assert_eq!(gaps.at_y_f64(175., 20.).map(|gap| gap.line), Some(5));
        for (y, rows_y) in [
            (50., 50.),
            (60., 60.),
            (75., 60.),
            (95., 65.),
            (175., 140.),
            (190., 150.),
        ] {
            assert_eq!(gaps.collapse_y_f64(y, 20.), rows_y, "y {y}");
        }
    }

    #[test]
    fn no_gaps_map_rows_as_before() {
        let gaps = GapRows::default();
        assert!(gaps.is_empty());
        assert_eq!(gaps.total(), px(0.));
        assert_eq!(gaps.above(1_000), px(0.));
        assert_eq!(gaps.at_y_f64(10., 20.), None);
        assert_eq!(gaps.collapse_y_f64(12_345.5, 20.), 12_345.5);
    }
}
