//! Annotating a page (`apps/desktop/src/preview/PickPreload.ts` with `AnnotationIds.ts`,
//! `AnnotationKeyboard.ts`, `AnnotationStroke.ts`, and `Manager.ts`'s screenshot crop), and the
//! composer record it becomes (`lib/composerContextRecords.ts`, `lib/elementContext.ts`).
//! Coordinates are the page's CSS pixels, from its viewport's top left.

use crate::model::prompt::{kind_scoped_id, sanitize_label};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    pub fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.x && x <= self.x + self.width && y >= self.y && y <= self.y + self.height
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Select,
    Marquee,
    Draw,
    Erase,
}

/// The toolbar's buttons: tool, label, title.
pub const TOOLS: [(Tool, &str, &str); 4] = [
    (Tool::Select, "Select", "Select elements (V)"),
    (Tool::Marquee, "Region", "Draw a region or marquee-select elements (R)"),
    (Tool::Draw, "Draw", "Draw freehand (D)"),
    (Tool::Erase, "Erase", "Remove an annotation target (E)"),
];

/// The tool keys, when the comment field doesn't have the keyboard.
pub fn tool_for_key(key: &str) -> Option<Tool> {
    Some(match key {
        "v" => Tool::Select,
        "r" => Tool::Marquee,
        "d" => Tool::Draw,
        "e" => Tool::Erase,
        _ => return None,
    })
}

pub const STROKE_WIDTH: f64 = 4.;

/// `createAnnotationIdSource`: a per-page-load nonce keeps drafts from different loads apart.
pub struct IdSource {
    page_load: String,
    sequence: u64,
}

impl IdSource {
    pub fn new() -> Self {
        use rand::Rng as _;
        let mut rng = rand::rng();
        let page_load = format!(
            "{}{}",
            radix36(u64::from(rng.random::<u32>())),
            radix36(u64::from(rng.random::<u32>()))
        );
        Self {
            page_load,
            sequence: 0,
        }
    }

    pub fn next(&mut self, prefix: &str) -> String {
        self.sequence += 1;
        format!("{prefix}_{}_{}", self.page_load, radix36(self.sequence))
    }
}

