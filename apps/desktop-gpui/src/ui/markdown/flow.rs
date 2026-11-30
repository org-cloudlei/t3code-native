//! Inline text laid out the way the browser lays out `.chat-markdown` prose: inline code at
//! `0.85em` in its own pill, lines that wrap at UAX #14 opportunities (and anywhere for a word
//! wider than the line, `overflow-wrap: anywhere`), and line boxes that grow around inline code as
//! CSS line boxes do. GPUI shapes one size per line, so each run of one size is shaped on its own
//! and split into the pieces each line shows.
//!
//! A message is one selection participant ([`Scope`], registered by [`Root`]); each flow paints
//! the part of the window selection that falls on its glyphs and reports the text it covers.

use super::find::{FindColors, FindProbe, Probed};
use crate::ui::composer::chip::ChipIcon;
use super::parse::{Align, Inline, Marks};
use super::syntax::Highlights;
use gpui_kit::base::{TextSelectionHandle, TextSelectionRegistration};
use gpui_kit::component::ActiveTheme;
use gpui_kit::*;
use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use unicode_segmentation::UnicodeSegmentation;

/// Text marked in a message: by flow order and byte range, in a color.
pub type Highlight = (Vec<(u32, Range<usize>)>, Hsla);

/// What a click on a link does, given its URL.
pub type LinkHandler = Rc<dyn Fn(&str, &mut Window, &mut App)>;
/// What a right-click on a link does, given its URL and the pointer.
pub type MenuHandler = Rc<dyn Fn(&str, Point<Pixels>, &mut Window, &mut App)>;

/// One message's text, selectable as a single document.
pub struct Scope {
    handle: TextSelectionHandle,
    _refresh: Subscription,
    frame: RefCell<Frame>,
    /// The last painted frame's text and selection, for citing it.
    pub(super) painted: RefCell<Painted>,
    pub(super) on_link: RefCell<Option<LinkHandler>>,
    pub(super) on_menu: RefCell<Option<MenuHandler>>,
    /// Text marked over the selection's place: a cited passage being revealed or commented on,
    /// by flow order and byte range.
    pub(super) highlight: RefCell<Option<Highlight>>,
    /// A double- or triple-click selection, which the window selection leaves to participants:
    /// the flow's document order and the byte range it selected.
    local: RefCell<Option<(u32, Range<usize>)>>,
    /// The link a press went down on: its flow's document order, URL and the press position.
    press: RefCell<Option<(u32, SharedString, Point<Pixels>)>>,
}

#[derive(Default)]
struct Frame {
    text_bounds: Vec<Bounds<Pixels>>,
    /// `(document order, joins with a tab, text)` of every flow the selection covered.
    selected: Vec<(u32, bool, String)>,
}

/// A message's flows as the last frame painted them.
#[derive(Default, Clone)]
pub struct Painted {
    /// Every selectable flow's document order and text.
    pub flows: Vec<(u32, SharedString)>,
    /// The selected byte range of each flow the selection covers, and the rectangles it fills.
    pub selected: Vec<(u32, Range<usize>, Vec<Bounds<Pixels>>)>,
    /// The top of the first highlighted line, in window coordinates.
    pub highlight_top: Option<Pixels>,
}

impl Scope {
    pub fn new(window: &Window, cx: &mut App) -> Rc<Self> {
        let handle = TextSelectionHandle::new("", cx);
        let refresh = handle.refresh_window_on_change(window, cx);
        let scope = Rc::new(Scope {
            handle,
            _refresh: refresh,
            frame: RefCell::default(),
            painted: RefCell::default(),
            on_link: RefCell::default(),
            on_menu: RefCell::default(),
            highlight: RefCell::default(),
            local: RefCell::default(),
            press: RefCell::default(),
        });
        let weak = Rc::downgrade(&scope);
        scope.handle.copy_with(
            move |_| weak.upgrade().map(|s| s.copied_text()).unwrap_or_default(),
            cx,
        );
        let weak = Rc::downgrade(&scope);
        scope.handle.clear_with(
            move |_| {
                if let Some(scope) = weak.upgrade() {
                    scope.local.borrow_mut().take();
                }
            },
            cx,
        );
        scope
    }

    fn copied_text(&self) -> String {
        let mut items = self.frame.borrow().selected.clone();
        items.sort_by_key(|(order, ..)| *order);
        let mut out = String::new();
        for (index, (_, tab, text)) in items.iter().enumerate() {
            if index > 0 {
                out.push(if *tab { '\t' } else { '\n' });
            }
            out.push_str(text);
        }
        out
    }
}

/// Registers a message's [`Scope`] over everything its child draws.
pub struct Root {
    pub id: ElementId,
    pub scope: Rc<Scope>,
    pub child: AnyElement,
}

impl Element for Root {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        // Inserted first, so the controls and links drawn inside stay on top of it.
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        self.scope.frame.borrow_mut().text_bounds.clear();
        self.child.prepaint(window, cx);
        let text_bounds = std::mem::take(&mut self.scope.frame.borrow_mut().text_bounds);
        // Messages stack in one column, so their position is their reading order.
        let order = ((f32::from(bounds.origin.y) as f64 + 1.0e7) * 16.0) as u64;
        let registration = TextSelectionRegistration::new(hitbox, bounds)
            .with_document_order(order)
            .with_text_bounds(text_bounds)
            .with_rendered_element(&self.scope.handle, window, cx);
        self.scope.handle.register(registration, window, cx);
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.scope.frame.borrow_mut().selected.clear();
        *self.scope.painted.borrow_mut() = Painted::default();
        self.child.paint(window, cx);
    }
}

/// How a flow differs from the text style it inherits.
#[derive(Clone)]
pub struct FlowStyle {
    pub size: Option<Pixels>,
    /// A unitless `line-height`, which inline code inherits as a factor of its own size.
    pub leading: Option<f32>,
    pub weight: Option<FontWeight>,
    pub color: Option<Hsla>,
    pub family: Option<SharedString>,
    /// Off for `white-space: pre`, which only breaks at newlines.
    pub wrap: bool,
    pub align: Align,
    /// Moves the first line, as an inline box before the text would (a task list's checkbox).
    pub indent: Pixels,
    pub mono: SharedString,
    pub code_fg: Hsla,
    pub code_bg: Hsla,
    pub link: Hsla,
    pub highlights: Option<Highlights>,
    /// Each chip's label ink, by its index in `Inline::chips`.
    pub chip_ink: Rc<[Hsla]>,
    pub find: Option<FlowFind>,
}

/// Find's matches in a flow, which paint over its text without moving it.
#[derive(Clone)]
pub struct FlowFind {
    pub ranges: Rc<[Range<usize>]>,
    /// The selected match, by its index in `ranges`.
    pub active: Option<usize>,
    pub colors: FindColors,
    /// Where prepaint reports the flow's text and lines, for the entry it is part of.
    pub probe: Rc<FindProbe>,
    pub entry: SharedString,
}

/// A link favicon's side.
const FAVICON: f32 = 14.;

/// The favicon's box: `0.25em`, the icon and `0.2em`.
fn favicon_width(size: Pixels) -> Pixels {
    size * 0.45 + px(FAVICON)
}

