//! `DocumentPages`: HTML a document converter made (OpenDocument, rich text, EPUB) or a notebook
//! saved, cut down by `sanitizeDocumentHtml` to plain document tags and drawn as the web's page
//! stylesheet lays them out: 15px text at 1.65, one card 860px wide at most. Parsing happens off
//! the UI thread; a page draws its top-level blocks in a virtualized list.

use crate::i18n::t_jsx;
use super::{action, toolbar};
use crate::i18n::t_with;
use crate::theme;
use crate::ui::widgets::Typography;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use html5ever::tendril::TendrilSink;
use markup5ever_rcdom::{Handle, NodeData, RcDom};
use std::sync::Arc;

const BASE: f32 = 15.;
const LEADING: f32 = 1.65;
const PAGE_WIDTH: f32 = 860.;
/// Pictures decode at most this many pixels on a side.
const MAX_PICTURE: u32 = 2048;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Marks {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub code: bool,
    /// White space kept as written.
    pub pre: bool,
}

#[derive(Clone)]
pub struct Picture {
    pub image: Arc<RenderImage>,
    pub size: (f32, f32),
}

impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Picture({:?})", self.size)
    }
}

#[derive(Clone, Debug)]
pub enum Inline {
    Text(String, Marks),
    Break,
    Picture(Picture),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextKind {
    Plain,
    P,
    Heading(u8),
    Pre,
    Dt,
    Caption,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoxKind {
    Div,
    Quote,
    Figure,
    Dl,
    Dd,
}

#[derive(Clone, Debug)]
pub struct Cell {
    pub header: bool,
    pub span: usize,
    pub blocks: Vec<Block>,
}

#[derive(Clone, Debug)]
pub enum Block {
    Text(TextKind, Vec<Inline>),
    Box(BoxKind, Vec<Block>),
    /// Each item's marker and blocks.
    List(Vec<(String, Vec<Block>)>),
    Table {
        caption: Vec<Inline>,
        rows: Vec<Vec<Cell>>,
    },
    Rule,
}

/// A sanitized document: the body's blocks.
#[derive(Clone, Debug, Default)]
pub struct Document {
    pub blocks: Vec<Block>,
}

impl Document {
    /// The document's text, for tests and copying.
    pub fn text(&self) -> String {
        fn inline(items: &[Inline], out: &mut String) {
            for item in items {
                match item {
                    Inline::Text(text, _) => out.push_str(text),
                    Inline::Break => out.push('\n'),
                    Inline::Picture(_) => {}
                }
            }
        }
        fn blocks(list: &[Block], out: &mut String) {
            for block in list {
                match block {
                    Block::Text(_, items) => {
                        inline(items, out);
                        out.push('\n');
                    }
                    Block::Box(_, children) => blocks(children, out),
                    Block::List(items) => {
                        for (marker, children) in items {
                            out.push_str(marker);
                            out.push(' ');
                            blocks(children, out);
                        }
                    }
                    Block::Table { caption, rows } => {
                        inline(caption, out);
                        for row in rows {
                            for cell in row {
                                blocks(&cell.blocks, out);
                            }
                        }
                    }
                    Block::Rule => out.push_str("---\n"),
                }
            }
        }
        let mut out = String::new();
        blocks(&self.blocks, &mut out);
        out
    }
}

/// DOMPurify's `FORBID_CONTENTS`: elements dropped with everything inside them.
const DROPPED: &[&str] = &[
    "annotation-xml", "audio", "colgroup", "desc", "foreignobject", "head", "iframe", "math",
    "noembed", "noframes", "noscript", "plaintext", "script", "style", "svg", "template", "title",
    "video", "xmp", "select", "textarea", "button", "object", "embed",
];

fn is_block(tag: &str) -> bool {
    matches!(
        tag,
        "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "div" | "ul" | "ol" | "li" | "blockquote"
            | "pre" | "table" | "thead" | "tbody" | "tfoot" | "tr" | "th" | "td" | "caption"
            | "figure" | "figcaption" | "hr" | "dl" | "dt" | "dd" | "section" | "article"
            | "header" | "footer" | "main" | "nav" | "aside" | "body" | "html"
    )
}

fn attr(node: &Handle, name: &str) -> Option<String> {
    let NodeData::Element { attrs, .. } = &node.data else {
        return None;
    };
    attrs
        .borrow()
        .iter()
        .find(|a| &*a.name.local == name)
        .map(|a| a.value.to_string())
}

fn tag(node: &Handle) -> Option<String> {
    match &node.data {
        NodeData::Element { name, .. } => Some(name.local.to_string()),
        _ => None,
    }
}

/// The sanitizer's image rule: only base64 PNG, JPEG, GIF and WebP data URLs.
fn picture(src: &str) -> Option<Picture> {
    use base64::Engine;
    let lower = src.to_ascii_lowercase();
    let rest = ["png", "jpeg", "gif", "webp"]
        .iter()
        .find_map(|kind| lower.strip_prefix(&format!("data:image/{kind};base64,")))?;
    let payload: String = src[src.len() - rest.len()..]
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .collect();
    let bytes = base64::engine::general_purpose::STANDARD.decode(payload).ok()?;
    let (image, (width, height)) = crate::ui::media::store::decode(&bytes, MAX_PICTURE)?;
    Some(Picture {
        image,
        size: (width as f32, height as f32),
    })
}

struct Builder {
    /// `data-odf-whitespace` spans and `pre` keep their spaces.
    pre: usize,
}

impl Builder {
    fn inline(&mut self, node: &Handle, marks: Marks, out: &mut Vec<Inline>) {
        match &node.data {
            NodeData::Text { contents } => {
                let pre = marks.pre || self.pre > 0;
                out.push(Inline::Text(contents.borrow().to_string(), Marks { pre, ..marks }));
            }
            NodeData::Element { .. } => {
                let name = tag(node).unwrap_or_default();
                if DROPPED.contains(&name.as_str()) {
                    return;
                }
                let mut marks = marks;
                match name.as_str() {
                    "br" => return out.push(Inline::Break),
                    "img" => {
                        if let Some(picture) = attr(node, "src").as_deref().and_then(picture) {
                            out.push(Inline::Picture(picture));
                        }
                        return;
                    }
                    "strong" | "b" | "th" => marks.bold = true,
                    "em" | "i" => marks.italic = true,
                    "u" => marks.underline = true,
                    "s" => marks.strike = true,
                    "code" => marks.code = true,
                    _ => {}
                }
                let keeps = name == "span" && attr(node, "data-odf-whitespace").is_some();
                self.pre += usize::from(keeps);
                if is_block(&name) && !out.is_empty() {
                    out.push(Inline::Break);
                }
                for child in node.children.borrow().iter() {
                    self.inline(child, marks, out);
                }
                self.pre -= usize::from(keeps);
            }
            _ => {}
        }
    }

    fn blocks(&mut self, node: &Handle) -> Vec<Block> {
        let mut blocks = Vec::new();
        let mut pending: Vec<Inline> = Vec::new();
        let flush = |pending: &mut Vec<Inline>, blocks: &mut Vec<Block>| {
            let items = collapse(std::mem::take(pending));
            if !items.is_empty() {
                blocks.push(Block::Text(TextKind::Plain, items));
            }
        };
        for child in node.children.borrow().iter() {
            let name = tag(child);
            match name.as_deref() {
                Some(name) if DROPPED.contains(&name) => {}
                Some(name) if is_block(name) => {
                    flush(&mut pending, &mut blocks);
                    blocks.extend(self.block(child, name));
                }
                _ => self.inline(child, Marks::default(), &mut pending),
            }
        }
        flush(&mut pending, &mut blocks);
        blocks
    }

    fn text(&mut self, node: &Handle, marks: Marks) -> Vec<Inline> {
        let mut items = Vec::new();
        for child in node.children.borrow().iter() {
            self.inline(child, marks, &mut items);
        }
        collapse(items)
    }

    fn block(&mut self, node: &Handle, name: &str) -> Vec<Block> {
        let text_kind = match name {
            "p" => Some(TextKind::P),
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                Some(TextKind::Heading(name.as_bytes()[1] - b'0'))
            }
            "pre" => Some(TextKind::Pre),
            "dt" => Some(TextKind::Dt),
            "caption" | "figcaption" => Some(TextKind::Caption),
            _ => None,
        };
        if let Some(kind) = text_kind {
            let has_blocks = node
                .children
                .borrow()
                .iter()
                .any(|child| tag(child).is_some_and(|t| is_block(&t) && t != "br"));
            if has_blocks && kind != TextKind::Pre {
                return self.blocks(node);
            }
            let keeps = kind == TextKind::Pre || attr(node, "data-rtf-whitespace").is_some();
            self.pre += usize::from(keeps);
            let marks = Marks {
                bold: matches!(kind, TextKind::Heading(_)),
                code: kind == TextKind::Pre,
                ..Marks::default()
            };
            let items = self.text(node, marks);
            self.pre -= usize::from(keeps);
            return vec![Block::Text(kind, items)];
        }
        match name {
            "hr" => vec![Block::Rule],
            "ul" | "ol" => vec![self.list(node, name == "ol")],
            "blockquote" => vec![Block::Box(BoxKind::Quote, self.blocks(node))],
            "figure" => vec![Block::Box(BoxKind::Figure, self.blocks(node))],
            "dl" => vec![Block::Box(BoxKind::Dl, self.blocks(node))],
            "dd" => vec![Block::Box(BoxKind::Dd, self.blocks(node))],
            "table" => vec![self.table(node)],
            "li" => vec![Block::List(vec![("•".into(), self.blocks(node))])],
            "thead" | "tbody" | "tfoot" | "tr" | "td" | "th" => self.blocks(node),
            _ => {
                let children = self.blocks(node);
                if children.is_empty() {
                    Vec::new()
                } else {
                    vec![Block::Box(BoxKind::Div, children)]
                }
            }
        }
    }

    fn list(&mut self, node: &Handle, ordered: bool) -> Block {
        let kind = attr(node, "type").unwrap_or_else(|| "1".into());
        let mut number: i64 = attr(node, "start").and_then(|s| s.trim().parse().ok()).unwrap_or(1);
        let mut items = Vec::new();
        for child in node.children.borrow().iter() {
            if tag(child).as_deref() != Some("li") {
                continue;
            }
            if let Some(value) = attr(child, "value").and_then(|v| v.trim().parse().ok()) {
                number = value;
            }
            let marker = if ordered {
                format!("{}.", ordinal(number, &kind))
            } else {
                "•".into()
            };
            number += 1;
            items.push((marker, self.blocks(child)));
        }
        Block::List(items)
    }

    fn table(&mut self, node: &Handle) -> Block {
        let mut caption = Vec::new();
        let mut rows = Vec::new();
        let mut stack: Vec<Handle> = node.children.borrow().iter().cloned().collect();
        stack.reverse();
        while let Some(child) = stack.pop() {
            match tag(&child).as_deref() {
                Some("caption") => caption = self.text(&child, Marks::default()),
                Some("thead" | "tbody" | "tfoot") => {
                    let mut inner: Vec<Handle> = child.children.borrow().iter().cloned().collect();
                    inner.reverse();
                    stack.extend(inner);
                }
                Some("tr") => {
                    let cells = child
                        .children
                        .borrow()
                        .iter()
                        .filter_map(|cell| {
                            let name = tag(cell)?;
                            (name == "td" || name == "th").then(|| Cell {
                                header: name == "th",
                                span: attr(cell, "colspan")
                                    .and_then(|s| s.trim().parse().ok())
                                    .unwrap_or(1usize)
                                    .clamp(1, 1000),
                                blocks: if name == "th" {
                                    let items = self.text(cell, Marks { bold: true, ..Marks::default() });
                                    if items.is_empty() { Vec::new() } else { vec![Block::Text(TextKind::Plain, items)] }
                                } else {
                                    self.blocks(cell)
                                },
                            })
                        })
                        .collect::<Vec<_>>();
                    rows.push(cells);
                }
                _ => {}
            }
        }
        Block::Table { caption, rows }
    }
}

/// HTML's white space: runs collapse to one space, trimmed at the block's ends and around
/// breaks; `pre` and the converters' whitespace spans keep theirs (marked by the caller).
fn collapse(items: Vec<Inline>) -> Vec<Inline> {
    let mut out: Vec<Inline> = Vec::new();
    let mut last_space = true;
    for item in items {
        match item {
            Inline::Text(text, marks) if marks.pre => {
                last_space = text.ends_with([' ', '\n']);
                out.push(Inline::Text(text, marks));
            }
            Inline::Text(text, marks) => {
                let mut collapsed = String::with_capacity(text.len());
                for c in text.chars() {
                    if matches!(c, ' ' | '\t' | '\n' | '\r' | '\u{c}') {
                        if !last_space {
                            collapsed.push(' ');
                            last_space = true;
                        }
                    } else {
                        collapsed.push(c);
                        last_space = false;
                    }
                }
                if !collapsed.is_empty() {
                    out.push(Inline::Text(collapsed, marks));
                }
            }
            Inline::Break => {
                trim_end(&mut out);
                out.push(Inline::Break);
                last_space = true;
            }
            picture => {
                out.push(picture);
                last_space = false;
            }
        }
    }
    trim_end(&mut out);
    out
}

fn trim_end(items: &mut Vec<Inline>) {
    if let Some(Inline::Text(text, marks)) = items.last_mut()
        && !marks.pre
    {
        let trimmed = text.trim_end_matches(' ').len();
        text.truncate(trimmed);
        if text.is_empty() {
            items.pop();
        }
    }
}

/// `<ol type>`: decimal, letters or roman numerals.
fn ordinal(number: i64, kind: &str) -> String {
    let letters = |n: i64, upper: bool| {
        let mut n = n.max(1) as u64;
        let mut out = Vec::new();
        while n > 0 {
            n -= 1;
            out.push(b'a' + (n % 26) as u8);
            n /= 26;
        }
        out.reverse();
        let text = String::from_utf8(out).unwrap_or_default();
        if upper { text.to_uppercase() } else { text }
    };
    let roman = |n: i64, upper: bool| {
        if !(1..4000).contains(&n) {
            return n.to_string();
        }
        let table = [
            (1000, "m"), (900, "cm"), (500, "d"), (400, "cd"), (100, "c"), (90, "xc"),
            (50, "l"), (40, "xl"), (10, "x"), (9, "ix"), (5, "v"), (4, "iv"), (1, "i"),
        ];
        let mut n = n;
        let mut out = String::new();
        for (value, digits) in table {
            while n >= value {
                out.push_str(digits);
                n -= value;
            }
        }
        if upper { out.to_uppercase() } else { out }
    };
    match kind {
        "a" => letters(number, false),
        "A" => letters(number, true),
        "i" => roman(number, false),
        "I" => roman(number, true),
        _ => number.to_string(),
    }
}

/// `sanitizeDocumentHtml` and the page's layout rules, as blocks. Run it off the UI thread.
pub fn parse(html: &str) -> Document {
    let dom = html5ever::parse_document(RcDom::default(), Default::default()).one(html);
    let mut builder = Builder { pre: 0 };
    let body = find_body(&dom.document).unwrap_or_else(|| dom.document.clone());
    Document {
        blocks: builder.blocks(&body),
    }
}

fn find_body(node: &Handle) -> Option<Handle> {
    if tag(node).as_deref() == Some("body") {
        return Some(node.clone());
    }
    node.children.borrow().iter().find_map(find_body)
}

/// The colors and size a page draws with (`documentColors`).
#[derive(Clone)]
pub struct Look {
    pub zoom: f32,
    pub background: Hsla,
    pub foreground: Hsla,
    pub card: Hsla,
    pub border: Hsla,
    pub sans: SharedString,
    pub mono: SharedString,
}

impl Look {
    pub fn new(zoom: f32, cx: &App) -> Self {
        let theme = cx.theme();
        Self {
            zoom,
            background: theme.background,
            foreground: theme.foreground,
            card: theme::extra(cx).card,
            border: theme.border,
            sans: theme.font_family.clone(),
            mono: theme.mono_font_family.clone(),
        }
    }