pub fn radix36(mut value: u64) -> String {
    const DIGITS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    if value == 0 {
        return "0".into();
    }
    let mut out = Vec::new();
    while value > 0 {
        out.push(DIGITS[(value % 36) as usize]);
        value /= 36;
    }
    out.reverse();
    String::from_utf8(out).unwrap_or_default()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Submission {
    Attach,
    Send,
}

/// `resolveAnnotationSubmission`: Enter attaches, Cmd/Ctrl+Enter sends when sending is allowed.
pub fn submission(key: &str, modified: bool, shift: bool, composing: bool, can_send: bool) -> Option<Submission> {
    if key != "enter" || shift || composing {
        return None;
    }
    if modified {
        can_send.then_some(Submission::Send)
    } else {
        Some(Submission::Attach)
    }
}

pub fn normalize_rect(start: Point, end: Point) -> Rect {
    Rect {
        x: start.x.min(end.x),
        y: start.y.min(end.y),
        width: (end.x - start.x).abs(),
        height: (end.y - start.y).abs(),
    }
}

/// `isUsableRect`.
pub fn usable(rect: &Rect) -> bool {
    rect.width >= 3. && rect.height >= 3.
}

/// `unionRects`: padded, and not clipped to the viewport.
pub fn union_rects(rects: &[Rect], padding: f64) -> Option<Rect> {
    let first = rects.first()?;
    let (mut left, mut top) = (first.x, first.y);
    let (mut right, mut bottom) = (first.x + first.width, first.y + first.height);
    for rect in &rects[1..] {
        left = left.min(rect.x);
        top = top.min(rect.y);
        right = right.max(rect.x + rect.width);
        bottom = bottom.max(rect.y + rect.height);
    }
    Some(Rect {
        x: left - padding,
        y: top - padding,
        width: right - left + padding * 2.,
        height: bottom - top + padding * 2.,
    })
}

/// A freehand stroke as `AnnotationStroke.ts` keeps it: its points and padded bounds.
#[derive(Clone, Debug, PartialEq)]
pub struct Stroke {
    pub id: String,
    pub color: String,
    pub width: f64,
    pub points: Vec<Point>,
    min: Point,
    max: Point,
}

impl Stroke {
    pub fn start(id: String, color: String, point: Point) -> Self {
        Self {
            id,
            color,
            width: STROKE_WIDTH,
            points: vec![point],
            min: point,
            max: point,
        }
    }

    pub fn add(&mut self, point: Point) {
        self.points.push(point);
        self.min = Point {
            x: self.min.x.min(point.x),
            y: self.min.y.min(point.y),
        };
        self.max = Point {
            x: self.max.x.max(point.x),
            y: self.max.y.max(point.y),
        };
    }

    /// `strokeBounds`.
    pub fn bounds(&self) -> Rect {
        let padding = self.width + 3.;
        Rect {
            x: self.min.x - padding,
            y: self.min.y - padding,
            width: self.max.x - self.min.x + padding * 2.,
            height: self.max.y - self.min.y + padding * 2.,
        }
    }

    /// The quadratic curve the overlay draws: `M p0 (Q p_i mid(p_i, p_i+1))* L p_last`.
    pub fn curve(&self) -> Vec<Segment> {
        let mut segments = Vec::new();
        let Some(first) = self.points.first() else {
            return segments;
        };
        segments.push(Segment::Move(*first));
        for pair in self.points.windows(2).skip(1) {
            let (current, next) = (pair[0], pair[1]);
            segments.push(Segment::Quad(
                current,
                Point {
                    x: (current.x + next.x) / 2.,
                    y: (current.y + next.y) / 2.,
                },
            ));
        }
        if let Some(last) = self.points.last() {
            segments.push(Segment::Line(*last));
        }
        segments
    }

    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "color": self.color,
            "width": self.width,
            "points": self.points,
            "bounds": self.bounds(),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Segment {
    Move(Point),
    Quad(Point, Point),
    Line(Point),
}

/// `positionCompactEditor`: beside the marks, on whichever side spills least out of the page.
pub fn compact_editor_position(bounds: Rect, editor: (f64, f64), viewport: (f64, f64)) -> (f64, f64) {
    let (width, height) = editor;
    let gap = 8.;
    let candidates = [
        (bounds.x + bounds.width + gap, bounds.y),
        (bounds.x - width - gap, bounds.y),
        (bounds.x + bounds.width - width, bounds.y + bounds.height + gap),
        (bounds.x + bounds.width - width, bounds.y - height - gap),
    ];
    let overflow = |(left, top): (f64, f64)| {
        (-left).max(0.)
            + (-top).max(0.)
            + (left + width - viewport.0).max(0.)
            + (top + height - viewport.1).max(0.)
    };
    let best = candidates
        .into_iter()
        .fold(candidates[0], |best, c| if overflow(c) < overflow(best) { c } else { best });
    clamp_editor(best, editor, viewport)
}

/// `clampEditorPosition`: 8px inside the page.
pub fn clamp_editor((left, top): (f64, f64), (width, height): (f64, f64), viewport: (f64, f64)) -> (f64, f64) {
    let margin = 8.;
    (
        left.max(margin).min(margin.max(viewport.0 - width - margin)),
        top.max(margin).min(margin.max(viewport.1 - height - margin)),
    )
}

/// `cropAnnotationScreenshot`: the device-pixel crop of a capture `full` pixels wide, or `None`
/// when no target shows in it.
pub fn crop(full: (u32, u32), crop: Option<Rect>, scale: f64, targets: &[Rect]) -> Option<(u32, u32, u32, u32)> {
    let (width, height) = (f64::from(full.0), f64::from(full.1));
    if full.0 == 0 || full.1 == 0 {
        return None;
    }
    let scale = if scale.is_finite() && scale > 0. { scale } else { 1. };
    let shows = targets.iter().any(|rect| {
        (rect.width > 0. || rect.height > 0.)
            && rect.x * scale < width
            && rect.y * scale < height
            && if rect.width == 0. { rect.x >= 0. } else { rect.x + rect.width > 0. }
            && if rect.height == 0. { rect.y >= 0. } else { rect.y + rect.height > 0. }
    });
    if !targets.is_empty() && !shows {
        return None;
    }
    let Some(crop) = crop else {
        return Some((0, 0, full.0, full.1));
    };
    let x = (crop.x * scale).floor().max(0.);
    let y = (crop.y * scale).floor().max(0.);
    let right = ((crop.x + crop.width) * scale).ceil().min(width);
    let bottom = ((crop.y + crop.height) * scale).ceil().min(height);
    if right <= x || bottom <= y {
        return None;
    }
    Some((x as u32, y as u32, (right - x) as u32, (bottom - y) as u32))
}

/// What the overlay holds for a selected element: the page's description and its rect.
#[derive(Clone, Debug, PartialEq)]
pub struct Selected {
    pub id: String,
    /// The element's handle in the page script.
    pub handle: u64,
    pub label: String,
    /// `visibleElementRect`: clipped to the viewport and scrolling ancestors.
    pub visible: Rect,
    /// `getBoundingClientRect`, what the payload reports.
    pub rect: Rect,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Region {
    pub id: String,
    pub rect: Rect,
}

/// The marks of a session: everything Erase removes and the screenshot shows.
#[derive(Default)]
pub struct Marks {
    pub selected: Vec<Selected>,
    pub regions: Vec<Region>,
    pub strokes: Vec<Stroke>,
}

impl Marks {
    pub fn is_empty(&self) -> bool {
        self.selected.is_empty() && self.regions.is_empty() && self.strokes.is_empty()
    }

    /// `removeTargetAtPoint`: the newest element, then the first region, then the first stroke.
    pub fn erase_at(&mut self, x: f64, y: f64) -> bool {
        if let Some(index) = self.selected.iter().rposition(|s| s.rect.contains(x, y)) {
            self.selected.remove(index);
            return true;
        }
        if let Some(index) = self.regions.iter().position(|r| r.rect.contains(x, y)) {
            self.regions.remove(index);
            return true;
        }
        if let Some(index) = self.strokes.iter().position(|s| s.bounds().contains(x, y)) {
            self.strokes.remove(index);
            return true;
        }
        false
    }

    /// `toggleSelected`: a press selects alone, Shift adds, and a press on a selection drops it.
    pub fn toggle(&mut self, picked: Selected, additive: bool) {
        if let Some(index) = self.selected.iter().position(|s| s.handle == picked.handle) {
            self.selected.remove(index);
            return;
        }
        if !additive {
            self.selected.clear();
        }
        self.selected.push(picked);
    }

    /// `addSelected` for a marquee: elements not already selected.
    pub fn add(&mut self, picked: Selected) {
        if !self.selected.iter().any(|s| s.handle == picked.handle) {
            self.selected.push(picked);
        }
    }

    /// `getAnnotationBounds`: what the editor sits beside.
    pub fn bounds(&self) -> Option<Rect> {
        let rects: Vec<Rect> = self
            .selected
            .iter()
            .map(|s| s.visible)
            .filter(|r| r.width > 0. && r.height > 0.)
            .chain(self.regions.iter().map(|r| r.rect))
            .chain(self.strokes.iter().map(Stroke::bounds))
            .collect();
        union_rects(&rects, 0.)
    }

    /// The submitted screenshot's area, padded 20px, and the targets it must show.
    pub fn screenshot_rect(&self) -> (Option<Rect>, Vec<Rect>) {
        let targets: Vec<Rect> = self
            .selected
            .iter()
            .map(|s| s.rect)
            .chain(self.regions.iter().map(|r| r.rect))
            .chain(self.strokes.iter().map(Stroke::bounds))
            .collect();
        (union_rects(&targets, 20.), targets)
    }
}

/// `PreviewAnnotationPayload`, from the marks and the elements' captured details.
#[allow(clippy::too_many_arguments)]
pub fn payload(
    id: &str,
    (page_url, page_title): (&str, &str),
    comment: &str,
    marks: &Marks,
    elements: &[Value],
    style_changes: &[StyleChange],
    screenshot: Option<Value>,
    created_at: &str,
) -> Value {
    let title = page_title.trim();
    json!({
        "id": id,
        "pageUrl": page_url,
        "pageTitle": if title.is_empty() { Value::Null } else { json!(title) },
        "comment": comment.trim(),
        "elements": marks.selected.iter().zip(elements).map(|(target, element)| json!({
            "id": target.id,
            "element": element,
            "rect": target.rect,
        })).collect::<Vec<_>>(),
        "regions": marks.regions.iter().map(|r| json!({"id": r.id, "rect": r.rect})).collect::<Vec<_>>(),
        "strokes": marks.strokes.iter().map(Stroke::to_json).collect::<Vec<_>>(),
        "styleChanges": style_changes.iter().map(|change| {
            // A change carries its element's selector once the details are in.
            let selector = marks
                .selected
                .iter()
                .zip(elements)
                .find(|(target, _)| target.id == change.target_id)
                .and_then(|(_, element)| element.get("selector").and_then(Value::as_str).map(str::to_owned));
            json!({
                "targetId": change.target_id,
                "selector": selector,
                "property": change.property,
                "previousValue": change.previous_value,
                "value": change.value,
            })
        }).collect::<Vec<_>>(),
        "screenshot": screenshot.unwrap_or(Value::Null),
        "createdAt": created_at,
    })
}

/// `toStackFrame`: a page-reported frame, each field a string, a finite number or null.
fn stack_frame(frame: &Value) -> Value {
    let text = |key: &str| frame.get(key).and_then(Value::as_str).map_or(Value::Null, |t| json!(t));
    let number = |key: &str| match frame.get(key) {
        Some(Value::Number(n)) if n.as_f64().is_some_and(f64::is_finite) => Value::Number(n.clone()),
        _ => Value::Null,
    };
    json!({
        "functionName": text("functionName"),
        "fileName": text("fileName"),
        "lineNumber": number("lineNumber"),
        "columnNumber": number("columnNumber"),
    })
}

/// `PickedElementPayload` from the page script's report (`captureElement`), every field checked.
pub fn picked_element(value: &Value, page_url: &str, page_title: &str, picked_at: &str) -> Value {
    let text = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_owned);
    let title = page_title.trim();
    let stack: Vec<Value> = value
        .get("stack")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(stack_frame)
        .collect();
    json!({
        "pageUrl": text("pageUrl").unwrap_or_else(|| page_url.to_owned()),
        "pageTitle": if title.is_empty() { Value::Null } else { json!(title) },
        "tagName": text("tagName").unwrap_or_else(|| "div".into()),
        "selector": text("selector"),
        "htmlPreview": text("htmlPreview").unwrap_or_default(),
        "componentName": text("componentName"),
        "source": stack.first().cloned().unwrap_or(Value::Null),
        "stack": stack,
        "styles": text("styles").unwrap_or_default(),
        "pickedAt": picked_at,
    })
}

/// `PreviewAnnotationStyleChange`, keyed by its target and property while the session lasts.
#[derive(Clone, Debug, PartialEq)]
pub struct StyleChange {
    pub target_id: String,
    pub property: String,
    pub previous_value: String,
    pub value: String,
}

/// `setStyleForSelected`'s record: one change per target and property, keeping the value the
/// property had before the first edit.
pub fn record_style_change(changes: &mut Vec<StyleChange>, target_id: &str, property: &str, computed_before: &str, value: &str) {
    match changes
        .iter_mut()
        .find(|change| change.target_id == target_id && change.property == property)
    {
        Some(change) => change.value = value.to_owned(),
        None => changes.push(StyleChange {
            target_id: target_id.to_owned(),
            property: property.to_owned(),
            previous_value: computed_before.trim().to_owned(),
            value: value.to_owned(),
        }),
    }
}

/// The style editor's font menus (`fontFamily`, `fontWeight`).
pub const FONT_FAMILIES: [&str; 5] = ["inherit", "system-ui", "sans-serif", "serif", "monospace"];
pub const FONT_WEIGHTS: [&str; 7] = ["300", "400", "500", "600", "700", "800", "900"];

/// `parseFloat`: the number a CSS value starts with.
pub fn parse_float(value: &str) -> Option<f64> {
    let value = value.trim_start();
    let mut end = 0;
    let mut seen_digit = false;
    let mut seen_dot = false;
    for (index, c) in value.char_indices() {
        match c {
            '+' | '-' if index == 0 => {}
            '.' if !seen_dot => seen_dot = true,
            c if c.is_ascii_digit() => seen_digit = true,
            _ => break,
        }
        end = index + c.len_utf8();
    }
    if !seen_digit {
        return None;
    }
    value[..end].parse().ok()
}

/// The style editor's fields as `syncStyleControls` fills them from the first selected
/// element's computed style.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct StyleFields {
    pub width: String,
    pub height: String,
    pub aspect_ratio: f64,
    pub font_family: String,
    pub font_size: String,
    pub font_weight: String,
    pub line_height: String,
    pub color: String,
    pub background: String,
    pub border_color: String,
    pub opacity: f64,
    pub radius: String,
    pub border_width: String,
    pub padding: String,
    pub margin: String,
    pub gap: String,
}

pub fn style_fields(computed: &Value) -> Option<StyleFields> {
    let text = |key: &str| computed.get(key).and_then(Value::as_str).unwrap_or_default().to_owned();
    let number = |key: &str| computed.get(key).and_then(Value::as_f64).filter(|n| n.is_finite());
    let rounded = |value: Option<f64>, fallback: f64| format!("{}", value.unwrap_or(fallback).round() as i64);
    let (width, height) = (number("width")?, number("height")?);
    let weight = text("fontWeight");
    let family = text("fontFamily");
    let gap = text("gap");
    Some(StyleFields {
        width: rounded(Some(width), 0.),
        height: rounded(Some(height), 0.),
        aspect_ratio: if height > 0. { width / height } else { 1. },
        font_family: if FONT_FAMILIES.contains(&family.as_str()) { family } else { "inherit".into() },
        font_size: rounded(parse_float(&text("fontSize")).filter(|n| *n != 0.), 16.),
        font_weight: if !weight.is_empty() && weight.chars().all(|c| c.is_ascii_digit()) { weight } else { "400".into() },
        line_height: text("lineHeight"),
        color: text("color"),
        background: text("backgroundColor"),
        border_color: text("borderColor"),
        opacity: parse_float(&text("opacity")).unwrap_or(1.).clamp(0., 1.),
        radius: rounded(parse_float(&text("borderRadius")), 0.),
        border_width: rounded(parse_float(&text("borderWidth")), 0.),
        padding: text("padding"),
        margin: text("margin"),
        gap: if gap == "normal" { "0px".into() } else { gap },
    })
}

/// The other side of a locked aspect ratio as the size fields type it: whole pixels, at least 1.
pub fn locked_side(typed: f64, ratio: f64, typed_is_width: bool) -> Option<u64> {
    if !(ratio > 0. && ratio.is_finite()) {
        return None;
    }
    let other = if typed_is_width { typed / ratio } else { typed * ratio };
    Some(other.round().max(1.) as u64)
}

const LABEL_UNITS: usize = 48;
const COMMENT_MAX: usize = 8_000;
const ELEMENT_TEXT_LIMIT: usize = 4_000;
const TRUNCATION_MARKER: &str = "\n… truncated …";

fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// The longest prefix of at most `units` UTF-16 units that doesn't split a pair.
fn utf16_prefix(text: &str, units: usize) -> &str {
    let mut used = 0;
    for (index, c) in text.char_indices() {
        used += c.len_utf16();
        if used > units {
            return &text[..index];
        }
    }
    text
}

/// `previewAnnotationContextLabel`: the comment, shortened to 48 units, or the page's title.
pub fn label(comment: &str, page_title: &str) -> String {
    let comment = comment.split_whitespace().collect::<Vec<_>>().join(" ");
    if !comment.is_empty() {
        if utf16_len(&comment) <= LABEL_UNITS {
            return comment;
        }
        return format!("{}…", utf16_prefix(&comment, LABEL_UNITS - 1).trim_end());
    }
    let title = page_title.trim();
    if title.is_empty() {
        "Preview annotation".into()
    } else {
        title.to_owned()
    }
}

/// `previewAnnotationTargetSummary`, in English for the agent.
pub fn target_summary(elements: usize, regions: usize, strokes: usize) -> String {
    let plural = |count: usize, noun: &str| format!("{count} {noun}{}", if count == 1 { "" } else { "s" });
    let mut parts = Vec::new();
    if elements > 0 {
        parts.push(plural(elements, "selected element"));
    }
    if regions > 0 {
        parts.push(plural(regions, "marked region"));
    }
    if strokes > 0 {
        parts.push(plural(strokes, "drawing"));
    }
    parts.join(", ")
}

/// `clampContextText`.
fn clamp_text(value: &str, max: usize) -> String {
    if utf16_len(value) <= max {
        return value.to_owned();
    }
    let end = max.saturating_sub(utf16_len(TRUNCATION_MARKER));
    format!("{}{TRUNCATION_MARKER}", utf16_prefix(value, end))
}

/// `truncateString` after `normalizeText`.
fn element_text(value: &str) -> String {
    let normalized = value.replace("\r\n", "\n");
    let normalized = normalized.trim_matches('\n');
    if utf16_len(normalized) <= ELEMENT_TEXT_LIMIT {
        return normalized.to_owned();
    }
    format!("{}…", utf16_prefix(normalized, ELEMENT_TEXT_LIMIT - 1))
}

/// `normalizeElementContextSelection`.
fn element_context(raw: &Value) -> Option<Value> {
    let text = |key: &str| raw.get(key).and_then(Value::as_str).map(str::trim);
    let optional = |key: &str| text(key).filter(|t| !t.is_empty());
    let page_url = text("pageUrl").filter(|t| !t.is_empty())?;
    let tag_name = text("tagName").filter(|t| !t.is_empty())?.to_lowercase();
    let frame = raw
        .get("source")
        .filter(|source| source.is_object())
        .or_else(|| raw.get("stack").and_then(Value::as_array).and_then(|stack| stack.first()));
    let source = frame.map_or(Value::Null, |frame| {
        let text = |key: &str| {
            frame
                .get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map_or(Value::Null, |t| json!(t))
        };
        json!({
            "functionName": text("functionName"),
            "fileName": text("fileName"),
            "lineNumber": frame.get("lineNumber").cloned().unwrap_or(Value::Null),
            "columnNumber": frame.get("columnNumber").cloned().unwrap_or(Value::Null),
        })
    });
    Some(json!({
        "pageUrl": page_url,
        "pageTitle": text("pageTitle"),
        "tagName": tag_name,
        "selector": optional("selector"),
        "htmlPreview": element_text(raw.get("htmlPreview").and_then(Value::as_str).unwrap_or_default()),
        "componentName": optional("componentName"),
        "source": source,
        "styles": element_text(raw.get("styles").and_then(Value::as_str).unwrap_or_default()),
    }))
}

pub fn context_id(annotation_id: &str) -> String {
    kind_scoped_id("preview-annotation", annotation_id)
}

/// `previewAnnotationContextRecord`, without a screenshot record: this client sends images as
/// the turn's attachments, not as image records.
pub fn context_record(annotation: &Value) -> Value {
    let text = |key: &str| annotation.get(key).and_then(Value::as_str).unwrap_or_default();
    let list = |key: &str| {
        annotation
            .get(key)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    let (elements, regions, strokes) = (list("elements"), list("regions"), list("strokes"));
    let style_changes = list("styleChanges");
    let change_text = |change: &Value, key: &str| change.get(key).and_then(Value::as_str).unwrap_or_default().to_owned();
    let targets: Vec<(Value, Value)> = elements
        .iter()
        .filter_map(|target| {
            Some((
                target.get("id")?.clone(),
                element_context(target.get("element")?)?,
            ))
        })
        .collect();
    let title = annotation.get("pageTitle").and_then(Value::as_str).unwrap_or_default();
    let mut record = json!({
        "version": 1,
        "contextId": context_id(text("id")),
        "kind": "preview-annotation",
        "label": sanitize_label(&label(text("comment"), title), "preview-annotation"),
        "annotationId": text("id"),
        "pageUrl": text("pageUrl"),
        "pageTitle": annotation.get("pageTitle").cloned().unwrap_or(Value::Null),
        "comment": clamp_text(text("comment").trim(), COMMENT_MAX),
        "targetSummary": target_summary(elements.len(), regions.len(), strokes.len()),
        "styleChanges": style_changes.iter().map(|change| {
            let previous = change_text(change, "previousValue");
            format!(
                "{}: {} → {}",
                change_text(change, "property"),
                if previous.is_empty() { "(unset)" } else { &previous },
                change_text(change, "value")
            )
        }).collect::<Vec<_>>(),
        "styleChangeDetails": style_changes,
    });
    if !targets.is_empty() {
        record["elements"] = targets.iter().map(|(_, e)| e.clone()).collect();
        record["elementIds"] = targets.iter().map(|(id, _)| id.clone()).collect();
    }
    if !regions.is_empty() {
        record["regionCount"] = json!(regions.len());
    }
    if !strokes.is_empty() {
        record["strokeCount"] = json!(strokes.len());
    }
    record
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f64, y: f64, width: f64, height: f64) -> Rect {
        Rect { x, y, width, height }
    }


    #[test]
    fn the_style_editor_reads_the_computed_style_as_the_overlay_does() {
        assert_eq!(parse_float("16.5px"), Some(16.5));
        assert_eq!(parse_float(" -2em"), Some(-2.));
        assert_eq!(parse_float("normal"), None);
        assert_eq!(parse_float(".5"), Some(0.5));
        let fields = style_fields(&json!({
            "width": 120.4, "height": 40.0, "fontSize": "15.6px", "fontWeight": "bold", "lineHeight": "normal",
            "fontFamily": "Inter, sans-serif", "color": "rgb(0, 0, 0)", "backgroundColor": "rgba(0, 0, 0, 0)",
            "borderColor": "rgb(1, 2, 3)", "opacity": "0.5", "borderRadius": "6px 6px", "borderWidth": "0px",
            "padding": "4px 8px", "margin": "0px", "gap": "normal",
        }))
        .unwrap();
        assert_eq!((fields.width.as_str(), fields.height.as_str()), ("120", "40"));
        assert!((fields.aspect_ratio - 3.01).abs() < 1e-9);
        assert_eq!(fields.font_size, "16");
        assert_eq!(fields.font_weight, "400");
        assert_eq!(fields.font_family, "inherit");
        assert_eq!(fields.radius, "6");
        assert_eq!(fields.gap, "0px");
        assert_eq!(fields.opacity, 0.5);
        assert_eq!(locked_side(300., 3., true), Some(100));
        assert_eq!(locked_side(0.2, 3., true), Some(1));
        assert_eq!(locked_side(10., 0., false), None);
    }

    #[test]
    fn page_loads_get_distinct_annotation_ids() {
        let mut first = IdSource::new();
        first.next("element");
        let a = first.next("annotation");
        let mut second = IdSource::new();
        second.next("element");
        assert_ne!(second.next("annotation"), a);
        assert!(a.starts_with("annotation_") && a.ends_with("_2"));
        assert_eq!(radix36(71), "1z");
    }

    #[test]
    fn enter_attaches_and_the_modifier_sends_when_allowed() {
        assert_eq!(submission("enter", false, false, false, true), Some(Submission::Attach));
        assert_eq!(submission("enter", true, false, false, true), Some(Submission::Send));
        assert_eq!(submission("enter", true, false, false, false), None);
        assert_eq!(submission("enter", false, true, false, true), None);
        assert_eq!(submission("enter", false, false, true, true), None);
        assert_eq!(submission("space", false, false, false, true), None);
    }

    #[test]
    fn stroke_bounds_pad_by_the_width_and_the_curve_matches_a_full_rescan() {
        let points: Vec<Point> = (0..230)
            .map(|i| Point {
                x: f64::from(i * 3 + (i * 7) % 11),
                y: f64::from(200 + (i * 13) % 29 - i),
            })
            .collect();
        let mut stroke = Stroke::start("s".into(), "#000".into(), points[0]);
        for point in &points[1..] {
            stroke.add(*point);
        }
        let xs = points.iter().map(|p| p.x);
        let ys = points.iter().map(|p| p.y);
        let (min_x, max_x) = (xs.clone().fold(f64::MAX, f64::min), xs.fold(f64::MIN, f64::max));
        let (min_y, max_y) = (ys.clone().fold(f64::MAX, f64::min), ys.fold(f64::MIN, f64::max));
        assert_eq!(
            stroke.bounds(),
            rect(min_x - 7., min_y - 7., max_x - min_x + 14., max_y - min_y + 14.)
        );
        let curve = stroke.curve();
        assert_eq!(curve.len(), points.len());
        assert_eq!(curve[0], Segment::Move(points[0]));
        assert_eq!(
            curve[1],
            Segment::Quad(points[1], Point { x: (points[1].x + points[2].x) / 2., y: (points[1].y + points[2].y) / 2. })
        );
        assert_eq!(curve.last(), Some(&Segment::Line(points[229])));
    }

    #[test]
    fn unions_pad_and_erase_takes_the_newest_element_first() {
        assert_eq!(
            union_rects(&[rect(10., 10., 10., 10.), rect(30., 5., 5., 5.)], 20.),
            Some(rect(-10., -15., 65., 55.))
        );
        assert_eq!(union_rects(&[], 0.), None);
        let mut marks = Marks::default();
        let selected = |handle: u64| Selected {
            id: format!("element_{handle}"),
            handle,
            label: "div".into(),
            visible: rect(0., 0., 100., 100.),
            rect: rect(0., 0., 100., 100.),
        };
        marks.toggle(selected(1), false);
        marks.toggle(selected(2), true);
        marks.regions.push(Region { id: "r".into(), rect: rect(200., 200., 10., 10.) });
        assert!(marks.erase_at(50., 50.));
        assert_eq!(marks.selected.len(), 1);
        assert_eq!(marks.selected[0].handle, 1);
        assert!(marks.erase_at(205., 205.));
        assert!(!marks.erase_at(500., 500.));
        marks.toggle(selected(3), false);
        assert_eq!(marks.selected.iter().map(|s| s.handle).collect::<Vec<_>>(), [3]);
        marks.toggle(selected(3), false);
        assert!(marks.is_empty());
    }

    #[test]
    fn the_crop_scales_to_device_pixels_and_drops_offscreen_targets() {
        let targets = [rect(10., 10., 50., 50.)];
        assert_eq!(crop((800, 600), Some(rect(-10., -10., 90., 90.)), 2., &targets), Some((0, 0, 160, 160)));
        assert_eq!(crop((800, 600), None, 2., &targets), Some((0, 0, 800, 600)));
        assert_eq!(crop((800, 600), Some(rect(500., 10., 20., 20.)), 2., &[rect(500., 10., 20., 20.)]), None);
        assert_eq!(crop((800, 600), Some(rect(0., -100., 20., 50.)), 1., &[rect(0., -100., 20., 50.)]), None);
    }

    #[test]
    fn the_compact_editor_goes_where_it_spills_least() {
        let viewport = (1000., 800.);
        assert_eq!(compact_editor_position(rect(100., 100., 50., 50.), (360., 50.), viewport), (158., 100.));
        assert_eq!(compact_editor_position(rect(800., 100., 150., 50.), (360., 50.), viewport), (432., 100.));
        assert_eq!(clamp_editor((-50., 900.), (360., 50.), viewport), (8., 742.));
    }

    #[test]
    fn labels_shorten_without_splitting_an_emoji_or_leaving_a_space() {
        let emoji = format!("{}😀 and make the button bigger", "a".repeat(46));
        assert_eq!(label(&emoji, ""), format!("{}…", "a".repeat(46)));
        let words = format!("{} make the button bigger", "a".repeat(46));
        assert_eq!(label(&words, ""), format!("{}…", "a".repeat(46)));
        assert_eq!(label("  fix   this ", "Page"), "fix this");
        assert_eq!(label("", " Page "), "Page");
        assert_eq!(label("", ""), "Preview annotation");
    }

    #[test]
    fn the_record_summarizes_targets_and_clamps_the_comment() {
        let mut marks = Marks::default();
        marks.selected.push(Selected {
            id: "el_1".into(),
            handle: 1,
            label: "button#pay".into(),
            visible: rect(1., 2., 3., 4.),
            rect: rect(1., 2., 3., 4.),
        });
        marks.regions.push(Region { id: "r1".into(), rect: rect(0., 0., 10., 10.) });
        let mut changes = Vec::new();
        record_style_change(&mut changes, "el_1", "color", " rgb(0, 0, 0) ", "#ff0000");
        record_style_change(&mut changes, "el_1", "color", "#ff0000", "#00ff00");
        record_style_change(&mut changes, "el_1", "gap", "", "8px");
        assert_eq!(changes.len(), 2);
        assert_eq!(changes[0].previous_value, "rgb(0, 0, 0)");
        let element = picked_element(
            &json!({"tagName": "BUTTON", "selector": "#pay", "htmlPreview": "<button>Pay</button>", "styles": "color: red;",
                "stack": [{"functionName": " PayButton ", "fileName": "src/Pay.tsx", "lineNumber": 12, "columnNumber": 4},
                    {"functionName": 3, "fileName": null, "lineNumber": "x"}]}),
            "http://localhost:5173/",
            "Shop",
            "2026-01-01T00:00:00.000Z",
        );
        let annotation = payload(
            "annotation_x_1",
            ("http://localhost:5173/", "Shop"),
            &"c".repeat(8_001),
            &marks,
            &[element],
            &changes,
            None,
            "2026-01-01T00:00:00.000Z",
        );
        let record = context_record(&annotation);
        assert_eq!(record["kind"], "preview-annotation");
        assert_eq!(record["contextId"], "preview-annotation_annotation_x_1");
        assert_eq!(record["targetSummary"], "1 selected element, 1 marked region");
        assert_eq!(record["regionCount"], 1);
        assert_eq!(record["elementIds"], json!(["el_1"]));
        assert_eq!(record["elements"][0]["tagName"], "button");
        assert!(record.get("strokeCount").is_none());
        let comment = record["comment"].as_str().unwrap();
        assert!(comment.ends_with("… truncated …"));
        assert_eq!(comment.encode_utf16().count(), 8_000);
        assert_eq!(annotation["elements"][0]["rect"], json!({"x": 1.0, "y": 2.0, "width": 3.0, "height": 4.0}));
        assert_eq!(annotation["elements"][0]["element"]["stack"][1], json!({"functionName": null, "fileName": null, "lineNumber": null, "columnNumber": null}));
        assert_eq!(record["elements"][0]["source"], json!({"functionName": "PayButton", "fileName": "src/Pay.tsx", "lineNumber": 12, "columnNumber": 4}));
        assert_eq!(annotation["styleChanges"][0]["selector"], "#pay");
        assert_eq!(record["styleChanges"], json!(["color: rgb(0, 0, 0) → #00ff00", "gap: (unset) → 8px"]));
        assert_eq!(record["styleChangeDetails"][1]["property"], "gap");
    }
}