/// `.chat-markdown :not(pre) > code`.
const CODE_SCALE: f32 = 0.85;
const CODE_PAD_X: f32 = 0.35;
const CODE_PAD_Y: f32 = 0.1;
const CODE_BORDER: f32 = 1.;
const CODE_RADIUS: f32 = 4.;

pub struct Flow {
    inline: Inline,
    style: FlowStyle,
    /// `(scope, document order, joins the previous flow with a tab)`.
    select: Option<(Rc<Scope>, u32, bool)>,
    state: Rc<RefCell<Option<Layout>>>,
    /// Each chip's icon, drawn over its `CHIP_ICON`.
    icons: Vec<AnyElement>,
    /// Each inline formula's raster and where it draws, clipped to its box.
    formulas: Vec<(Bounds<Pixels>, Bounds<Pixels>, std::sync::Arc<RenderImage>)>,
}

impl Flow {
    pub fn new(inline: Inline, style: FlowStyle) -> Self {
        Self {
            inline,
            style,
            select: None,
            state: Rc::default(),
            icons: Vec::new(),
            formulas: Vec::new(),
        }
    }

    pub fn selectable(mut self, scope: Rc<Scope>, order: u32, tab: bool) -> Self {
        self.select = Some((scope, order, tab));
        self
    }
}

struct Segment {
    range: Range<usize>,
    code: bool,
    /// A chip's icon, by its index in `Inline::chips`: a box with no glyphs.
    atom: Option<u16>,
    /// An inline formula, by its index in `Inline::math`, with its box and ink.
    math: Option<(u16, super::math::Inline, Hsla)>,
    line: ShapedLine,
    /// Glyph start offsets (relative to `range.start`) and their x, ending at the line width.
    xs: Vec<(usize, Pixels)>,
}