    fn size(&self) -> f32 {
        BASE * self.zoom
    }
}

/// A block's own top and bottom margins, in pixels, as the browser's sheet sets them.
fn margins(block: &Block, look: &Look, nested: bool) -> (f32, f32) {
    let em = look.size();
    let both = |m: f32| (m, m);
    match block {
        Block::Text(TextKind::P | TextKind::Pre, _) => both(em),
        Block::Text(TextKind::Heading(level), _) => {
            let (scale, margin) = heading(*level);
            both(em * scale * margin)
        }
        Block::Box(BoxKind::Quote | BoxKind::Figure | BoxKind::Dl, _) => both(em),
        Block::List(_) if !nested => both(em),
        Block::Rule => both(em * 0.5),
        _ => (0., 0.),
    }
}

fn heading(level: u8) -> (f32, f32) {
    match level {
        1 => (2., 0.67),
        2 => (1.5, 0.83),
        3 => (1.17, 1.),
        4 => (1., 1.33),
        5 => (0.83, 1.67),
        _ => (0.67, 2.33),
    }
}

/// Margins collapse through a box without padding: its first and last children's join its own.
fn outer(block: &Block, look: &Look, nested: bool) -> (f32, f32) {
    let (top, bottom) = margins(block, look, nested);
    let children = match block {
        Block::Box(BoxKind::Div | BoxKind::Dd, children) => children.as_slice(),
        _ => return (top, bottom),
    };
    let first = children.first().map_or(0., |b| outer(b, look, nested).0);
    let last = children.last().map_or(0., |b| outer(b, look, nested).1);
    (top.max(first), bottom.max(last))
}

fn runs(items: &[Inline], look: &Look, kind: TextKind) -> Vec<Vec<Inline>> {
    let mut segments: Vec<Vec<Inline>> = vec![Vec::new()];
    for item in items {
        match item {
            Inline::Picture(_) => {
                segments.push(vec![item.clone()]);
                segments.push(Vec::new());
            }
            other => {
                if let Some(last) = segments.last_mut() {
                    last.push(other.clone());
                }
            }
        }
    }
    let _ = (look, kind);
    segments.retain(|segment| !segment.is_empty());
    segments
}

fn styled(items: &[Inline], look: &Look) -> StyledText {
    let mut text = String::new();
    let mut text_runs = Vec::new();
    for item in items {
        let (piece, marks) = match item {
            Inline::Text(piece, marks) => (piece.as_str(), *marks),
            Inline::Break => ("\n", Marks::default()),
            Inline::Picture(_) => continue,
        };
        text.push_str(piece);
        text_runs.push(TextRun {
            len: piece.len(),
            font: Font {
                family: if marks.code { look.mono.clone() } else { look.sans.clone() },
                weight: if marks.bold { FontWeight::BOLD } else { FontWeight::NORMAL },
                style: if marks.italic { FontStyle::Italic } else { FontStyle::Normal },
                ..Font::default()
            },
            color: look.foreground,
            background_color: None,
            underline: marks.underline.then_some(UnderlineStyle {
                thickness: px(1.),
                color: Some(look.foreground),
                wavy: false,
            }),
            strikethrough: marks.strike.then_some(StrikethroughStyle {
                thickness: px(1.),
                color: Some(look.foreground),
            }),
        });
    }
    StyledText::new(text).with_runs(text_runs)
}

fn picture_element(picture: &Picture) -> AnyElement {
    let (width, height) = picture.size;
    div()
        .w(px(width))
        .max_w_full()
        .map(|mut d| {
            d.style().aspect_ratio = Some(width.max(1.) / height.max(1.));
            d
        })
        .child(img(picture.image.clone()).size_full())
        .into_any_element()
}

fn text_block(kind: TextKind, items: &[Inline], look: &Look) -> AnyElement {
    let em = look.size();
    let (size, leading) = match kind {
        TextKind::Heading(level) => {
            let size = em * heading(level).0;
            (size, if level <= 3 { 1.25 } else { LEADING })
        }
        _ => (em, LEADING),
    };
    let segments = runs(items, look, kind);
    v_flex()
        .w_full()
        .min_w_0()
        .text_size(px(size))
        .line_height(px((size * leading).round()))
        .when(kind == TextKind::Caption, |d| d.items_center().text_center())
        .children(segments.iter().map(|segment| match segment.as_slice() {
            [Inline::Picture(picture)] => picture_element(picture),
            _ => div().w_full().child(styled(segment, look)).into_any_element(),
        }))
        .into_any_element()
}

/// Blocks stacked with collapsed margins; the first's top and the last's bottom are the
/// caller's.
fn stack(blocks: &[Block], look: &Look, nested: bool) -> Div {
    let mut column = v_flex().w_full().min_w_0();
    let mut previous: Option<f32> = None;
    for block in blocks {
        let (top, bottom) = outer(block, look, nested);
        if let Some(previous) = previous {
            column = column.child(div().h(px(previous.max(top))).flex_none());
        }
        column = column.child(render_block(block, look, nested));
        previous = Some(bottom);
    }
    column
}

pub fn render_block(block: &Block, look: &Look, nested: bool) -> AnyElement {
    let em = look.size();
    match block {
        Block::Text(kind, items) => text_block(*kind, items, look),
        Block::Rule => div()
            .w_full()
            .h(px(2.))
            .border_t_1()
            .border_b_1()
            .border_color(look.border)
            .into_any_element(),
        Block::Box(kind, children) => {
            let inner = stack(children, look, nested);
            match kind {
                BoxKind::Quote | BoxKind::Figure => div().px(px(40.)).child(inner).into_any_element(),
                BoxKind::Dd => div().pl(px(40.)).child(inner).into_any_element(),
                BoxKind::Div | BoxKind::Dl => inner.into_any_element(),
            }
        }
        Block::List(items) => v_flex()
            .w_full()
            .pl(px(40.))
            .text_size(px(em))
            .line_height(px((em * LEADING).round()))
            .children(items.iter().map(|(marker, children)| {
                div()
                    .relative()
                    .w_full()
                    .min_h(px((em * LEADING).round()))
                    .child(
                        div()
                            .absolute()
                            .right_full()
                            .top_0()
                            .pr(px(6.))
                            .whitespace_nowrap()
                            .text_color(look.foreground)
                            .child(marker.clone()),
                    )
                    .child(stack(children, look, true))
            }))
            .into_any_element(),
        Block::Table { caption, rows } => {
            let columns = rows
                .iter()
                .map(|row| row.iter().map(|cell| cell.span).sum::<usize>())
                .max()
                .unwrap_or(0)
                .max(1);
            v_flex()
                .w_full()
                .when(!caption.is_empty(), |d| d.child(text_block(TextKind::Caption, caption, look)))
                .child(
                    v_flex()
                        .w_full()
                        .border_l_1()
                        .border_t_1()
                        .border_color(look.border)
                        .children(rows.iter().enumerate().map(|(index, row)| {
                            let used: usize = row.iter().map(|cell| cell.span).sum();
                            h_flex()
                                .w_full()
                                .items_stretch()
                                .when(index % 2 == 1, |d| d.bg(look.background))
                                .children(row.iter().map(|cell| {
                                    div()
                                        .flex_grow(1.)
                                        .flex_basis(relative(cell.span as f32 / columns as f32))
                                        .min_w_0()
                                        .px(px(12.))
                                        .py(px(6.))
                                        .border_r_1()
                                        .border_b_1()
                                        .border_color(look.border)
                                        .when(cell.header, |d| d.bg(look.background))
                                        .text_size(px(em))
                                        .line_height(px((em * LEADING).round()))
                                        .child(stack(&cell.blocks, look, true))
                                }))
                                .when(used < columns, |d| {
                                    d.child(
                                        div()
                                            .flex_grow(1.)
                                            .flex_basis(relative((columns - used) as f32 / columns as f32)),
                                    )
                                })
                        })),
                )
                .into_any_element()
        }
    }
}

/// A notebook's saved output (`DocumentPages` with `output`): the body at its own height, 16px
/// in, on the card.
pub fn output(document: &Document, look: &Look) -> AnyElement {
    div()
        .w_full()
        .p(px(16.))
        .bg(look.card)
        .text_color(look.foreground)
        .font_family(look.sans.clone())
        .text_size(px(look.size()))
        .line_height(px((look.size() * LEADING).round()))
        .when_some(document.blocks.first(), |d, first| {
            d.child(div().h(px(outer(first, look, false).0)))
        })
        .child(stack(&document.blocks, look, false))
        .when_some(document.blocks.last(), |d, last| {
            d.child(div().h(px(outer(last, look, false).1)))
        })
        .into_any_element()
}

/// A document's pages: the reading size bar, then the card with the body's blocks, which draw
/// only while in view.
/// What the reading bar says about the document, built while rendering.
pub type Details = Box<dyn Fn() -> String>;

pub struct PagesView {
    document: Arc<Document>,
    details: Details,
    zoom: f32,
    list: ListState,
}

impl PagesView {
    pub fn new(document: Arc<Document>, details: Details) -> Self {
        let count = document.blocks.len();
        Self {
            document,
            details,
            zoom: 1.,
            list: ListState::new(count, ListAlignment::Top, px(1000.)),
        }
    }

