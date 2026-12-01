//! A painted page's selectable text (pdf.js's `TextLayer`, `WordTextLayer`): transparent text over
//! the page's picture, which joins the window's text selection. A drag selects the glyphs it
//! passes in reading order, a double click a word, Select All the page; the selection paints
//! over the glyphs and Copy takes their text. Links on the page follow on a click that selected
//! nothing.

use gpui_kit::base::{TextSelectionHandle, TextSelectionRegistration};
use gpui_kit::*;
use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use unicode_segmentation::UnicodeSegmentation;

/// A page's text and where each piece of it sits, as fractions of the page: `pieces[i]` covers
/// `text[pieces[i - 1].0..pieces[i].0]`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PageText {
    pub text: String,
    pub pieces: Vec<(usize, [f32; 4])>,
}

impl PageText {
    fn range(&self, index: usize) -> Range<usize> {
        let start = index.checked_sub(1).map_or(0, |at| self.pieces[at].0);
        start..self.pieces[index].0
    }
}

/// What a click on a link does.
pub type Follow = Rc<dyn Fn(&mut Window, &mut App)>;

/// One page's place in the window selection.
pub struct Layer {
    handle: TextSelectionHandle,
    _refresh: Subscription,
    /// The text the last frame selected on the page.
    selected: RefCell<String>,
    /// A double click's word, or the whole page under Select All.
    local: RefCell<Option<Range<usize>>>,
    /// The link a press went down on, and where.
    press: RefCell<Option<(usize, Point<Pixels>)>>,
}

impl Layer {
    pub fn new(window: &Window, cx: &mut App) -> Rc<Self> {
        let handle = TextSelectionHandle::new("", cx);
        let refresh = handle.refresh_window_on_change(window, cx);
        let layer = Rc::new(Layer {
            handle,
            _refresh: refresh,
            selected: RefCell::default(),
            local: RefCell::default(),
            press: RefCell::default(),
        });
        let weak = Rc::downgrade(&layer);
        layer.handle.copy_with(
            move |_| weak.upgrade().map(|layer| layer.selected.borrow().clone()).unwrap_or_default(),
            cx,
        );
        let weak = Rc::downgrade(&layer);
        layer.handle.clear_with(
            move |_| {
                if let Some(layer) = weak.upgrade() {
                    layer.local.borrow_mut().take();
                }
            },
            cx,
        );
        layer
    }

    /// `selectAllChildren`: the whole page.
    pub fn select_all(&self, text: &PageText, cx: &mut App) {
        *self.local.borrow_mut() = Some(0..text.text.len());
        self.handle.set_local_selection(true, cx);
    }
}

/// The layer over a page drawn at its element's bounds.
pub struct TextLayer {
    pub id: ElementId,
    pub layer: Rc<Layer>,
    pub text: Rc<PageText>,
    /// Reading order among the other pages.
    pub order: u64,
    pub color: Hsla,
    /// Each link's box as fractions of the page, and what it does.
    pub links: Vec<([f32; 4], Follow)>,
}

pub struct Prepaint {
    hitbox: Hitbox,
    rects: Vec<Bounds<Pixels>>,
    /// The text's lines, which show the text cursor.
    lines: Vec<Hitbox>,
    links: Vec<Hitbox>,
}

/// The pieces joined into lines: neighbours on one row that touch or nearly do.
fn lines(rects: &[Bounds<Pixels>]) -> Vec<Bounds<Pixels>> {
    let mut lines: Vec<Bounds<Pixels>> = Vec::new();
    for rect in rects.iter().filter(|rect| rect.size.width > px(0.)) {
        match lines.last_mut() {
            Some(line)
                if (line.top() - rect.top()).abs() < rect.size.height * 0.5
                    && rect.left() <= line.right() + rect.size.height
                    && rect.right() >= line.left() =>
            {
                *line = line.union(rect);
            }
            _ => lines.push(*rect),
        }
    }
    lines
}

fn rect(bounds: Bounds<Pixels>, [x0, y0, x1, y1]: [f32; 4]) -> Bounds<Pixels> {
    let (w, h) = (bounds.size.width, bounds.size.height);
    Bounds::from_corners(
        point(bounds.origin.x + w * x0, bounds.origin.y + h * y0),
        point(bounds.origin.x + w * x1, bounds.origin.y + h * y1),
    )
}

/// Whether a piece on the row `top..bottom` falls in the selection from `start` to `end`.
fn in_band(piece: Bounds<Pixels>, start: Point<Pixels>, end: Point<Pixels>) -> bool {
    let (top, bottom) = (piece.top(), piece.bottom());
    let in_row = |point: Point<Pixels>| point.y >= top && point.y < bottom;
    if bottom <= start.y.min(end.y) || top > start.y.max(end.y) {
        return false;
    }
    let x = (piece.left() + piece.right()) / 2.;
    if in_row(start) && in_row(end) {
        return x >= start.x.min(end.x) && x <= start.x.max(end.x);
    }
    let (first, last) = if start.y < end.y { (start, end) } else { (end, start) };
    if in_row(first) {
        x >= first.x
    } else if in_row(last) {
        x <= last.x
    } else {
        true
    }
}