impl Segment {
    fn x(&self, offset: usize) -> Pixels {
        let local = offset.saturating_sub(self.range.start);
        let at = self.xs.partition_point(|(index, _)| *index < local);
        self.xs.get(at).map_or(self.line.width, |(_, x)| *x)
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Piece {
    seg: usize,
    range: Range<usize>,
    /// From the line's start to the piece's border edge.
    x: Pixels,
    /// The pill's padding and border before the text, for inline code.
    pad: Pixels,
    width: Pixels,
}

#[derive(Clone, Debug)]
struct Line {
    range: Range<usize>,
    top: Pixels,
    height: Pixels,
    /// From the line's top.
    baseline: Pixels,
    width: Pixels,
    indent: Pixels,
    pieces: Vec<Piece>,
}

/// Vertical metrics of a line box, as `(above baseline, below baseline)`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Extent {
    above: Pixels,
    below: Pixels,
}

/// What is laid out once per frame, before the width is known.
struct Shaped {
    segments: Vec<Segment>,
    strut: Extent,
    code_box: Extent,
    /// The pill's extent around the baseline, and its horizontal padding plus border.
    pill: Extent,
    pad_x: Pixels,
    /// The rounded descent of the text's font: where an inline box's background ends.
    descent: Pixels,
    /// The rounded ascent of the text's font, which centers a chip's icon on its label.
    ascent: Pixels,
    /// Inline code's rounded ascent and descent: the box a find highlight fills.
    code_ascent: Pixels,
    code_descent: Pixels,
    /// A chip icon's size: the font size.
    icon: Pixels,
}

struct Layout {
    shaped: Shaped,
    lines: Vec<Line>,
    wrap_width: Option<Option<Pixels>>,
    size: Size<Pixels>,
    bounds: Option<Bounds<Pixels>>,
    hitbox: Option<Hitbox>,
    /// `(link, line, bounds, hitbox)` of each piece of link text.
    links: Vec<(u16, usize, Bounds<Pixels>, Hitbox)>,
}

/// CSS's line box for a font: Chrome rounds ascent and descent to whole pixels, then centers them
/// in the line height.
fn extent(ascent: Pixels, descent: Pixels, line_height: Pixels) -> Extent {
    let ascent = ascent.round();
    let descent = descent.abs().round();
    let half_leading = (line_height - ascent - descent) / 2.;
    Extent {
        above: half_leading + ascent,
        below: half_leading + descent,
    }
}

fn shape(inline: &Inline, style: &FlowStyle, window: &mut Window) -> Shaped {
    let text_style = window.text_style();
    let rem = window.rem_size();
    let size = style
        .size
        .unwrap_or_else(|| text_style.font_size.to_pixels(rem));
    let leading = style.leading.unwrap_or(match text_style.line_height {
        DefiniteLength::Fraction(f) => f,
        DefiniteLength::Absolute(length) => length.to_pixels(rem) / size,
    });
    let line_height = size * leading;
    let mut base = text_style.font();
    if let Some(family) = &style.family {
        base.family = family.clone();
    }
    if let Some(weight) = style.weight {
        base.weight = weight;
    }
    let color = style.color.unwrap_or(text_style.color);
    let code_size = size * CODE_SCALE;
    let mut mono = base.clone();
    mono.family = style.mono.clone();

    let text_system = window.text_system().clone();
    let base_id = text_system.resolve_font(&base);
    let mono_id = text_system.resolve_font(&mono);
    let descent = text_system.descent(base_id, size).abs().round();
    let strut = extent(text_system.ascent(base_id, size), descent, line_height);
    let (raw_ascent, raw_descent) = (
        text_system.ascent(mono_id, code_size),
        text_system.descent(mono_id, code_size).abs(),
    );
    let (code_ascent, code_descent) = (raw_ascent.round(), raw_descent.round());
    // Fitted to the reference: the pill takes Chrome's rounded metrics, while the line box it
    // grows takes the code font's own, as the web's table rows measure.
    let half_leading = (code_size * leading - raw_ascent - raw_descent) / 2.;
    let code_box = Extent {
        above: half_leading + raw_ascent,
        below: half_leading + raw_descent,
    };
    let pad_y = code_size * CODE_PAD_Y + px(CODE_BORDER);
    let pill = Extent {
        above: code_ascent + pad_y,
        below: code_descent + pad_y,
    };
    let pad_x = code_size * CODE_PAD_X + px(CODE_BORDER);

    let text = &inline.text;
    let mut ranges: Vec<(Range<usize>, bool)> = Vec::new();
    for span in inline.spans.iter() {
        let mut start = span.range.start;
        for (offset, _) in text[span.range.clone()].match_indices('\n') {
            let end = span.range.start + offset;
            push_range(&mut ranges, start..end, span.marks.code);
            start = end + 1;
        }
        push_range(&mut ranges, start..span.range.end, span.marks.code);
    }
    // A chip's icon and the `gap-[0.2em]` after it: one box, `1.2em` wide.
    let icon = size;
    let atom_width = size * 1.2;

    let highlights = style.highlights.as_deref().map_or(&[][..], Vec::as_slice);
    let x_height = text_system.x_height(base_id, size);
    let segments = split_atoms(ranges, inline)
        .into_iter()
        .map(|(range, code, atom, math)| {
            if let Some(index) = math
                && let Some(found) = inline.math.get(index as usize)
            {
                let placed = super::math::inline_box(
                    &found.formula,
                    super::math::Text {
                        size,
                        ascent: text_system.ascent(base_id, size).round(),
                        descent,
                        line_height,
                        x_height,
                    },
                );
                // `currentColor`: the link's or the text's.
                let linked = inline
                    .spans
                    .iter()
                    .find(|span| span.range.start <= range.start && range.start < span.range.end)
                    .is_some_and(|span| span.marks.link.is_some());
                return Segment {
                    xs: vec![(0, px(0.)), (range.len(), placed.width)],
                    range,
                    code: false,
                    atom: None,
                    math: Some((index, placed, if linked { style.link } else { color })),
                    line: ShapedLine::default(),
                };
            }
            if atom.is_some() {
                return Segment {
                    xs: vec![
                        (0, px(0.)),
                        (
                            range.len(),
                            match atom.and_then(|a| inline.chips.get(a as usize)).map(|c| &c.icon) {
                                Some(ChipIcon::Favicon(_)) => favicon_width(size),
                                _ => atom_width,
                            },
                        ),
                    ],
                    range,
                    code: false,
                    atom,
                    math: None,
                    line: ShapedLine::default(),
                };
            }
            let runs = runs(
                inline,
                range.clone(),
                code,
                highlights,
                &base,
                &mono,
                color,
                style,
            );
            let slice: SharedString = if range == (0..text.len()) {
                text.clone()
            } else {
                text[range.clone()].to_owned().into()
            };
            let line =
                text_system.shape_line(slice, if code { code_size } else { size }, &runs, None);
            let mut xs: Vec<(usize, Pixels)> = line
                .runs
                .iter()
                .flat_map(|run| run.glyphs.iter().map(|g| (g.index, g.position.x)))
                .collect();
            xs.sort_by_key(|(index, _)| *index);
            xs.push((range.len(), line.width));
            Segment {
                range,
                code,
                atom: None,
                math: None,
                line,
                xs,
            }
        })
        .collect();
    Shaped {
        segments,
        strut,
        code_box,
        pill,
        pad_x,
        descent,
        ascent: text_system.ascent(base_id, size).round(),
        code_ascent,
        code_descent,
        icon,
    }
}

/// A text range, whether it is inline code, and the chip or formula it holds.
type Cut = (Range<usize>, bool, Option<u16>, Option<u16>);

/// Cuts each chip's `CHIP_ICON` and each inline formula out of the text ranges into a range of
/// its own.
fn split_atoms(ranges: Vec<(Range<usize>, bool)>, inline: &Inline) -> Vec<Cut> {
    if inline.chips.is_empty() && inline.math.is_empty() {
        return ranges
            .into_iter()
            .map(|(r, code)| (r, code, None, None))
            .collect();
    }
    let width = super::parse::CHIP_ICON.len_utf8();
    let mut atoms: Vec<(Range<usize>, Option<u16>, Option<u16>)> = inline
        .chips
        .iter()
        .enumerate()
        .map(|(index, chip)| (chip.at..chip.at + width, Some(index as u16), None))
        .chain(
            inline
                .math
                .iter()
                .enumerate()
                .map(|(index, atom)| (atom.at.clone(), None, Some(index as u16))),
        )
        .collect();
    atoms.sort_by_key(|(range, ..)| range.start);
    let mut out = Vec::new();
    for (range, code) in ranges {
        let mut start = range.start;
        for (atom, chip, math) in &atoms {
            if atom.start < start || atom.end > range.end {
                continue;
            }
            if start < atom.start {
                out.push((start..atom.start, code, None, None));
            }
            out.push((atom.clone(), false, *chip, *math));
            start = atom.end;
        }
        if start < range.end {
            out.push((start..range.end, code, None, None));
        }
    }
    out
}

fn push_range(ranges: &mut Vec<(Range<usize>, bool)>, range: Range<usize>, code: bool) {
    if range.is_empty() {
        return;
    }
    match ranges.last_mut() {
        Some((last, last_code)) if *last_code == code && last.end == range.start => {
            last.end = range.end
        }
        _ => ranges.push((range, code)),
    }
}

/// The text runs of the segment `range`: spans and highlights are sorted and disjoint, so both are
/// walked once from the segment's start.
#[allow(clippy::too_many_arguments)]
fn runs(
    inline: &Inline,
    range: Range<usize>,
    code: bool,
    highlights: &[(Range<usize>, HighlightStyle)],
    base: &Font,
    mono: &Font,
    color: Hsla,
    style: &FlowStyle,
) -> Vec<TextRun> {
    let spans = &inline.spans[inline.spans.partition_point(|s| s.range.end <= range.start)..];
    let highlights = &highlights[highlights.partition_point(|(r, _)| r.end <= range.start)..];
    let found: &[Range<usize>] = style.find.as_ref().map_or(&[], |find| &find.ranges);
    let found_from = found.partition_point(|r| r.end <= range.start);
    let found = &found[found_from..];
    let mut cuts = vec![range.start, range.end];
    for span in spans.iter().take_while(|s| s.range.start < range.end) {
        cuts.extend([span.range.start, span.range.end]);
    }
    for (r, _) in highlights.iter().take_while(|(r, _)| r.start < range.end) {
        cuts.extend([r.start, r.end]);
    }
    for r in found.iter().take_while(|r| r.start < range.end) {
        cuts.extend([r.start, r.end]);
    }
    cuts.retain(|cut| range.contains(cut) || *cut == range.end);
    cuts.sort_unstable();
    cuts.dedup();
    let (mut span_at, mut highlight_at, mut found_at) = (0, 0, 0);
    let mut runs: Vec<TextRun> = Vec::new();
    for pair in cuts.windows(2) {
        let (start, end) = (pair[0], pair[1]);
        while spans.get(span_at).is_some_and(|s| s.range.end <= start) {
            span_at += 1;
        }
        while highlights
            .get(highlight_at)
            .is_some_and(|(r, _)| r.end <= start)
        {
            highlight_at += 1;
        }
        while found.get(found_at).is_some_and(|r| r.end <= start) {
            found_at += 1;
        }
        // `::highlight()` sets the text color over everything else.
        let found_color = found
            .get(found_at)
            .filter(|r| r.start <= start)
            .zip(style.find.as_ref())
            .map(|(_, find)| {
                if find.active == Some(found_from + found_at) {
                    find.colors.active_foreground
                } else {
                    find.colors.foreground
                }
            });
        let marks = spans
            .get(span_at)
            .filter(|s| s.range.start <= start)
            .map_or(Marks::default(), |s| s.marks);
        let highlight = highlights
            .get(highlight_at)
            .filter(|(r, _)| r.start <= start)
            .map(|(_, h)| *h)
            .unwrap_or_default();
        let mut font = if code { mono.clone() } else { base.clone() };
        if marks.strong {
            font.weight = FontWeight::BOLD;
        }
        // `ContextChip`: `font-medium` in the chip's ink.
        let chip_ink = marks
            .chip
            .and_then(|chip| style.chip_ink.get(chip as usize).copied());
        if chip_ink.is_some() {
            font.weight = FontWeight::MEDIUM;
        }
        if marks.emphasis {
            font.style = FontStyle::Italic;
        }
        if let Some(weight) = highlight.font_weight {
            font.weight = weight;
        }
        if let Some(font_style) = highlight.font_style {
            font.style = font_style;
        }
        let color = if let Some(found) = found_color {
            found
        } else if let Some(ink) = chip_ink {
            ink
        } else if code {
            style.code_fg
        } else if marks.link.is_some() {
            style.link
        } else {
            highlight.color.unwrap_or(color)
        };
        let run = TextRun {
            len: end - start,
            font,
            color,
            background_color: None,
            underline: None,
            strikethrough: marks.strike.then_some(StrikethroughStyle {
                thickness: px(1.),
                color: Some(color),
            }),
        };
        match runs.last_mut() {
            Some(last)
                if last.font == run.font
                    && last.color == run.color
                    && last.strikethrough == run.strikethrough =>
            {
                last.len += run.len
            }
            _ => runs.push(run),
        }
    }
    runs
}

impl Shaped {
    fn first_segment(&self, offset: usize) -> usize {
        self.segments
            .partition_point(|segment| segment.range.end <= offset)
    }