    /// Another page in the same frame, at the same reading size.
    pub fn set_details(&mut self, details: Details, cx: &mut Context<Self>) {
        self.details = details;
        cx.notify();
    }

    pub fn set_document(&mut self, document: Arc<Document>, cx: &mut Context<Self>) {
        self.list.reset(document.blocks.len());
        self.document = document;
        cx.notify();
    }

    fn set_zoom(&mut self, zoom: f32, cx: &mut Context<Self>) {
        self.zoom = zoom;
        self.list.remeasure();
        cx.notify();
    }
}

impl Render for PagesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::new(self.zoom, cx);
        let zoom = self.zoom;
        let bar = toolbar(cx)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_color(cx.theme().muted_foreground)
                    .child((self.details)()),
            )
            .child(
                action("pages-smaller", Lucide::Minus, "Decrease reading size", None, zoom > 0.5, cx)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if zoom > 0.5 {
                            this.set_zoom((zoom - 0.25).max(0.5), cx);
                        }
                    })),
            )
            .child(
                div()
                    .min_w(px(40.))
                    .text_center()
                    .child(format!("{}%", (zoom * 100.).round())),
            )
            .child(
                action("pages-larger", Lucide::Plus, "Increase reading size", None, zoom < 2., cx)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if zoom < 2. {
                            this.set_zoom((zoom + 0.25).min(2.), cx);
                        }
                    })),
            )
            .child(
                action("pages-reset", Lucide::RotateCcw, "Reset reading size", None, zoom != 1., cx)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if zoom != 1. {
                            this.set_zoom(1., cx);
                        }
                    })),
            );
        let document = self.document.clone();
        let count = document.blocks.len();
        let width = PAGE_WIDTH * zoom;
        let look_card = look.card;
        let body = list(self.list.clone(), move |index, _, _| {
            let block = &document.blocks[index];
            let (top, _) = outer(block, &look, false);
            let gap = if index == 0 {
                32. + top
            } else {
                let (_, previous) = outer(&document.blocks[index - 1], &look, false);
                previous.max(top)
            };
            let last = index + 1 == count;
            let bottom = if last { 32. + outer(block, &look, false).1 } else { 0. };
            div()
                .w_full()
                .px(px(20.))
                .when(index == 0, |d| d.pt(px(20.)))
                .when(last, |d| d.pb(px(20.)))
                .child(
                    div()
                        .mx_auto()
                        .w_full()
                        .max_w(px(width))
                        .bg(look.card)
                        .px(px(32.))
                        .pt(px(gap))
                        .pb(px(bottom))
                        .font_family(look.sans.clone())
                        .text_color(look.foreground)
                        .text_size(px(look.size()))
                        .line_height(px((look.size() * LEADING).round()))
                        .child(render_block(block, &look, false)),
                )
                .into_any_element()
        })
        .flex_1()
        .min_h_0()
        .size_full();
        // `min-height: calc(100vh - 40px)`: the card reaches the pane's foot under a short page.
        let card = div()
            .absolute()
            .top(px(20.))
            .bottom(px(20.))
            .left_0()
            .right_0()
            .px(px(20.))
            .child(div().mx_auto().w_full().max_w(px(width)).h_full().bg(look_card));
        v_flex()
            .flex_1()
            .min_h_0()
            .size_full()
            .child(bar)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .bg(cx.theme().background)
                    .tw_sm()
                    .child(card)
                    .child(body)
                    .child(crate::ui::widgets::scrollbar("pages-scrollbar", &self.list, cx)),
            )
    }
}