impl Element for TextLayer {
    type RequestLayoutState = ();
    type PrepaintState = Prepaint;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let style = Style {
            position: Position::Absolute,
            inset: Edges {
                top: px(0.).into(),
                right: px(0.).into(),
                bottom: px(0.).into(),
                left: px(0.).into(),
            },
            size: Size { width: relative(1.).into(), height: relative(1.).into() },
            ..Style::default()
        };
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Prepaint {
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        let rects: Vec<Bounds<Pixels>> = self.text.pieces.iter().map(|(_, r)| rect(bounds, *r)).collect();
        let lines = lines(&rects)
            .into_iter()
            .map(|line| window.insert_hitbox(line, HitboxBehavior::Normal))
            .collect();
        let links = self
            .links
            .iter()
            .map(|(r, _)| window.insert_hitbox(rect(bounds, *r), HitboxBehavior::Normal))
            .collect();
        let registration = TextSelectionRegistration::new(hitbox.clone(), bounds)
            .with_document_order(self.order)
            .with_text_bounds(rects.clone())
            .with_rendered_element(&self.layer.handle, window, cx);
        self.layer.handle.register(registration, window, cx);
        Prepaint { hitbox, rects, lines, links }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        prepaint: &mut Prepaint,
        window: &mut Window,
        cx: &mut App,
    ) {
        let text = &self.text;
        let points = self.layer.handle.snapshot(cx).and_then(|snapshot| snapshot.window_points());
        let local = self.layer.local.borrow().clone();
        let mut selected = String::new();
        let mut marks: Vec<Bounds<Pixels>> = Vec::new();
        for (index, piece) in prepaint.rects.iter().enumerate() {
            let range = text.range(index);
            let hit = match (&local, points) {
                (Some(local), _) => range.start >= local.start && range.end <= local.end && range.start < range.end,
                (None, Some(points)) => in_band(*piece, points.anchor(), points.cursor()),
                (None, None) => false,
            };
            if !hit {
                continue;
            }
            selected.push_str(text.text.get(range).unwrap_or(""));
            match marks.last_mut() {
                Some(last) if last.top() == piece.top() && (last.right() - piece.left()).abs() < px(1.) => {
                    *last = last.union(piece);
                }
                _ => marks.push(*piece),
            }
        }
        for mark in marks {
            window.paint_quad(fill(mark, self.color));
        }
        *self.layer.selected.borrow_mut() = selected;
        for line in &prepaint.lines {
            window.set_cursor_style(CursorStyle::IBeam, line);
        }
        for link in &prepaint.links {
            window.set_cursor_style(CursorStyle::PointingHand, link);
        }
        let hitbox = prepaint.hitbox.clone();
        let layer = self.layer.clone();
        let page = self.text.clone();
        let rects = prepaint.rects.clone();
        let links = prepaint.links.clone();
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if !phase.bubble() || event.button != MouseButton::Left || !hitbox.is_hovered(window) {
                return;
            }
            if let Some(link) = links.iter().position(|link| link.is_hovered(window)) {
                *layer.press.borrow_mut() = Some((link, event.position));
            }
            if event.click_count != 2 {
                return;
            }
            let Some(index) = rects.iter().position(|rect| rect.contains(&event.position)) else { return };
            let at = page.range(index).start;
            let word = page
                .text
                .split_word_bound_indices()
                .map(|(start, word)| start..start + word.len())
                .find(|range| range.contains(&at));
            if let Some(word) = word {
                *layer.local.borrow_mut() = Some(word);
                layer.handle.set_local_selection(true, cx);
                window.refresh();
            }
        });
        if self.links.is_empty() {
            return;
        }
        let layer = self.layer.clone();
        let follows: Vec<Follow> = self.links.iter().map(|(_, follow)| follow.clone()).collect();
        let links = prepaint.links.clone();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
            if !phase.bubble() || event.button != MouseButton::Left {
                return;
            }
            let Some((link, down)) = layer.press.borrow_mut().take() else { return };
            let moved = (event.position.x - down.x).abs() + (event.position.y - down.y).abs();
            // A link follows only when the click left the selection collapsed.
            if moved >= px(4.) || !links.get(link).is_some_and(|hitbox| hitbox.is_hovered(window)) {
                return;
            }
            if let Some(follow) = follows.get(link) {
                follow(window, cx);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{PageText, in_band};
    use gpui_kit::{Bounds, point, px, size};

    #[test]
    fn the_band_runs_in_reading_order() {
        let piece = |x: f32, y: f32| Bounds::new(point(px(x), px(y)), size(px(10.), px(10.)));
        let (start, end) = (point(px(25.), px(5.)), point(px(15.), px(25.)));
        assert!(!in_band(piece(0., 0.), start, end));
        assert!(in_band(piece(30., 0.), start, end));
        assert!(in_band(piece(0., 10.), start, end));
        assert!(in_band(piece(0., 20.), start, end));
        assert!(!in_band(piece(30., 20.), start, end));
        assert!(!in_band(piece(0., 40.), start, end));
        let text = PageText { text: "ab\ncd".into(), pieces: vec![(1, [0.; 4]), (3, [0.; 4]), (5, [0.; 4])] };
        assert_eq!((text.range(0), text.range(1), text.range(2)), (0..1, 1..3, 3..5));
    }
}