    fn text_width(&self, range: Range<usize>) -> Pixels {
        let mut width = px(0.);
        for segment in &self.segments[self.first_segment(range.start)..] {
            if segment.range.start >= range.end {
                break;
            }
            let start = range.start.max(segment.range.start);
            let end = range.end.min(segment.range.end);
            if start < end {
                width += segment.x(end) - segment.x(start);
            }
        }
        width
    }
}

struct LineBuilder<'a> {
    shaped: &'a Shaped,
    text: &'a str,
    lines: Vec<Line>,
    pieces: Vec<Piece>,
    width: Pixels,
    start: usize,
    indent: Pixels,
}

impl LineBuilder<'_> {
    fn is_empty(&self) -> bool {
        self.pieces.is_empty()
    }

    /// The width `range` adds to the current line: its text, and a pill's padding for each code
    /// piece it starts.
    fn added(&self, range: Range<usize>) -> Pixels {
        let mut width = px(0.);
        let mut last = self.pieces.last().map(|p| (p.seg, p.range.end));
        let first = self.shaped.first_segment(range.start);
        for (index, segment) in self.shaped.segments[first..].iter().enumerate() {
            if segment.range.start >= range.end {
                break;
            }
            let seg = first + index;
            let start = range.start.max(segment.range.start);
            let end = range.end.min(segment.range.end);
            if start >= end {
                continue;
            }
            width += segment.x(end) - segment.x(start);
            if segment.code && last != Some((seg, start)) {
                width += self.shaped.pad_x * 2.;
            }
            last = Some((seg, end));
        }
        width
    }

    fn push(&mut self, range: Range<usize>) {
        let first = self.shaped.first_segment(range.start);
        for (index, segment) in self.shaped.segments[first..].iter().enumerate() {
            if segment.range.start >= range.end {
                break;
            }
            let start = range.start.max(segment.range.start);
            let end = range.end.min(segment.range.end);
            if start >= end {
                continue;
            }
            let seg = first + index;
            let text_width = segment.x(end) - segment.x(start);
            self.width += text_width;
            match self.pieces.last_mut() {
                Some(last) if last.seg == seg && last.range.end == start => {
                    last.range.end = end;
                    last.width += text_width;
                }
                _ => {
                    let pad = if segment.code {
                        self.shaped.pad_x
                    } else {
                        px(0.)
                    };
                    self.width += pad * 2.;
                    self.pieces.push(Piece {
                        seg,
                        range: start..end,
                        x: px(0.),
                        pad,
                        width: text_width + pad * 2.,
                    });
                }
            }
        }
    }

    /// Spaces at a line's end hang past it.
    fn trailing_space(&self, range: Range<usize>) -> Pixels {
        let trimmed = self.text[range.clone()].trim_end_matches([' ', '\t', '\n']);
        let start = range.start + trimmed.len();
        if start >= range.end {
            return px(0.);
        }
        self.shaped.text_width(start..range.end)
    }

    fn finish(&mut self, end: usize) {
        let pieces = std::mem::take(&mut self.pieces);
        let hang = pieces.last().map_or(px(0.), |last| {
            if self.shaped.segments[last.seg].code {
                px(0.)
            } else {
                self.trailing_space(last.range.clone())
            }
        });
        let has_code = pieces.iter().any(|p| self.shaped.segments[p.seg].code);
        let strut = self.shaped.strut;
        let (mut above, mut below) = if has_code {
            (
                strut.above.max(self.shaped.code_box.above),
                strut.below.max(self.shaped.code_box.below),
            )
        } else {
            (strut.above, strut.below)
        };
        // An inline formula's box grows the line around it.
        for piece in &pieces {
            if let Some((_, placed, _)) = self.shaped.segments[piece.seg].math {
                above = above.max(placed.above);
                below = below.max(placed.below);
            }
        }
        let mut x = px(0.);
        let pieces = pieces
            .into_iter()
            .map(|mut piece| {
                piece.x = x;
                x += piece.width;
                piece
            })
            .collect();
        self.lines.push(Line {
            range: self.start..end,
            top: px(0.),
            height: above + below,
            baseline: above,
            width: self.width - hang + self.indent,
            indent: self.indent,
            pieces,
        });
        self.width = px(0.);
        self.start = end;
        self.indent = px(0.);
    }

    /// A word wider than the line breaks between characters.
    fn push_split(&mut self, range: Range<usize>, max: Pixels) {
        for (offset, c) in self.text[range.clone()].char_indices() {
            let start = range.start + offset;
            let end = start + c.len_utf8();
            if !self.is_empty() && self.width + self.added(start..end) > max {
                self.finish(start);
            }
            self.push(start..end);
        }
    }
}

/// Breaks `inline` into lines no wider than `max`, greedily, like a browser.
fn break_lines(
    shaped: &Shaped,
    inline: &Inline,
    max: Option<Pixels>,
    split_long: bool,
    indent: Pixels,
) -> Vec<Line> {
    let text = inline.text.as_ref();
    let mut builder = LineBuilder {
        shaped,
        text,
        lines: Vec::new(),
        pieces: Vec::new(),
        width: px(0.),
        start: 0,
        indent,
    };
    if text.is_empty() {
        return Vec::new();
    }
    let max = max.map(|max| max + px(0.01));
    let mut previous = 0;
    for &(offset, mandatory) in inline.breaks.iter() {
        let range = previous..offset;
        previous = offset;
        if !range.is_empty() {
            match max {
                Some(max) => {
                    let room = max - builder.indent;
                    let hang = builder.trailing_space(range.clone());
                    if !builder.is_empty()
                        && builder.width + builder.added(range.clone()) - hang > room
                    {
                        builder.finish(range.start);
                    }
                    let room = max - builder.indent;
                    if builder.is_empty()
                        && split_long
                        && builder.added(range.clone()) - hang > room
                    {
                        builder.push_split(range, room);
                    } else {
                        builder.push(range);
                    }
                }
                None => builder.push(range),
            }
        }
        if mandatory && offset < text.len() {
            builder.finish(offset);
        }
    }
    builder.finish(text.len());
    if text.ends_with('\n') {
        builder.finish(text.len());
    }
    let mut top = px(0.);
    for line in &mut builder.lines {
        line.top = top;
        top += line.height;
    }
    builder.lines
}

impl Layout {
    fn relayout(
        &mut self,
        inline: &Inline,
        width: Option<Pixels>,
        split_long: bool,
        indent: Pixels,
    ) {
        if self.wrap_width == Some(width) {
            return;
        }
        self.lines = break_lines(&self.shaped, inline, width, split_long, indent);
        self.wrap_width = Some(width);
        let width = self
            .lines
            .iter()
            .map(|line| line.width)
            .fold(px(0.), Pixels::max);
        let height = self.lines.last().map_or(px(0.), |l| l.top + l.height);
        self.size = size(width.ceil(), height);
    }