/// A converted document of several pages (`OfficeViewer`'s `document` result): page navigation,
/// the conversion notice, and the page in `DocumentPages`.
pub struct DocumentPagesView {
    pages: Vec<Arc<Document>>,
    slides: bool,
    page: usize,
    view: Entity<PagesView>,
}

impl DocumentPagesView {
    /// `details` follows the page count, as `documentDetails` with the file's size.
    pub fn new(pages: Vec<Arc<Document>>, slides: bool, size: Option<u64>, cx: &mut Context<Self>) -> Self {
        let count = pages.len().to_string();
        let details: Details = Box::new(move || {
            let source = if slides {
                "{count, plural, one {{count} slide} other {{count} slides}}"
            } else {
                "{count, plural, one {{count} page} other {{count} pages}}"
            };
            let size = size.map_or(String::new(), |bytes| {
                format!(" · {}", crate::model::file_preview::format_size(bytes))
            });
            format!("{}{size}", t_with(source, &[("count", &count)]))
        });
        let first = pages.first().cloned().unwrap_or_default();
        let view = cx.new(|_| PagesView::new(first, details));
        Self {
            pages,
            slides,
            page: 0,
            view,
        }
    }

    fn select(&mut self, page: usize, cx: &mut Context<Self>) {
        let Some(document) = self.pages.get(page).cloned() else {
            return;
        };
        self.page = page;
        self.view.update(cx, |view, cx| view.set_document(document, cx));
        cx.notify();
    }
}