    fn line_x(&self, line: &Line, align: Align) -> Pixels {
        let Some(bounds) = self.bounds else {
            return px(0.);
        };
        let free = (bounds.size.width - line.width).max(px(0.));
        bounds.origin.x
            + line.indent
            + match align {
                Align::Start => px(0.),
                Align::Center => free / 2.,
                Align::End => free,
            }
    }

    /// The text offset nearest `position`.
    fn index_at(&self, position: Point<Pixels>, align: Align) -> Option<usize> {
        let bounds = self.bounds?;
        let y = position.y - bounds.origin.y;
        let line = self
            .lines
            .iter()
            .find(|line| y < line.top + line.height)
            .or(self.lines.last())?;
        let x0 = self.line_x(line, align);
        for piece in &line.pieces {
            let left = x0 + piece.x;
            if position.x < left + piece.width {
                let segment = &self.shaped.segments[piece.seg];
                let local =
                    (position.x - left - piece.pad).max(px(0.)) + segment.x(piece.range.start);
                let index = segment.line.closest_index_for_x(local) + segment.range.start;
                return Some(index.clamp(piece.range.start, piece.range.end));
            }
        }
        Some(line.pieces.last().map_or(line.range.start, |p| p.range.end))
    }

    /// Calls `each` with every character's byte range and its left and right x, line by line.
    fn for_each_char(
        &self,
        text: &str,
        align: Align,
        mut each: impl FnMut(&Line, Range<usize>, Pixels, Pixels),
    ) {
        for line in &self.lines {
            let x0 = self.line_x(line, align);
            for piece in &line.pieces {
                let segment = &self.shaped.segments[piece.seg];
                let origin = x0 + piece.x + piece.pad - segment.x(piece.range.start);
                for (offset, c) in text[piece.range.clone()].char_indices() {
                    let start = piece.range.start + offset;
                    let end = start + c.len_utf8();
                    each(
                        line,
                        start..end,
                        origin + segment.x(start),
                        origin + segment.x(end),
                    );
                }
            }
        }
    }
}

/// Whether a character whose left edge is `left` on the row spanning `top..bottom` falls in the
/// selection from `start` to `end` (gpui-base's `point_in_selection_band`).
fn in_band(
    left: Pixels,
    right: Pixels,
    top: Pixels,
    bottom: Pixels,
    start: Point<Pixels>,
    end: Point<Pixels>,
) -> bool {
    let in_row = |point: Point<Pixels>| point.y >= top && point.y < bottom;
    let band_top = start.y.min(end.y);
    let band_bottom = start.y.max(end.y);
    if bottom <= band_top || top > band_bottom {
        return false;
    }
    let x = (left + right) / 2.;
    if in_row(start) && in_row(end) {
        return x >= start.x.min(end.x) && x <= start.x.max(end.x);
    }
    let (first, last) = if start.y < end.y {
        (start, end)
    } else {
        (end, start)
    };
    if in_row(first) {
        x >= first.x
    } else if in_row(last) {
        x <= last.x
    } else {
        true
    }
}

/// Find's highlights: each match's text box (its font's ascent to descent, as a CSS highlight
/// fills an inline box), over inline code's pill and under the selection and the glyphs.
fn paint_found(
    layout: &Layout,
    find: &FlowFind,
    align: Align,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) {
    let shaped = &layout.shaped;
    for (index, range) in find.ranges.iter().enumerate() {
        let color = if find.active == Some(index) {
            find.colors.active_background
        } else {
            find.colors.background
        };
        let first = layout.lines.partition_point(|line| line.range.end <= range.start);
        for line in &layout.lines[first..] {
            if line.range.start >= range.end {
                break;
            }
            let x0 = layout.line_x(line, align);
            let baseline = bounds.origin.y + line.top + line.baseline;
            for piece in &line.pieces {
                let (start, end) = (range.start.max(piece.range.start), range.end.min(piece.range.end));
                let segment = &shaped.segments[piece.seg];
                if start >= end || segment.atom.is_some() || segment.math.is_some() {
                    continue;
                }
                let origin = x0 + piece.x + piece.pad - segment.x(piece.range.start);
                let (above, below) = if segment.code {
                    (shaped.code_ascent, shaped.code_descent)
                } else {
                    (shaped.ascent, shaped.descent)
                };
                window.paint_quad(fill(
                    Bounds::from_corners(
                        point(origin + segment.x(start), baseline - above),
                        point(origin + segment.x(end), baseline + below),
                    ),
                    color,
                ));
            }
        }
    }
}

impl Element for Flow {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        if !self.inline.chips.is_empty() {
            let foreground = cx.theme().foreground;
            self.style.chip_ink = self
                .inline
                .chips
                .iter()
                .map(|chip| {
                    chip.icon
                        .accent()
                        .map_or(foreground, |accent| crate::ui::composer::chip::ink(accent, cx))
                })
                .collect();
        }
        let shaped = shape(&self.inline, &self.style, window);
        *self.state.borrow_mut() = Some(Layout {
            shaped,
            lines: Vec::new(),
            wrap_width: None,
            size: Size::default(),
            bounds: None,
            hitbox: None,
            links: Vec::new(),
        });
        let state = self.state.clone();
        let inline = self.inline.clone();
        let wrap = self.style.wrap;
        let indent = self.style.indent;
        let style = Style {
            flex_shrink: if wrap { 1. } else { 0. },
            ..Style::default()
        };
        let layout_id =
            window.request_measured_layout(style, move |known, available, window, _| {
                let mut state = state.borrow_mut();
                let Some(layout) = state.as_mut() else {
                    return Size::default();
                };
                let (width, split) = if !wrap {
                    (None, false)
                } else if let Some(width) = known.width {
                    (Some(width), true)
                } else {
                    match available.width {
                        AvailableSpace::Definite(width) => (Some(width), true),
                        AvailableSpace::MinContent => (Some(px(0.)), false),
                        AvailableSpace::MaxContent => (None, false),
                    }
                };
                layout.relayout(&inline, width, split, indent);
                // GPUI rounds measured sizes up to whole device pixels, and Chrome keeps the
                // fraction: rounding to the nearest pixel instead keeps a column of flows from
                // drifting below the web's by up to a pixel each.
                let half_pixel = 0.5 / window.scale_factor();
                let mut size = layout.size;
                if size.height > px(half_pixel) {
                    size.height -= px(half_pixel);
                }
                size
            });
        (layout_id, ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let mut state = self.state.borrow_mut();
        let Some(layout) = state.as_mut() else {
            return;
        };
        if self.style.wrap {
            layout.relayout(
                &self.inline,
                Some(bounds.size.width),
                true,
                self.style.indent,
            );
        }
        layout.bounds = Some(bounds);
        self.icons.clear();
        self.formulas.clear();
        if !self.inline.math.is_empty() {
            let scale = window.scale_factor();
            let view = window.current_view();
            let em = px(super::math::Formula::em(f32::from(layout.shaped.icon)));
            for line in &layout.lines {
                let x0 = layout.line_x(line, self.style.align);
                let baseline = bounds.origin.y + line.top + line.baseline;
                for piece in &line.pieces {
                    let Some((index, placed, color)) = layout.shaped.segments[piece.seg].math else {
                        continue;
                    };
                    let Some(atom) = self.inline.math.get(index as usize) else {
                        continue;
                    };
                    let formula = &atom.formula;
                    let Some(image) =
                        super::math::raster(formula, em, color, scale, view, window, cx)
                    else {
                        continue;
                    };
                    // The wrapper clips at its padding box; the raster carries that padding.
                    let top = baseline - placed.above;
                    let clip = Bounds::new(
                        point(x0 + piece.x, top),
                        size(placed.width, placed.above + placed.below),
                    );
                    let at = Bounds::new(
                        point(x0 + piece.x, top + placed.svg_top - px(super::math::PAD_Y)),
                        size(
                            em * formula.width + px(super::math::PAD_X * 2.),
                            em * formula.height + px(super::math::PAD_Y * 2.),
                        ),
                    );
                    self.formulas.push((clip, at, image));
                }
            }
        }
        if !self.inline.chips.is_empty() {
            let icon = layout.shaped.icon;
            for line in &layout.lines {
                let x0 = layout.line_x(line, self.style.align);
                // Centered on the label's text, as `self-center` sets the svg in the chip.
                let center = bounds.origin.y + line.top + line.baseline
                    - (layout.shaped.ascent - layout.shaped.descent) / 2.;
                for piece in &line.pieces {
                    let Some(chip) = layout.shaped.segments[piece.seg]
                        .atom
                        .and_then(|atom| self.inline.chips.get(atom as usize))
                    else {
                        continue;
                    };
                    if let ChipIcon::Favicon(host) = &chip.icon {
                        // `MarkdownLinkFavicon`: 14px, `ms-[0.25em]`, `vertical-align:-0.125em`.
                        let side = px(FAVICON);
                        let mut element =
                            super::media::favicon(host, self.style.link, window, cx);
                        element.layout_as_root(size(side, side).map(Into::into), window, cx);
                        let baseline = bounds.origin.y + line.top + line.baseline;
                        let origin = point(
                            (x0 + piece.x + icon * 0.25).round(),
                            (baseline + icon * 0.125 - side).round(),
                        );
                        element.prepaint_at(origin, window, cx);
                        self.icons.push(element);
                        continue;
                    }
                    let mut element = chip.icon.element(f32::from(icon), cx);
                    element.layout_as_root(size(icon, icon).map(Into::into), window, cx);
                    // Whole pixels, so the icon's edges stay as crisp as Chromium draws them.
                    let origin = point((x0 + piece.x).round(), (center - icon / 2.).round());
                    element.prepaint_at(origin, window, cx);
                    self.icons.push(element);
                }
            }
        }
        if let Some(find) = &self.style.find {
            let (ascent, descent) = (layout.shaped.ascent, layout.shaped.descent);
            find.probe.push(Probed {
                entry: find.entry.clone(),
                inline: self.inline.clone(),
                lines: layout
                    .lines
                    .iter()
                    .map(|line| {
                        let baseline = bounds.origin.y + line.top + line.baseline;
                        (line.range.clone(), baseline - ascent, baseline + descent)
                    })
                    .collect(),
            });
        }
        let Some((scope, ..)) = &self.select else {
            return;
        };
        layout.hitbox = Some(window.insert_hitbox(bounds, HitboxBehavior::Normal));
        scope.frame.borrow_mut().text_bounds.push(bounds);
        if self.inline.links.is_empty() {
            layout.links.clear();
            return;
        }
        let mut rects: Vec<(u16, usize, Bounds<Pixels>)> = Vec::new();
        let spans = &self.inline.spans;
        let lines = &layout.lines;
        layout.for_each_char(
            &self.inline.text,
            self.style.align,
            |line, range, left, right| {
                let Some(link) = spans
                    .iter()
                    .find(|span| span.range.contains(&range.start))
                    .and_then(|span| span.marks.link)
                else {
                    return;
                };
                let index = lines.partition_point(|l| l.range.end <= range.start);
                match rects.last_mut() {
                    Some((last, last_line, rect)) if *last == link && *last_line == index => {
                        rect.size.width = right - rect.origin.x;
                    }
                    _ => rects.push((
                        link,
                        index,
                        Bounds::new(
                            point(left, bounds.origin.y + line.top),
                            size(right - left, line.height),
                        ),
                    )),
                }
            },
        );
        layout.links = rects
            .into_iter()
            .map(|(link, line, rect)| {
                (
                    link,
                    line,
                    rect,
                    window.insert_hitbox(rect, HitboxBehavior::Normal),
                )
            })
            .collect();
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let state = self.state.borrow();
        let Some(layout) = state.as_ref() else {
            return;
        };
        let align = self.style.align;
        let text = self.inline.text.clone();

        for line in &layout.lines {
            let x0 = layout.line_x(line, align);
            let baseline = bounds.origin.y + line.top + line.baseline;
            for piece in &line.pieces {
                if layout.shaped.segments[piece.seg].code {
                    let pill = layout.shaped.pill;
                    window.paint_quad(
                        fill(
                            Bounds::from_corners(
                                point(x0 + piece.x, baseline - pill.above),
                                point(x0 + piece.x + piece.width, baseline + pill.below),
                            ),
                            self.style.code_bg,
                        )
                        .corner_radii(px(CODE_RADIUS)),
                    );
                }
            }
        }

        if let Some(find) = &self.style.find {
            paint_found(layout, find, align, bounds, window);
        }

        if let Some((scope, order, _)) = &self.select
            && let Some((ranges, color)) = scope.highlight.borrow().as_ref()
        {
            let mine: Vec<&Range<usize>> = ranges
                .iter()
                .filter(|(o, _)| o == order)
                .map(|(_, range)| range)
                .collect();
            if !mine.is_empty() {
                let mut rects: Vec<Bounds<Pixels>> = Vec::new();
                layout.for_each_char(&text, align, |line, range, left, right| {
                    if !mine.iter().any(|r| range.start >= r.start && range.end <= r.end) {
                        return;
                    }
                    let top = bounds.origin.y + line.top;
                    match rects.last_mut() {
                        Some(rect)
                            if rect.origin.y == top && (rect.right() - left).abs() < px(0.5) =>
                        {
                            rect.size.width = right - rect.origin.x;
                        }
                        _ => rects.push(Bounds::new(point(left, top), size(right - left, line.height))),
                    }
                });
                if let Some(first) = rects.first() {
                    let mut painted = scope.painted.borrow_mut();
                    let top = first.top();
                    painted.highlight_top = Some(painted.highlight_top.map_or(top, |t| t.min(top)));
                }
                for rect in rects {
                    window.paint_quad(fill(rect, *color));
                }
            }
        }

        if let Some((scope, order, tab)) = &self.select {
            let selection = cx.theme().selection;
            let mut selected: Option<Range<usize>> = None;
            let mut rects: Vec<Bounds<Pixels>> = Vec::new();
            let points = scope
                .handle
                .snapshot(cx)
                .and_then(|snapshot| snapshot.window_points());
            let local = scope
                .local
                .borrow()
                .as_ref()
                .filter(|(o, _)| o == order)
                .map(|(_, range)| range.clone());
            if points.is_some() || local.is_some() {
                layout.for_each_char(&text, align, |line, range, left, right| {
                    let top = bounds.origin.y + line.top;
                    let bottom = top + line.height;
                    let hit = match (&local, points) {
                        (Some(local), _) => range.start >= local.start && range.end <= local.end,
                        (None, Some(points)) => {
                            in_band(left, right, top, bottom, points.anchor(), points.cursor())
                        }
                        (None, None) => false,
                    };
                    if !hit {
                        return;
                    }
                    let all = selected.get_or_insert(range.clone());
                    all.start = all.start.min(range.start);
                    all.end = all.end.max(range.end);
                    match rects.last_mut() {
                        Some(rect)
                            if rect.origin.y == top && (rect.right() - left).abs() < px(0.5) =>
                        {
                            rect.size.width = right - rect.origin.x;
                        }
                        _ => rects.push(Bounds::new(
                            point(left, top),
                            size(right - left, bottom - top),
                        )),
                    }
                });
            }
            for rect in &rects {
                window.paint_quad(fill(*rect, selection));
            }
            {
                let mut painted = scope.painted.borrow_mut();
                painted.flows.push((*order, text.clone()));
                if let Some(range) = &selected {
                    painted.selected.push((*order, range.clone(), rects.clone()));
                }
            }
            if let Some(range) = selected {
                scope
                    .frame
                    .borrow_mut()
                    .selected
                    .push((
                        *order,
                        *tab,
                        text[range].replace(super::parse::CHIP_ICON, ""),
                    ));
            }
        }

        let mut cursors: Vec<_> = layout
            .shaped
            .segments
            .iter()
            .map(|segment| segment.line.cursor())
            .collect();
        for line in &layout.lines {
            let x0 = layout.line_x(line, align);
            let baseline = bounds.origin.y + line.top + line.baseline;
            for piece in &line.pieces {
                let segment = &layout.shaped.segments[piece.seg];
                if segment.atom.is_some() || segment.math.is_some() {
                    continue;
                }
                let shaped = cursors[piece.seg].take_until(piece.range.end - segment.range.start);
                let origin_y = baseline
                    - ((line.height - shaped.ascent - shaped.descent) / 2. + shaped.ascent);
                let _ = shaped.paint(
                    point(x0 + piece.x + piece.pad, origin_y),
                    line.height,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
            }
        }

        for icon in &mut self.icons {
            icon.paint(window, cx);
        }
        for (clip, at, image) in &self.formulas {
            let _ = window.paint_image(*clip, *at, Corners::default(), image.clone(), 0, false);
        }

        let Some((scope, order, _)) = &self.select else {
            return;
        };
        let Some(hitbox) = layout.hitbox.clone() else {
            return;
        };
        window.set_cursor_style(CursorStyle::IBeam, &hitbox);
        let hovered = layout
            .links
            .iter()
            .find(|(.., hitbox)| hitbox.is_hovered(window))
            .map(|(link, ..)| *link);
        for (link, line, rect, link_hitbox) in &layout.links {
            window.set_cursor_style(CursorStyle::PointingHand, link_hitbox);
            if Some(*link) != hovered {
                continue;
            }
            let line = &layout.lines[*line];
            let chip = self
                .inline
                .spans
                .iter()
                .find(|span| span.marks.link == Some(*link))
                .and_then(|span| span.marks.chip);
            if let Some(chip) = chip {
                // `ContextChipLabel`: the label underlined `0.2em` below in the chip's ink.
                let em = layout.shaped.icon;
                let ink = self
                    .style
                    .chip_ink
                    .get(chip as usize)
                    .copied()
                    .unwrap_or(self.style.link);
                let y = bounds.origin.y + line.top + line.baseline + em * 0.2;
                let left = rect.origin.x + em * 1.2;
                if rect.right() > left {
                    window.paint_quad(fill(
                        Bounds::new(point(left, y), size(rect.right() - left, px(1.))),
                        ink,
                    ));
                }
                continue;
            }
            // `.chat-markdown a:hover`: dots 4px apart in the bottom 2px of the link's box.
            let center =
                bounds.origin.y + line.top + line.baseline + layout.shaped.descent - px(1.);
            let mut x = rect.origin.x + px(2.);
            while x <= rect.right() {
                window.paint_quad(
                    fill(
                        Bounds::new(
                            point(x - px(0.75), center - px(0.75)),
                            size(px(1.5), px(1.5)),
                        ),
                        self.style.link,
                    )
                    .corner_radii(px(0.75)),
                );
                x += px(4.);
            }
        }

        let links: Vec<(u16, Hitbox)> = layout
            .links
            .iter()
            .map(|(link, _, _, hitbox)| (*link, hitbox.clone()))
            .collect();
        let urls = self.inline.links.clone();
        let link_at = {
            let links = links.clone();
            move |window: &Window| {
                links
                    .iter()
                    .find(|(_, hitbox)| hitbox.is_hovered(window))
                    .map(|(link, _)| *link)
            }
        };

        window.on_mouse_event({
            let scope = scope.clone();
            let state = self.state.clone();
            let text = text.clone();
            let urls = urls.clone();
            let link_at = link_at.clone();
            let order = *order;
            move |event: &MouseDownEvent, phase, window, cx| {
                if !phase.bubble() || !hitbox.is_hovered(window) {
                    return;
                }
                if event.button == MouseButton::Right {
                    let url = link_at(window).and_then(|link| urls.get(link as usize).cloned());
                    let handler = scope.on_menu.borrow().clone();
                    if let (Some(url), Some(handler)) = (url, handler) {
                        cx.stop_propagation();
                        handler(&url, event.position, window, cx);
                    }
                    return;
                }
                if event.button != MouseButton::Left {
                    return;
                }
                if let Some(link) = link_at(window) {
                    *scope.press.borrow_mut() = urls
                        .get(link as usize)
                        .map(|url| (order, url.clone(), event.position));
                }
                if event.click_count < 2 {
                    return;
                }
                let index = state
                    .borrow()
                    .as_ref()
                    .and_then(|layout| layout.index_at(event.position, align));
                let Some(index) = index else {
                    return;
                };
                let range = if event.click_count == 2 {
                    word_at(&text, index)
                } else {
                    0..text.len()
                };
                *scope.local.borrow_mut() = Some((order, range));
                scope.handle.set_local_selection(true, cx);
                window.refresh();
            }
        });
        if links.is_empty() {
            return;
        }
        window.on_mouse_event({
            let scope = scope.clone();
            let link_at = link_at.clone();
            let urls = urls.clone();
            let order = *order;
            move |event: &MouseUpEvent, phase, window, cx| {
                if !phase.bubble() || event.button != MouseButton::Left {
                    return;
                }
                let pressed_here = scope
                    .press
                    .borrow()
                    .as_ref()
                    .is_some_and(|(pressed, ..)| *pressed == order);
                if !pressed_here {
                    return;
                }
                let Some((_, url, down)) = scope.press.borrow_mut().take() else {
                    return;
                };
                let still_on_it = link_at(window)
                    .and_then(|link| urls.get(link as usize))
                    .is_some_and(|hovered| *hovered == url);
                let moved = (event.position.x - down.x).abs() + (event.position.y - down.y).abs();
                if !still_on_it || moved >= px(4.) || url.is_empty() {
                    return;
                }
                let handler = scope.on_link.borrow().clone();
                match handler {
                    Some(handler) => handler(&url, window, cx),
                    None if opens_externally(&url) => cx.open_url(&url),
                    None => {}
                }
            }
        });
        window.on_mouse_event(move |_: &MouseMoveEvent, phase, window, _| {
            if phase.bubble() && link_at(window) != hovered {
                window.refresh();
            }
        });
    }
}

fn opens_externally(url: &str) -> bool {
    let lower = url.trim_start().to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://") || lower.starts_with("mailto:")
}

/// The word (or run of spaces) a double click at `index` selects.
fn word_at(text: &str, index: usize) -> Range<usize> {
    text.split_word_bound_indices()
        .map(|(start, word)| start..start + word.len())
        .find(|range| range.contains(&index))
        .or_else(|| {
            text.split_word_bound_indices()
                .next_back()
                .map(|(start, word)| start..start + word.len())
        })
        .unwrap_or(0..0)
}

/// The narrowest and widest a flow can lay out at: its longest word, and its longest line
/// unwrapped. Tables size their columns from these, as CSS auto table layout does.
pub fn intrinsic_widths(
    inline: &Inline,
    style: &FlowStyle,
    window: &mut Window,
) -> (Pixels, Pixels) {
    let shaped = shape(inline, style, window);
    let widest = |lines: Vec<Line>| lines.iter().map(|l| l.width).fold(px(0.), Pixels::max);
    let max = widest(break_lines(&shaped, inline, None, false, px(0.)));
    let min = widest(break_lines(&shaped, inline, Some(px(0.)), false, px(0.)));
    (min.ceil(), max.ceil())
}

#[cfg(test)]
mod tests {
    use super::{Extent, Line, Segment, Shaped, break_lines, in_band, push_range, word_at};
    use crate::ui::markdown::parse::{self, Inline};
    use gpui_kit::{ShapedLine, point, px};