impl Render for DocumentPagesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.pages.len();
        let page = self.page;
        let args = [("page", (page + 1).to_string()), ("count", count.to_string())];
        let args = args.each_ref().map(|(name, value)| (*name, value.as_str()));
        let (previous, next, label) = if self.slides {
            ("Previous slide", "Next slide", t_with("Slide {page} of {count}", &args))
        } else {
            ("Previous page", "Next page", t_with("Page {page} of {count}", &args))
        };
        v_flex()
            .flex_1()
            .min_h_0()
            .size_full()
            .when(count > 0, |d| {
                d.child(
                    h_flex()
                        .h(px(40.))
                        .flex_none()
                        .gap_2()
                        .border_b_1()
                        .border_color(cx.theme().border.opacity(0.6))
                        .px_3()
                        .tw_xs()
                        .child(
                            action("document-previous", Lucide::ChevronLeft, previous, None, page > 0, cx)
                                .when(page > 0, |d| {
                                    d.on_click(cx.listener(move |this, _, _, cx| this.select(page - 1, cx)))
                                }),
                        )
                        .child(div().flex_1().text_center().child(label))
                        .child(
                            action("document-next", Lucide::ChevronRight, next, None, page + 1 < count, cx)
                                .when(page + 1 < count, |d| {
                                    d.on_click(cx.listener(move |this, _, _, cx| this.select(page + 1, cx)))
                                }),
                        ),
                )
            })
            .child(super::notice(
                t_jsx("Text and images. Layout and embedded objects may differ from the original."),
                cx,
            ))
            .child(self.view.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::{Block, Inline, TextKind, ordinal, parse};

    #[test]
    fn markup_is_cut_to_document_tags() {
        let document = parse(
            "<h1>Title</h1><script>alert(1)</script><p>Some <b>bold</b>   and\n<i>it</i>.<br>Next</p>\
             <ul><li>One</li><li>Two</li></ul><style>p{}</style><custom>kept text</custom>\
             <img src=\"https://example.com/x.png\">",
        );
        let text = document.text();
        assert!(text.contains("Title\n"));
        assert!(!text.contains("alert"));
        assert!(text.contains("Some bold and it.\nNext"));
        assert!(text.contains("• One"));
        assert!(text.contains("kept text"));
        assert!(matches!(document.blocks[0], Block::Text(TextKind::Heading(1), _)));
        let Block::Text(_, items) = &document.blocks[1] else { panic!() };
        assert!(matches!(&items[1], Inline::Text(t, m) if t == "bold" && m.bold));
    }

    #[test]
    fn tables_and_ordered_lists_keep_their_shape() {
        let document = parse(
            "<table><thead><tr><th>A</th><th>B</th></tr></thead><tbody><tr><td colspan=\"2\">wide</td></tr></tbody></table>\
             <ol start=\"3\" type=\"i\"><li>x</li><li value=\"9\">y</li></ol><pre>  keep\n  this</pre>",
        );
        let Block::Table { rows, .. } = &document.blocks[0] else { panic!() };
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1][0].span, 2);
        let Block::List(items) = &document.blocks[1] else { panic!() };
        assert_eq!(items[0].0, "iii.");
        assert_eq!(items[1].0, "ix.");
        assert_eq!(ordinal(28, "A"), "AB");
        assert!(document.text().contains("  keep\n  this"));
    }
}