    /// A shaped flow where every character is `advance` wide, with no font involved.
    fn fake(inline: &Inline, advance: f32) -> Shaped {
        let mut ranges = Vec::new();
        for span in inline.spans.iter() {
            let mut start = span.range.start;
            for (offset, _) in inline.text[span.range.clone()].match_indices('\n') {
                push_range(
                    &mut ranges,
                    start..span.range.start + offset,
                    span.marks.code,
                );
                start = span.range.start + offset + 1;
            }
            push_range(&mut ranges, start..span.range.end, span.marks.code);
        }
        let segments = ranges
            .into_iter()
            .map(|(range, code)| {
                let text = &inline.text[range.clone()];
                let xs: Vec<_> = text
                    .char_indices()
                    .enumerate()
                    .map(|(i, (offset, _))| (offset, px(advance * i as f32)))
                    .chain([(text.len(), px(advance * text.chars().count() as f32))])
                    .collect();
                let mut line = ShapedLine::default();
                line.text = text.to_owned().into();
                Segment {
                    range,
                    code,
                    atom: None,
                    math: None,
                    line,
                    xs,
                }
            })
            .collect();
        Shaped {
            ascent: px(14.),
            code_ascent: px(10.),
            code_descent: px(4.),
            icon: px(14.),
            segments,
            strut: Extent {
                above: px(16.875),
                below: px(5.875),
            },
            code_box: Extent {
                above: px(12.67),
                below: px(6.67),
            },
            pill: Extent {
                above: px(12.19),
                below: px(6.19),
            },
            pad_x: px(5.),
            descent: px(3.),
        }
    }

    fn texts(inline: &Inline, lines: &[Line]) -> Vec<String> {
        lines
            .iter()
            .map(|line| inline.text[line.range.clone()].to_owned())
            .collect()
    }

    #[test]
    fn lines_break_after_spaces_and_hang_them() {
        let inline = Inline::plain("aaa bbb ccc");
        let shaped = fake(&inline, 10.);
        let lines = break_lines(&shaped, &inline, Some(px(75.)), true, px(0.));
        assert_eq!(texts(&inline, &lines), ["aaa bbb ", "ccc"]);
        assert_eq!(lines[0].width, px(70.));
        assert_eq!(lines[1].top, lines[0].height);
    }

    #[test]
    fn a_word_wider_than_the_line_breaks_anywhere() {
        let inline = Inline::plain("abcdefgh");
        let shaped = fake(&inline, 10.);
        let lines = break_lines(&shaped, &inline, Some(px(30.)), true, px(0.));
        assert_eq!(texts(&inline, &lines), ["abc", "def", "gh"]);
        let min = break_lines(&shaped, &inline, Some(px(0.)), false, px(0.));
        assert_eq!(texts(&inline, &min), ["abcdefgh"]);
    }

    #[test]
    fn hard_breaks_end_lines_and_empty_lines_keep_their_height() {
        let inline = Inline::plain("a\n\nb");
        let shaped = fake(&inline, 10.);
        let lines = break_lines(&shaped, &inline, None, false, px(0.));
        assert_eq!(texts(&inline, &lines), ["a\n", "\n", "b"]);
        assert!(lines.iter().all(|line| line.height == px(22.75)));
    }

    #[test]
    fn inline_code_adds_its_padding_and_grows_the_line_box() {
        let doc = parse::parse("I added `clamp` now");
        let parse::Block::Paragraph(inline) = &doc.blocks[0] else {
            panic!()
        };
        let shaped = fake(inline, 10.);
        let lines = break_lines(&shaped, inline, None, false, px(0.));
        assert_eq!(lines.len(), 1);
        let line = &lines[0];
        assert_eq!(line.pieces.len(), 3);
        assert_eq!(line.pieces[1].width, px(60.));
        assert_eq!(line.pieces[1].pad, px(5.));
        assert_eq!(line.pieces[2].x, px(80. + 60.));
        assert_eq!(line.width, px((8 + 5 + 4) as f32 * 10. + 10.));
        assert_eq!(line.baseline, px(16.875));
        assert_eq!(line.height, px(16.875 + 6.67));
    }

    #[test]
    fn code_that_wraps_gets_a_pill_on_each_line() {
        let doc = parse::parse("x `aa bb`");
        let parse::Block::Paragraph(inline) = &doc.blocks[0] else {
            panic!()
        };
        let shaped = fake(inline, 10.);
        let lines = break_lines(&shaped, inline, Some(px(60.)), true, px(0.));
        assert_eq!(texts(inline, &lines), ["x aa ", "bb"]);
        assert_eq!(lines[1].pieces[0].width, px(30.));
    }

    #[test]
    fn the_selection_band_follows_reading_order() {
        let (top, bottom) = (px(0.), px(20.));
        let start = point(px(50.), px(10.));
        let end = point(px(10.), px(50.));
        assert!(in_band(px(60.), px(70.), top, bottom, start, end));
        assert!(!in_band(px(20.), px(30.), top, bottom, start, end));
        assert!(in_band(px(0.), px(10.), px(20.), px(40.), start, end));
        assert!(!in_band(px(20.), px(30.), px(40.), px(60.), start, end));
    }

    #[test]
    fn double_clicks_select_words() {
        assert_eq!(word_at("hello brave world", 8), 6..11);
        assert_eq!(word_at("hello brave world", 5), 5..6);
    }
}
