//! Markdown source to render blocks. markdown-rs is the Rust port of micromark, which remark (and
//! so the web's `ChatMarkdown`) parses with, so both read the same GFM the same way.

use super::links::{self, Citation};
use super::math::{self, Formula};
use crate::model::prompt;
use crate::ui::composer::chip::ChipIcon;
use gpui_kit::SharedString;
use markdown::mdast::{self, AlignKind, Node};
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use unicode_linebreak::{BreakOpportunity, linebreaks};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Marks {
    pub strong: bool,
    pub emphasis: bool,
    pub strike: bool,
    pub code: bool,
    pub link: Option<u16>,
    /// A context chip's icon placeholder and label, by its index in `Inline::chips`.
    pub chip: Option<u16>,
    /// A formula's copy text (`\(…\)`), drawn as its SVG, by its index in `Inline::math`.
    pub math: Option<u16>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Span {
    pub range: Range<usize>,
    pub marks: Marks,
}

/// One run of inline content flattened to text with styled spans; spans cover the text in order.
/// Cheap to clone, as every frame hands it to the element that draws it.
#[derive(Clone, Debug, Default)]
pub struct Inline {
    pub text: SharedString,
    pub spans: Rc<[Span]>,
    pub links: Rc<[SharedString]>,
    /// UAX #14 line break opportunities: `(offset, mandatory)`, the last at `text.len()`.
    pub breaks: Rc<[(usize, bool)]>,
    /// Inline context chips: each is `CHIP_ICON` then its label, which never breaks.
    pub chips: Rc<[Chip]>,
    /// Inline formulas, each one box over its copy text.
    pub math: Rc<[MathAtom]>,
}

/// An inline formula: its text range in `Inline::text`.
#[derive(Clone, Debug, PartialEq)]
pub struct MathAtom {
    pub formula: Rc<Formula>,
    pub at: Range<usize>,
}

/// The character a chip's icon stands on in `Inline::text`.
pub const CHIP_ICON: char = '\u{fffc}';

/// A context chip in a user message (`FileTagChip`, `SkillChipPopover`, `ThreadContextChip`,
/// `ModelMentionChip`): `at` is its `CHIP_ICON`.
#[derive(Clone, Debug, PartialEq)]
pub struct Chip {
    pub icon: ChipIcon,
    pub at: usize,
}

/// What a user message's chips resolve against: the provider's skills and models, and the
/// context records the message carries.
#[derive(Clone, Debug, Default, Hash, PartialEq)]
pub struct UserChips {
    /// Skills the provider offers users: name and label.
    pub skills: Vec<(String, String)>,
    /// Models by `(instance, slug)`, with their label and driver.
    pub models: Vec<((String, String), String, String)>,
    /// Thread records by context id: the thread's title and its project's.
    pub threads: Vec<(String, String, Option<String>)>,
    /// Response records by context id: the response's opening.
    pub responses: Vec<(String, String)>,
    /// Response records by context id: the citation that finds the response, as JSON.
    pub response_citations: Vec<(String, String)>,
}

impl Inline {
    pub fn plain(text: impl Into<SharedString>) -> Self {
        let text: SharedString = text.into();
        Self {
            spans: vec![Span {
                range: 0..text.len(),
                marks: Marks::default(),
            }]
            .into(),
            breaks: break_opportunities(&text).into(),
            text,
            links: Rc::default(),
            chips: Rc::default(),
            math: Rc::default(),
        }
    }
}

pub fn break_opportunities(text: &str) -> Vec<(usize, bool)> {
    linebreaks(text)
        .map(|(offset, kind)| (offset, kind == BreakOpportunity::Mandatory))
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Start,
    Center,
    End,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Alert {
    Note,
    Tip,
    Important,
    Warning,
    Caution,
}

#[derive(Debug)]
pub struct Code {
    /// Index among the document's code blocks, which keys its wrap toggle.
    pub index: usize,
    /// The fence was closed: a streaming reply's last fence may still grow.
    pub closed: bool,
    /// The fence's language as written (`extractFenceLanguage`): `text` when there is none.
    pub lang: SharedString,
    pub title: Option<SharedString>,
    /// What is shown: tabs expanded to the web's 4-column stops.
    pub display: Inline,
    /// What the copy button copies.
    pub raw: SharedString,
}

/// An image (or a video or audio file, by its extension) the markdown shows
/// (`ChatMarkdownMedia`): `![alt](src)` or `<img>`.
#[derive(Debug)]
pub struct Media {
    /// Index among the document's media, which orders its gallery.
    pub index: usize,
    pub alt: SharedString,
    pub src: SharedString,
    /// The `<img>`'s `width` and `height`.
    pub width: Option<f32>,
    pub height: Option<f32>,
    /// Alone in its paragraph (`dataStandalone`): it holds a frame while it loads.
    pub standalone: bool,
}

/// `<details>` (`MarkdownDetails`).
#[derive(Debug)]
pub struct Details {
    /// Index among the document's details, which keys its open state.
    pub index: usize,
    pub summary: Inline,
    pub open: bool,
    pub blocks: Vec<Block>,
}

#[derive(Debug)]
pub struct Table {
    pub index: usize,
    pub align: Vec<Align>,
    /// The header row first; every row has `align.len()` cells.
    pub rows: Vec<Vec<Inline>>,
    pub source: SharedString,
}

#[derive(Debug)]
pub struct List {
    pub ordered: bool,
    pub start: u32,
    pub items: Vec<Item>,
}

#[derive(Debug)]
pub struct Item {
    pub checked: Option<bool>,
    /// A task item's `[ ]` in the source, which ticking it rewrites.
    pub marker: Option<usize>,
    pub blocks: Vec<Block>,
}

#[derive(Debug)]
pub enum Block {
    Paragraph(Inline),
    /// A tight list item's paragraph: its text with no `<p>` around it.
    Plain(Inline),
    Heading(u8, Inline),
    Quote(Vec<Block>),
    Alert(Alert, Vec<Block>),
    List(List),
    Code(Code),
    Table(Table),
    Rule,
    /// GFM footnote definitions, gathered at the end like the web's `section[data-footnotes]`.
    Footnotes(List),
    /// The response a user message replies to (`ResponseReplyCard`): its opening, and the
    /// citation that finds it.
    Reply(SharedString, Option<Rc<Citation>>),
    /// A passage quoted from a response (`AssistantCitationEmbed`).
    Citation(Rc<Citation>),
    Media(Media),
    Details(Details),
    /// Display math on a line of its own (`chat-markdown-math-display`).
    Math(Rc<Formula>),
    /// A paragraph that holds display math between its lines of text.
    Group(Vec<Block>),
}

#[derive(Debug, Default)]
pub struct Document {
    pub blocks: Vec<Block>,
    /// A user message: `.user-message-markdown` numbers every ordered list in decimal.
    pub user: bool,
}

pub fn parse(source: &str) -> Document {
    parse_with(source, None, math::enabled())
}

/// `UserMessageBody`'s markdown: single line breaks kept (`lineBreaks`), a single `~` left as
/// text, and the references the composer sent drawn as chips.
pub fn parse_user(source: &str, chips: &UserChips) -> Document {
    parse_with(source, Some(chips), math::enabled())
}

fn parse_with(source: &str, user: Option<&UserChips>, math: bool) -> Document {
    let mut options = markdown::ParseOptions::gfm();
    if user.is_some() {
        options.gfm_strikethrough_single_tilde = false;
    }
    // Words finds the formulas; markdown-rs reads the rest with each one masked.
    let formulas = if math {
        math::formulas(source, user.is_some())
    } else {
        Vec::new()
    };
    let masked = (!formulas.is_empty()).then(|| math::mask(source, &formulas));
    let Ok(root) = markdown::to_mdast(masked.as_deref().unwrap_or(source), &options) else {
        return Document {
            blocks: vec![Block::Paragraph(Inline::plain(source.to_owned()))],
            user: user.is_some(),
        };
    };
    let mut defs = HashMap::new();
    collect_definitions(&root, &mut defs);
    let mut cx = Cx {
        source,
        defs,
        footnotes: Vec::new(),
        footnote_numbers: HashMap::new(),
        code_blocks: 0,
        tables: 0,
        media: 0,
        details: 0,
        user,
        formulas,
    };
    let mut blocks = cx.blocks(root.children().map(Vec::as_slice).unwrap_or_default());
    if !cx.footnotes.is_empty() {
        let mut numbered = std::mem::take(&mut cx.footnotes);
        numbered.sort_by_key(|(id, _)| cx.footnote_numbers.get(id).copied().unwrap_or(u32::MAX));
        blocks.push(Block::Footnotes(List {
            ordered: true,
            start: 1,
            items: numbered
                .into_iter()
                .map(|(_, blocks)| Item {
                    checked: None,
                    marker: None,
                    blocks,
                })
                .collect(),
        }));
    }
    Document {
        blocks,
        user: user.is_some(),
    }
}

fn collect_definitions(node: &Node, defs: &mut HashMap<String, String>) {
    if let Node::Definition(def) = node {
        defs.entry(def.identifier.clone())
            .or_insert_with(|| def.url.clone());
    }
    for child in node.children().into_iter().flatten() {
        collect_definitions(child, defs);
    }
}

struct Cx<'a> {
    source: &'a str,
    defs: HashMap<String, String>,
    footnotes: Vec<(String, Vec<Block>)>,
    footnote_numbers: HashMap<String, u32>,
    code_blocks: usize,
    tables: usize,
    media: usize,
    details: usize,
    user: Option<&'a UserChips>,
    /// What Words typeset, by the mark that stands for each in the masked text.
    formulas: Vec<Rc<Formula>>,
}

/// A paragraph's children cut around its display formulas.
enum Part {
    Nodes(Vec<Node>),
    Display(Rc<Formula>),
}

impl Cx<'_> {
    fn blocks(&mut self, nodes: &[Node]) -> Vec<Block> {
        let mut blocks = Vec::new();
        let mut index = 0;
        while index < nodes.len() {
            let node = &nodes[index];
            index += 1;
            match node {
                Node::Paragraph(p) => blocks.extend(self.paragraph(&p.children)),
                Node::Heading(h) => blocks.push(Block::Heading(h.depth, self.inline(&h.children))),
                Node::ThematicBreak(_) => blocks.push(Block::Rule),
                Node::Blockquote(q) => blocks.push(self.quote(q)),
                Node::List(list) => blocks.push(Block::List(self.list(list))),
                Node::Code(code) => blocks.push(Block::Code(self.code(code))),
                Node::Math(math) => blocks.push(Block::Code(self.code(&mdast::Code {
                    value: math.value.clone(),
                    position: None,
                    lang: Some("math".into()),
                    meta: None,
                }))),
                Node::Table(table) => blocks.push(Block::Table(self.table(table))),
                Node::Html(html) if opens_details(&html.value) => {
                    let (block, used) = self.details(&html.value, &nodes[index..]);
                    index += used;
                    blocks.push(block);
                }
                Node::Html(html) => blocks.extend(self.html_block(&html.value)),
                Node::FootnoteDefinition(def) => {
                    let children = self.blocks(&def.children);
                    self.footnotes.push((def.identifier.clone(), children));
                }
                Node::Definition(_)
                | Node::Yaml(_)
                | Node::Toml(_)
                | Node::MdxjsEsm(_)
                | Node::MdxFlowExpression(_) => {}
                other => {
                    if let Some(children) = other.children() {
                        blocks.extend(self.blocks(children));
                    }
                }
            }
        }
        blocks
    }

    /// A paragraph's text, split around what shows as a block of its own: display math, a
    /// reply's card, a quoted passage and media.
    fn paragraph(&mut self, children: &[Node]) -> Vec<Block> {
        let parts = self.display_parts(children);
        if parts.len() == 1
            && let Some(Part::Nodes(_)) = parts.first()
        {
            return self.paragraph_text(children);
        }
        // Display math Words left in the paragraph sits between its lines with no margins;
        // math it set as a block of its own parts the paragraph in two.
        let mut blocks = Vec::new();
        let mut group: Vec<Block> = Vec::new();
        let mut grouped = false;
        let flush = |group: &mut Vec<Block>, grouped: &mut bool, blocks: &mut Vec<Block>| {
            if std::mem::take(grouped) {
                let inner = std::mem::take(group)
                    .into_iter()
                    .map(|block| match block {
                        Block::Paragraph(inline) => Block::Plain(inline),
                        other => other,
                    })
                    .collect();
                blocks.push(Block::Group(inner));
            } else {
                blocks.append(group);
            }
        };
        for part in parts {
            match part {
                Part::Nodes(nodes) => group.extend(self.paragraph_text(&nodes)),
                Part::Display(formula) if formula.in_paragraph => {
                    grouped = true;
                    group.push(Block::Math(formula));
                }
                Part::Display(formula) => {
                    flush(&mut group, &mut grouped, &mut blocks);
                    blocks.push(Block::Math(formula));
                }
            }
        }
        flush(&mut group, &mut grouped, &mut blocks);
        blocks
    }

    /// `children` cut at each display formula in their text.
    fn display_parts(&self, children: &[Node]) -> Vec<Part> {
        let mut parts = Vec::new();
        let mut run: Vec<Node> = Vec::new();
        for child in children {
            let Node::Text(text) = child else {
                run.push(child.clone());
                continue;
            };
            let mut cursor = 0;
            for (at, index, filler) in self.marks_in(&text.value) {
                let formula = &self.formulas[index];
                if !formula.display {
                    continue;
                }
                if cursor < at {
                    run.push(Node::Text(mdast::Text {
                        value: text.value[cursor..at].to_owned(),
                        position: None,
                    }));
                }
                if !run.is_empty() {
                    parts.push(Part::Nodes(std::mem::take(&mut run)));
                }
                parts.push(Part::Display(formula.clone()));
                cursor = at + 3 + filler;
            }
            if cursor == 0 {
                run.push(child.clone());
            } else if cursor < text.value.len() {
                run.push(Node::Text(mdast::Text {
                    value: text.value[cursor..].to_owned(),
                    position: None,
                }));
            }
        }
        if !run.is_empty() || parts.is_empty() {
            parts.push(Part::Nodes(run));
        }
        parts
    }

    /// The formula marks in `value`: where each starts, its formula, and its filler's length.
    fn marks_in(&self, value: &str) -> Vec<(usize, usize, usize)> {
        if self.formulas.is_empty() {
            return Vec::new();
        }
        value
            .char_indices()
            .filter_map(|(at, c)| {
                let (index, filler) = math::marked(c, &self.formulas)?;
                let rest = value.as_bytes().get(at + 3..at + 3 + filler)?;
                rest.iter().all(|b| *b == b'x').then_some((at, index, filler))
            })
            .collect()
    }

    /// Text with inline formulas in it: each formula's mark and filler become its atom.
    fn push_text(&self, value: &str, marks: Marks, out: &mut Builder) {
        let mut cursor = 0;
        for (at, index, filler) in self.marks_in(value) {
            if at < cursor {
                continue;
            }
            self.push_plain(&value[cursor..at], marks, out);
            out.math(self.formulas[index].clone(), marks);
            cursor = at + 3 + filler;
        }
        self.push_plain(&value[cursor..], marks, out);
    }

    fn push_plain(&self, value: &str, marks: Marks, out: &mut Builder) {
        match self.user {
            Some(user) => push_user_text(value, marks, user, out),
            None => out.push(value, marks),
        }
    }

    /// A paragraph's text, split around what shows as a block of its own: a reply's card, a
    /// quoted passage and media.
    fn paragraph_text(&mut self, children: &[Node]) -> Vec<Block> {
        let lone = children
            .iter()
            .filter(|child| !matches!(child, Node::Text(t) if t.value.trim().is_empty()))
            .count()
            == 1;
        let mut blocks = Vec::new();
        let mut run: Vec<Node> = Vec::new();
        let flush = |cx: &mut Self, run: &mut Vec<Node>, blocks: &mut Vec<Block>| {
            let inline = cx.inline(run);
            if !inline.text.is_empty() {
                blocks.push(Block::Paragraph(inline));
            }
            run.clear();
        };
        for child in children {
            let split: Vec<Block> = if let Some((text, citation)) = self.reply_text(child) {
                vec![Block::Reply(text.into(), citation)]
            } else if let Some(citation) = citation_of(child) {
                vec![Block::Citation(Rc::new(citation))]
            } else {
                self.media_of(child, lone)
            };
            if split.is_empty() {
                run.push(child.clone());
                continue;
            }
            flush(self, &mut run, &mut blocks);
            blocks.extend(split);
        }
        flush(self, &mut run, &mut blocks);
        blocks
    }

    fn next_media(&mut self, alt: &str, src: &str, size: (Option<f32>, Option<f32>), standalone: bool) -> Block {
        let index = self.media;
        self.media += 1;
        Block::Media(Media {
            index,
            alt: alt.to_owned().into(),
            src: src.to_owned().into(),
            width: size.0,
            height: size.1,
            standalone,
        })
    }

    /// An image the paragraph shows: `![alt](src)` or an inline `<img>`.
    fn media_of(&mut self, node: &Node, standalone: bool) -> Vec<Block> {
        match node {
            Node::Image(image) if !image.url.trim().is_empty() => {
                vec![self.next_media(&image.alt, &image.url, (None, None), standalone)]
            }
            Node::Html(html) if html.value.to_ascii_lowercase().contains("<img") => img_tags(&html.value)
                .into_iter()
                .map(|tag| self.next_media(&tag.alt, &tag.src, (tag.width, tag.height), standalone))
                .collect(),
            _ => Vec::new(),
        }
    }

    /// Raw HTML as the web shows it: `<img>` tags as media, the rest as its text.
    fn html_block(&mut self, html: &str) -> Vec<Block> {
        let mut blocks = Vec::new();
        if html.to_ascii_lowercase().contains("<img") {
            for tag in img_tags(html) {
                blocks.push(self.next_media(&tag.alt, &tag.src, (tag.width, tag.height), true));
            }
        }
        let text = strip_tags(html);
        let text = text.trim();
        if !text.is_empty() {
            blocks.push(Block::Paragraph(Inline::plain(collapse(text))));
        }
        blocks
    }

    /// `<details>`: its summary, whether it starts open, and the blocks up to its `</details>`.
    /// Returns the block and how many of `rest` it took.
    fn details(&mut self, opening: &str, rest: &[Node]) -> (Block, usize) {
        let lower = opening.to_ascii_lowercase();
        let tag_start = lower.find("<details").unwrap_or(0);
        let tag_end = lower[tag_start..].find('>').map_or(lower.len(), |e| tag_start + e + 1);
        let open = lower[tag_start..tag_end]
            .split(|c: char| c.is_whitespace() || c == '>' || c == '/')
            .any(|attr| attr == "open" || attr.starts_with("open="));
        let mut summary = summary_of(&opening[tag_end..]);
        let after_summary = match lower[tag_end..].find("</summary>") {
            Some(end) => tag_end + end + "</summary>".len(),
            None => tag_end,
        };
        let mut inner: Vec<Node> = Vec::new();
        let mut used = 0;
        let own_close = lower[after_summary..].find("</details>");
        let mut leading_text = match own_close {
            Some(close) => opening[after_summary..after_summary + close].to_owned(),
            None => opening[after_summary..].to_owned(),
        };
        if own_close.is_none() {
            let mut depth = 1usize;
            for node in rest {
                used += 1;
                if let Node::Html(html) = node {
                    let lower = html.value.to_ascii_lowercase();
                    depth += lower.matches("<details").count();
                    depth = depth.saturating_sub(lower.matches("</details>").count());
                    if depth == 0 {
                        let close = lower.find("</details>").unwrap_or(lower.len());
                        let before = &html.value[..close];
                        if !strip_tags(before).trim().is_empty() {
                            inner.push(Node::Html(mdast::Html {
                                value: before.to_owned(),
                                position: None,
                            }));
                        }
                        break;
                    }
                    if summary.is_none() && inner.is_empty() && lower.contains("<summary") {
                        summary = summary_of(&html.value);
                        let end = lower
                            .find("</summary>")
                            .map_or(lower.len(), |e| e + "</summary>".len());
                        leading_text.push_str(&html.value[end..]);
                        continue;
                    }
                }
                inner.push(node.clone());
            }
        }
        let index = self.details;
        self.details += 1;
        let mut blocks = self.html_block(&leading_text);
        blocks.extend(self.blocks(&inner));
        let summary = summary
            .filter(|text| !text.is_empty())
            .unwrap_or_else(|| "Details".to_owned());
        (
            Block::Details(Details {
                index,
                summary: Inline::plain(summary),
                open,
                blocks,
            }),
            used,
        )
    }

    fn quote(&mut self, quote: &mdast::Blockquote) -> Block {
        let mut blocks = self.blocks(&quote.children);
        let Some((kind, marker_len)) = alert_of(quote) else {
            return Block::Quote(blocks);
        };
        if let Some(Block::Paragraph(first)) = blocks.first_mut() {
            let first = std::mem::take(first);
            let skip = (marker_len + usize::from(first.text[marker_len..].starts_with(' ')))
                .min(first.text.len());
            let rest = trim_inline_start(first, skip);
            if rest.text.is_empty() {
                blocks.remove(0);
            } else {
                blocks[0] = Block::Paragraph(rest);
            }
        }
        Block::Alert(kind, blocks)
    }

    fn list(&mut self, list: &mdast::List) -> List {
        let loose = list.spread
            || list.children.iter().any(|child| match child {
                Node::ListItem(item) => item.spread,
                _ => false,
            });
        let items = list
            .children
            .iter()
            .filter_map(|child| match child {
                Node::ListItem(item) => Some(item),
                _ => None,
            })
            .map(|item| {
                let mut blocks = self.blocks(&item.children);
                if !loose {
                    for block in &mut blocks {
                        if let Block::Paragraph(p) = block {
                            *block = Block::Plain(std::mem::take(p));
                        }
                    }
                }
                let marker = item
                    .checked
                    .and(item.position.as_ref())
                    .and_then(|at| super::tasks::marker_offset(self.source, at.start.offset));
                Item {
                    checked: item.checked,
                    marker,
                    blocks,
                }
            })
            .collect();
        List {
            ordered: list.ordered,
            start: list.start.unwrap_or(1),
            items,
        }
    }

    fn code(&mut self, code: &mdast::Code) -> Code {
        let index = self.code_blocks;
        self.code_blocks += 1;
        let raw = code.value.replace("\r\n", "\n");
        let lang = code
            .lang
            .as_deref()
            .filter(|lang| !lang.is_empty())
            .map(|lang| if lang == "gitignore" { "ini" } else { lang })
            .unwrap_or("text");
        let display = expand_tabs(&raw);
        let closed = code
            .position
            .as_ref()
            .and_then(|p| self.source.get(p.start.offset..p.end.offset))
            .is_none_or(fence_closed);
        Code {
            index,
            closed,
            lang: SharedString::from(lang.to_owned()),
            title: code
                .meta
                .as_deref()
                .and_then(fence_title)
                .map(SharedString::from),
            display: Inline {
                spans: vec![Span {
                    range: 0..display.len(),
                    marks: Marks::default(),
                }]
                .into(),
                breaks: break_opportunities(&display).into(),
                text: display.into(),
                links: Rc::default(),
                chips: Rc::default(),
                math: Rc::default(),
            },
            raw: raw.into(),
        }
    }

    fn table(&mut self, table: &mdast::Table) -> Table {
        let index = self.tables;
        self.tables += 1;
        let align: Vec<Align> = table
            .align
            .iter()
            .map(|align| match align {
                AlignKind::Center => Align::Center,
                AlignKind::Right => Align::End,
                AlignKind::Left | AlignKind::None => Align::Start,
            })
            .collect();
        let columns = align.len().max(1);
        let rows = table
            .children
            .iter()
            .filter_map(|row| match row {
                Node::TableRow(row) => Some(row),
                _ => None,
            })
            .map(|row| {
                let mut cells: Vec<Inline> = row
                    .children
                    .iter()
                    .take(columns)
                    .map(|cell| match cell {
                        Node::TableCell(cell) => self.inline(&cell.children),
                        _ => Inline::default(),
                    })
                    .collect();
                cells.resize_with(columns, Inline::default);
                cells
            })
            .collect();
        let source = table
            .position
            .as_ref()
            .and_then(|p| self.source.get(p.start.offset..p.end.offset))
            .unwrap_or_default()
            .to_owned();
        Table {
            index,
            align: if align.is_empty() {
                vec![Align::Start]
            } else {
                align
            },
            rows,
            source: source.into(),
        }
    }

    fn inline(&mut self, nodes: &[Node]) -> Inline {
        let mut builder = Builder {
            breaks: self.user.is_some(),
            ..Builder::default()
        };
        self.walk(nodes, Marks::default(), &mut builder);
        builder.finish()
    }

    /// The opening of the response a user message's reference names, when the message
    /// carries its record.
    fn reply_text(&self, node: &Node) -> Option<(String, Option<Rc<Citation>>)> {
        let user = self.user?;
        let Node::Link(link) = node else {
            return None;
        };
        let (kind, id) = prompt::parse_context_href(&link.url)?;
        if kind != "response" {
            return None;
        }
        user.responses
            .iter()
            .find(|(context_id, _)| *context_id == id)
            .map(|(_, text)| {
                // `flat`: whitespace runs as one space.
                let words: Vec<&str> =
                    text.split(prompt::js_space).filter(|w| !w.is_empty()).collect();
                let citation = user
                    .response_citations
                    .iter()
                    .find(|(context_id, _)| *context_id == id)
                    .and_then(|(_, citation)| serde_json::from_str(citation).ok())
                    .and_then(|citation: serde_json::Value| Citation::from_value(&citation))
                    .map(Rc::new);
                (words.join(" "), citation)
            })
    }

    /// A link the composer wrote as a chip: a thread it attached, or a file link labeled with
    /// the file's name (`isMarkdownFileLinkLabel`).
    fn link_chip(&self, link: &mdast::Link) -> Option<(ChipIcon, String)> {
        let user = self.user?;
        let label = plain_text(&link.children);
        if let Some((kind, id)) = prompt::parse_context_href(&link.url) {
            return (kind == "thread")
                .then(|| user.threads.iter().find(|(context_id, ..)| *context_id == id))
                .flatten()
                .map(|(_, title, project)| (ChipIcon::Thread(project.clone()), title.clone()));
        }
        let url = &link.url;
        if url.starts_with("//") || has_scheme(url) {
            return None;
        }
        let path = percent_decoded(url);
        let path = path.strip_prefix("./").filter(|bare| has_scheme(bare)).unwrap_or(&path);
        let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
        (!name.is_empty() && label == name).then(|| (ChipIcon::File(path.to_owned()), label))
    }

    /// An assistant's link to a thread or a file, drawn as a chip that opens it
    /// (`MarkdownThreadLink`, `MarkdownFileLink`).
    fn chip_for_link(&mut self, link: &mdast::Link, marks: Marks, out: &mut Builder) -> bool {
        if self.user.is_some() || marks.link.is_some() {
            return false;
        }
        let label = plain_text(&link.children);
        if let Some(thread) = links::thread_link(&link.url) {
            // An autolink's text is its own URL, which is no label.
            let written = if !label.is_empty() && links::thread_link(&label).is_none() {
                label
            } else {
                "Thread".to_owned()
            };
            let _ = thread;
            out.chip_link(ChipIcon::Thread(None), &written, &link.url, marks);
            return true;
        }
        if links::web(&link.url) {
            return false;
        }
        let Some(target) = links::file_link(&link.url) else {
            return false;
        };
        let trimmed = label.trim().trim_start_matches("./");
        let path = target.path.trim_start_matches("./");
        let names_file = trimmed == path
            || trimmed == target.label()
            || trimmed == path.rsplit(['/', '\\']).next().unwrap_or(path)
            || trimmed == target.with_position().trim_start_matches("./");
        if !names_file && !label.trim().is_empty() {
            // `<span>{children} </span>{chip}`.
            self.walk(&link.children, marks, out);
            out.push(" ", marks);
        }
        out.chip_link(ChipIcon::File(target.path.clone()), &target.label(), &link.url, marks);
        true
    }

    fn walk(&mut self, nodes: &[Node], marks: Marks, out: &mut Builder) {
        for node in nodes {
            match node {
                Node::Text(text) => self.push_text(&text.value, marks, out),
                Node::Strong(n) => self.walk(
                    &n.children,
                    Marks {
                        strong: true,
                        ..marks
                    },
                    out,
                ),
                Node::Emphasis(n) => self.walk(
                    &n.children,
                    Marks {
                        emphasis: true,
                        ..marks
                    },
                    out,
                ),
                Node::Delete(n) => self.walk(
                    &n.children,
                    Marks {
                        strike: true,
                        ..marks
                    },
                    out,
                ),
                Node::InlineCode(code) => match links::inline_code_file(&code.value)
                    .filter(|_| self.user.is_none() && marks.link.is_none())
                {
                    // `fileLinkChip` for inline code that names a file.
                    Some(target) => out.chip_link(
                        ChipIcon::File(target.path.clone()),
                        &target.label(),
                        &code.value,
                        marks,
                    ),
                    None => out.push(
                        &code.value,
                        Marks {
                            code: true,
                            ..marks
                        },
                    ),
                },
                Node::InlineMath(math) => out.push(
                    &math.value,
                    Marks {
                        code: true,
                        ..marks
                    },
                ),
                Node::Break(_) => out.hard_break(),
                Node::Link(link) => {
                    if let Some((icon, label)) = self.link_chip(link) {
                        out.chip(icon, &label, marks);
                        continue;
                    }
                    if self.user.is_some() && prompt::parse_context_href(&link.url).is_some() {
                        // A reference whose record is gone reads as its label.
                        self.walk(&link.children, marks, out);
                        continue;
                    }
                    if self.chip_for_link(link, marks, out) {
                        continue;
                    }
                    let marks = out.link(&link.url, marks);
                    // `MarkdownExternalLinkContent`: a web link's text leads with its favicon.
                    if let Some(host) = links::web_host(&link.url)
                        && !plain_text(&link.children).trim().is_empty()
                    {
                        out.atom(ChipIcon::Favicon(host), marks);
                    }
                    self.walk(&link.children, marks, out);
                }
                Node::LinkReference(reference) => {
                    match self.defs.get(&reference.identifier).cloned() {
                        Some(url) => {
                            let marks = out.link(&url, marks);
                            self.walk(&reference.children, marks, out);
                        }
                        None => {
                            let source = reference
                                .position
                                .as_ref()
                                .and_then(|p| self.source.get(p.start.offset..p.end.offset))
                                .unwrap_or_default();
                            out.push(source, marks);
                        }
                    }
                }
                Node::Image(image) => {
                    let marks = out.link(&image.url, marks);
                    out.push(
                        if image.alt.is_empty() {
                            "image"
                        } else {
                            &image.alt
                        },
                        marks,
                    );
                }
                Node::ImageReference(image) => out.push(&image.alt, marks),
                Node::FootnoteReference(reference) => {
                    let next = self.footnote_numbers.len() as u32 + 1;
                    let number = *self
                        .footnote_numbers
                        .entry(reference.identifier.clone())
                        .or_insert(next);
                    let marks = out.link("", marks);
                    out.push(&format!("[{number}]"), marks);
                }
                Node::Html(html) => {
                    let tag = html.value.trim().to_ascii_lowercase();
                    if tag.starts_with("<br") {
                        out.hard_break();
                    }
                }
                other => {
                    if let Some(children) = other.children() {
                        self.walk(children, marks, out);
                    }
                }
            }
        }
    }
}

/// Collects inline text as HTML lays it out with `white-space: normal`: runs of whitespace are one
/// space, and none starts or ends a line.
#[derive(Default)]
struct Builder {
    text: String,
    spans: Vec<Span>,
    links: Vec<SharedString>,
    pending_space: Option<Marks>,
    chips: Vec<Chip>,
    math: Vec<MathAtom>,
    /// `remark-breaks`: a line break in the source breaks the line.
    breaks: bool,
}

impl Builder {
    fn link(&mut self, url: &str, marks: Marks) -> Marks {
        self.links.push(SharedString::from(url.to_owned()));
        Marks {
            link: Some((self.links.len() - 1) as u16),
            ..marks
        }
    }

    /// A chip: its icon's placeholder and its label, kept on one line.
    fn chip(&mut self, icon: ChipIcon, label: &str, marks: Marks) {
        if let Some(space_marks) = self.pending_space.take() {
            self.emit(" ", space_marks);
        }
        let marks = Marks {
            chip: Some(self.chips.len() as u16),
            link: None,
            ..marks
        };
        self.chips.push(Chip {
            icon,
            at: self.text.len(),
        });
        let mut buf = [0; 4];
        self.emit(CHIP_ICON.encode_utf8(&mut buf), marks);
        self.emit(label, marks);
    }

    /// An inline formula (`[data-markdown-math]`): its copy text, `\(tex\)`, drawn as one box
    /// that never breaks and is never bold or italic.
    fn math(&mut self, formula: Rc<Formula>, marks: Marks) {
        if let Some(space_marks) = self.pending_space.take() {
            self.emit(" ", space_marks);
        }
        let marks = Marks {
            math: Some(self.math.len() as u16),
            strong: false,
            emphasis: false,
            code: false,
            chip: None,
            ..marks
        };
        let copy = format!("\\({}\\)", formula.tex.replace(['\n', '\r'], " "));
        let start = self.text.len();
        self.emit(&copy, marks);
        self.math.push(MathAtom {
            formula,
            at: start..self.text.len(),
        });
    }

    /// An icon in the text that is no chip: its label, if any, keeps its own marks.
    fn atom(&mut self, icon: ChipIcon, marks: Marks) {
        if let Some(space_marks) = self.pending_space.take() {
            self.emit(" ", space_marks);
        }
        self.chips.push(Chip {
            icon,
            at: self.text.len(),
        });
        let mut buf = [0; 4];
        self.emit(CHIP_ICON.encode_utf8(&mut buf), marks);
    }

    /// A chip that is also a link: clicking it opens what it names.
    fn chip_link(&mut self, icon: ChipIcon, label: &str, url: &str, marks: Marks) {
        let link = self.link(url, marks).link;
        if let Some(space_marks) = self.pending_space.take() {
            self.emit(" ", space_marks);
        }
        let marks = Marks {
            chip: Some(self.chips.len() as u16),
            link,
            ..marks
        };
        self.chips.push(Chip {
            icon,
            at: self.text.len(),
        });
        let mut buf = [0; 4];
        self.emit(CHIP_ICON.encode_utf8(&mut buf), marks);
        self.emit(label, marks);
    }

    fn push(&mut self, value: &str, marks: Marks) {
        for c in value.chars() {
            if self.breaks && c == '\n' && !marks.code {
                self.hard_break();
                continue;
            }
            if matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c') {
                if !self.text.is_empty()
                    && !self.text.ends_with('\n')
                    && self.pending_space.is_none()
                {
                    self.pending_space = Some(marks);
                }
                continue;
            }
            if let Some(space_marks) = self.pending_space.take() {
                self.emit(" ", space_marks);
            }
            let mut buf = [0; 4];
            self.emit(c.encode_utf8(&mut buf), marks);
        }
    }

    fn hard_break(&mut self) {
        self.pending_space = None;
        if !self.text.is_empty() {
            self.emit("\n", Marks::default());
        }
    }

    fn emit(&mut self, s: &str, marks: Marks) {
        let start = self.text.len();
        self.text.push_str(s);
        match self.spans.last_mut() {
            Some(last) if last.marks == marks && last.range.end == start => {
                last.range.end = self.text.len()
            }
            _ => self.spans.push(Span {
                range: start..self.text.len(),
                marks,
            }),
        }
    }

    fn finish(mut self) -> Inline {
        while self.text.ends_with('\n') {
            self.text.pop();
            if let Some(last) = self.spans.last_mut() {
                last.range.end = self.text.len();
                if last.range.is_empty() {
                    self.spans.pop();
                }
            }
        }
        let mut breaks = break_opportunities(&self.text);
        if !self.chips.is_empty() {
            // `inline-flex` and a `nowrap` label: no break inside a chip.
            let inside = |offset: usize| {
                self.spans.iter().any(|span| {
                    span.marks.chip.is_some()
                        && span.range.start < offset
                        && offset < span.range.end
                })
            };
            // Nor right after an icon (`whitespace-nowrap` keeps a favicon with its text).
            let after_icon =
                |offset: usize| self.chips.iter().any(|chip| offset == chip.at + CHIP_ICON.len_utf8());
            breaks.retain(|(offset, _)| !inside(*offset) && !after_icon(*offset));
        }
        if !self.math.is_empty() {
            let math = &self.math;
            breaks.retain(|(offset, _)| {
                !math.iter().any(|atom| atom.at.start < *offset && *offset < atom.at.end)
            });
        }
        Inline {
            breaks: breaks.into(),
            text: self.text.into(),
            spans: self.spans.into(),
            links: self.links.into(),
            chips: self.chips.into(),
            math: self.math.into(),
        }
    }
}

/// `GITHUB_ALERT_MARKER` as `remarkGithubAlerts` reads it: `[!KIND]` opening the first paragraph,
/// with nothing after it on its line. Returns the kind and the marker's byte length.
fn alert_of(quote: &mdast::Blockquote) -> Option<(Alert, usize)> {
    let Some(Node::Paragraph(paragraph)) = quote.children.first() else {
        return None;
    };
    let Some(Node::Text(text)) = paragraph.children.first() else {
        return None;
    };
    let rest = text.value.strip_prefix("[!")?;
    let close = rest.find(']')?;
    let kind = match rest[..close].to_ascii_lowercase().as_str() {
        "note" => Alert::Note,
        "tip" => Alert::Tip,
        "important" => Alert::Important,
        "warning" => Alert::Warning,
        "caution" => Alert::Caution,
        _ => return None,
    };
    let end = 2 + close + 1;
    match text.value[end..].chars().next() {
        None if paragraph.children.len() == 1 => Some((kind, end)),
        Some('\n' | '\r') => Some((kind, end)),
        _ => None,
    }
}

/// Drops the first `len` bytes of `inline`, with the spans and break opportunities after them.
fn trim_inline_start(inline: Inline, len: usize) -> Inline {
    let text = inline.text[len..].to_owned();
    let spans: Vec<Span> = inline
        .spans
        .iter()
        .filter(|span| span.range.end > len)
        .map(|span| Span {
            range: span.range.start.max(len) - len..span.range.end - len,
            marks: span.marks,
        })
        .collect();
    Inline {
        breaks: break_opportunities(&text).into(),
        text: text.into(),
        spans: spans.into(),
        links: inline.links,
        chips: inline.chips,
        math: inline
            .math
            .iter()
            .filter(|atom| atom.at.start >= len)
            .map(|atom| MathAtom {
                formula: atom.formula.clone(),
                at: atom.at.start - len..atom.at.end - len,
            })
            .collect(),
    }
}

/// `tab-size: 4` (Tailwind preflight) for `white-space: pre`.
fn expand_tabs(code: &str) -> String {
    if !code.contains('\t') {
        return code.to_owned();
    }
    let mut out = String::with_capacity(code.len() + 16);
    let mut column = 0;
    for c in code.chars() {
        match c {
            '\t' => {
                let spaces = 4 - column % 4;
                out.extend(std::iter::repeat_n(' ', spaces));
                column += spaces;
            }
            '\n' => {
                out.push(c);
                column = 0;
            }
            _ => {
                out.push(c);
                column += 1;
            }
        }
    }
    out
}

/// `extractFenceTitle`: a `title=`/`file=`/`filename=` attribute, else a token shaped like a file
/// name.
fn fence_title(meta: &str) -> Option<String> {
    let meta = meta.trim();
    for (index, _) in meta.match_indices('=') {
        let key_start = meta[..index]
            .rfind(char::is_whitespace)
            .map_or(0, |i| i + 1);
        let key = meta[key_start..index].to_ascii_lowercase();
        if !matches!(key.as_str(), "title" | "file" | "filename") {
            continue;
        }
        let value = &meta[index + 1..];
        let value = match value.chars().next() {
            Some(quote @ ('"' | '\'')) => value[1..].split(quote).next().unwrap_or_default(),
            _ => value.split(char::is_whitespace).next().unwrap_or_default(),
        };
        if !value.is_empty() {
            return Some(value.to_owned());
        }
    }
    meta.split_whitespace()
        .find(|token| looks_like_file_name(token))
        .map(str::to_owned)
}

fn looks_like_file_name(token: &str) -> bool {
    let mut chars = token.chars();
    let first_ok = chars
        .next()
        .is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '@');
    let body_ok = token
        .chars()
        .all(|c| c.is_alphanumeric() || matches!(c, '_' | '@' | '.' | '/' | '-'));
    let extension_ok = token.rsplit_once('.').is_some_and(|(stem, ext)| {
        !stem.is_empty() && !ext.is_empty() && ext.chars().all(|c| c.is_ascii_alphanumeric())
    });
    first_ok && body_ok && extension_ok
}

/// A `t3-citation:` link in a paragraph.
fn citation_of(node: &Node) -> Option<Citation> {
    match node {
        Node::Link(link) => links::citation(&link.url),
        _ => None,
    }
}

fn opens_details(html: &str) -> bool {
    html.trim_start().to_ascii_lowercase().starts_with("<details")
}

/// The text of the first `<summary>`.
fn summary_of(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let start = lower.find("<summary")?;
    let open_end = lower[start..].find('>')? + start + 1;
    let close = lower[open_end..]
        .find("</summary>")
        .map_or(lower.len(), |c| c + open_end);
    Some(collapse(strip_tags(&html[open_end..close]).trim()))
}

/// `fenceClosed`: a fenced block's closing fence is on its own line after the opening one.
fn fence_closed(source: &str) -> bool {
    let trimmed = source.trim_start();
    let fence: String = trimmed.chars().take_while(|c| *c == '`' || *c == '~').collect();
    if fence.len() < 3 {
        // An indented block ends where its text does.
        return true;
    }
    let mut lines = source.lines();
    lines.next();
    lines.any(|line| {
        let line = line.trim();
        line.len() >= fence.len() && line.chars().all(|c| fence.starts_with(c))
    })
}

struct ImgTag {
    src: String,
    alt: String,
    width: Option<f32>,
    height: Option<f32>,
}

/// The `<img>` tags in raw HTML, with the attributes the web reads.
fn img_tags(html: &str) -> Vec<ImgTag> {
    let lower = html.to_ascii_lowercase();
    let mut tags = Vec::new();
    let mut from = 0;
    while let Some(found) = lower[from..].find("<img") {
        let start = from + found + 4;
        let end = lower[start..].find('>').map_or(lower.len(), |e| start + e);
        let attrs = attributes(&html[start..end]);
        from = end;
        let get = |name: &str| {
            attrs
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.clone())
        };
        let Some(src) = get("src").filter(|src| !src.trim().is_empty()) else {
            continue;
        };
        let dimension = |name: &str| {
            get(name)
                .and_then(|v| v.trim().trim_end_matches("px").parse::<f32>().ok())
                .filter(|v| v.is_finite() && *v > 0.)
        };
        tags.push(ImgTag {
            src: decode_entities(&src),
            alt: get("alt").map(|alt| decode_entities(&alt)).unwrap_or_default(),
            width: dimension("width"),
            height: dimension("height"),
        });
    }
    tags
}

/// `name="value"`, `name='value'`, `name=value` and bare `name` attributes.
fn attributes(tag: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let chars: Vec<char> = tag.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        while i < chars.len() && (chars[i].is_whitespace() || chars[i] == '/') {
            i += 1;
        }
        let start = i;
        while i < chars.len() && !chars[i].is_whitespace() && chars[i] != '=' && chars[i] != '/' {
            i += 1;
        }
        let name: String = chars[start..i].iter().collect::<String>().to_ascii_lowercase();
        if name.is_empty() {
            i += 1;
            continue;
        }
        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        let mut value = String::new();
        if i < chars.len() && chars[i] == '=' {
            i += 1;
            while i < chars.len() && chars[i].is_whitespace() {
                i += 1;
            }
            if i < chars.len() && (chars[i] == '"' || chars[i] == '\'') {
                let quote = chars[i];
                i += 1;
                let begin = i;
                while i < chars.len() && chars[i] != quote {
                    i += 1;
                }
                value = chars[begin..i].iter().collect();
                i += 1;
            } else {
                let begin = i;
                while i < chars.len() && !chars[i].is_whitespace() {
                    i += 1;
                }
                value = chars[begin..i].iter().collect();
            }
        }
        out.push((name, value));
    }
    out
}

fn decode_entities(text: &str) -> String {
    text.replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

fn strip_tags(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    let lower = html.to_ascii_lowercase();
    for (i, c) in html.char_indices() {
        if in_tag {
            if c == '>' {
                in_tag = false;
            }
            continue;
        }
        if c == '<' {
            if lower[i..].starts_with("<br") || lower[i..].starts_with("</p") {
                out.push('\n');
            }
            in_tag = true;
            continue;
        }
        out.push(c);
    }
    out
}

/// The text of inline nodes, as `nodeToPlainText` reads a link's children.
fn plain_text(nodes: &[Node]) -> String {
    let mut out = String::new();
    for node in nodes {
        match node {
            Node::Text(text) => out.push_str(&text.value),
            Node::InlineCode(code) => out.push_str(&code.value),
            other => {
                out.push_str(&plain_text(
                    other.children().map(Vec::as_slice).unwrap_or_default(),
                ))
            }
        }
    }
    out
}

/// `^[a-z][a-z\d+.-]*:` without a Windows drive.
fn has_scheme(url: &str) -> bool {
    let Some((scheme, rest)) = url.split_once(':') else {
        return false;
    };
    let drive = scheme.len() == 1 && rest.starts_with(['/', '\\']);
    !drive
        && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
}

fn percent_decoded(url: &str) -> String {
    let bytes = url.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(byte) = url
                .get(i + 1..i + 3)
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(byte);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| url.to_owned())
}

/// Text with the skills and models the provider offers as chips (`SkillInlineText`).
fn push_user_text(value: &str, marks: Marks, user: &UserChips, out: &mut Builder) {
    let candidate = value.contains("model:") || value.contains(prompt::is_currency_symbol);
    if marks.code || marks.link.is_some() || !candidate {
        out.push(value, marks);
        return;
    }
    // A text node's end counts as whitespace, as `matchInlineSkills` reads `(?=\s|$)`.
    let probe = format!("{value}\n");
    let mut cursor = 0;
    for token in prompt::inline_tokens(&probe) {
        let chip = match &token.kind {
            prompt::TokenKind::Skill { name } => user
                .skills
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, label)| (ChipIcon::Skill, label.clone())),
            prompt::TokenKind::Model { instance, model } => user
                .models
                .iter()
                .find(|((i, m), ..)| i == instance && m == model)
                .map(|(_, label, driver)| (ChipIcon::Model(driver.clone()), label.clone())),
            _ => None,
        };
        let Some((icon, label)) = chip else {
            continue;
        };
        if token.start < cursor || token.end > value.len() {
            continue;
        }
        out.push(&value[cursor..token.start], marks);
        out.chip(icon, &label, marks);
        cursor = token.end;
    }
    out.push(&value[cursor..], marks);
}

fn collapse(text: &str) -> String {
    let mut builder = Builder::default();
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            builder.hard_break();
        }
        builder.push(line, Marks::default());
    }
    builder.text
}

/// The text a rendered message reads as (`readAssistantText` over the web's DOM): its text in
/// order with one line break between blocks; code is its source, images and markup add nothing.
pub fn rendered_text(source: &str) -> String {
    let Ok(root) = markdown::to_mdast(source, &markdown::ParseOptions::gfm()) else {
        return source.to_owned();
    };
    struct Reader {
        text: String,
        separator: bool,
    }
    impl Reader {
        fn append(&mut self, text: &str) {
            if text.is_empty() {
                return;
            }
            if self.separator && !self.text.is_empty() {
                self.text.push('\n');
            }
            self.separator = false;
            self.text.push_str(text);
        }

        fn visit(&mut self, node: &Node) {
            match node {
                Node::Text(text) => self.append(&text.value),
                Node::InlineCode(code) => self.append(&code.value),
                Node::InlineMath(math) => self.append(&math.value),
                Node::Break(_) => self.separator = true,
                Node::Html(_)
                | Node::Image(_)
                | Node::ImageReference(_)
                | Node::Definition(_)
                | Node::FootnoteDefinition(_)
                | Node::Yaml(_)
                | Node::Toml(_) => {}
                Node::Code(code) => {
                    self.separator = true;
                    self.append(&code.value);
                    self.separator = true;
                }
                Node::Math(math) => {
                    self.separator = true;
                    self.append(&math.value);
                    self.separator = true;
                }
                Node::Paragraph(_)
                | Node::Heading(_)
                | Node::Blockquote(_)
                | Node::List(_)
                | Node::ListItem(_)
                | Node::Table(_)
                | Node::TableRow(_)
                | Node::TableCell(_)
                | Node::ThematicBreak(_) => {
                    self.separator = true;
                    for child in node.children().into_iter().flatten() {
                        self.visit(child);
                    }
                    self.separator = true;
                }
                other => {
                    for child in other.children().into_iter().flatten() {
                        self.visit(child);
                    }
                }
            }
        }
    }
    let mut reader = Reader {
        text: String::new(),
        separator: false,
    };
    reader.visit(&root);
    reader.text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn only(doc: &Document) -> &Block {
        assert_eq!(doc.blocks.len(), 1, "{:#?}", doc.blocks);
        &doc.blocks[0]
    }

    fn marks_of<'a>(inline: &'a Inline, needle: &str) -> &'a Marks {
        let start = inline.text.find(needle).expect("needle in text");
        &inline
            .spans
            .iter()
            .find(|span| span.range.contains(&start))
            .expect("span")
            .marks
    }

    #[test]
    fn the_showcase_reply_maps_to_its_blocks() {
        let doc = parse(
            "## Done\n\nI added `clamp` next to `sum` and the tests pass.\n\n- Reads the manifest first\n- Asks before it writes\n- Streams a terminal result\n\n```ts\nclamp(12, 0, 10); // 10\nclamp(-3, 0, 10); // 0\n```\n\n| Step | Tool | Result |\n| --- | --- | --- |\n| Read | `read` | 1 file |\n| Edit | `edit` | +4 lines |\n| Test | `execute` | 12 passed |\n\nThis turn is a replay.",
        );
        assert_eq!(doc.blocks.len(), 6);
        let Block::Heading(2, title) = &doc.blocks[0] else {
            panic!("heading: {:?}", doc.blocks[0])
        };
        assert_eq!(title.text.as_ref(), "Done");
        let Block::Paragraph(p) = &doc.blocks[1] else {
            panic!()
        };
        assert_eq!(
            p.text.as_ref(),
            "I added clamp next to sum and the tests pass."
        );
        assert!(marks_of(p, "clamp").code);
        assert!(!marks_of(p, " next").code);
        let Block::List(list) = &doc.blocks[2] else {
            panic!()
        };
        assert!(!list.ordered);
        assert_eq!(list.items.len(), 3);
        assert!(
            matches!(&list.items[0].blocks[..], [Block::Plain(text)] if text.text.as_ref() == "Reads the manifest first")
        );
        let Block::Code(code) = &doc.blocks[3] else {
            panic!()
        };
        assert_eq!(code.lang.as_ref(), "ts");
        assert_eq!(
            code.display.text.as_ref(),
            "clamp(12, 0, 10); // 10\nclamp(-3, 0, 10); // 0"
        );
        let Block::Table(table) = &doc.blocks[4] else {
            panic!()
        };
        assert_eq!(table.rows.len(), 4);
        assert_eq!(table.rows[0][2].text.as_ref(), "Result");
        assert!(marks_of(&table.rows[3][1], "execute").code);
        assert!(table.source.starts_with("| Step |"));
        assert!(matches!(&doc.blocks[5], Block::Paragraph(_)));
    }

    #[test]
    fn whitespace_collapses_like_html() {
        let doc = parse("one\ntwo  three\\\nfour");
        let Block::Paragraph(p) = only(&doc) else {
            panic!()
        };
        assert_eq!(p.text.as_ref(), "one two three\nfour");
        assert_eq!(p.breaks.last(), Some(&(p.text.len(), true)));
        assert!(p.breaks.contains(&("one two three\n".len(), true)));
    }

    #[test]
    fn a_space_before_inline_code_stays_outside_the_pill() {
        let doc = parse("run `npm test` now");
        let Block::Paragraph(p) = only(&doc) else {
            panic!()
        };
        let code = p.spans.iter().find(|span| span.marks.code).unwrap();
        assert_eq!(&p.text[code.range.clone()], "npm test");
    }

    #[test]
    fn marks_nest() {
        let doc = parse("**bold _both_** ~~gone~~ [link](https://x.dev)");
        let Block::Paragraph(p) = only(&doc) else {
            panic!()
        };
        assert!(marks_of(p, "bold").strong);
        let both = marks_of(p, "both");
        assert!(both.strong && both.emphasis);
        assert!(marks_of(p, "gone").strike);
        let link = marks_of(p, "link").link.unwrap();
        assert_eq!(p.links[link as usize].as_ref(), "https://x.dev");
    }

    #[test]
    fn reference_links_resolve_their_definitions() {
        let doc = parse("See [the docs][docs].\n\n[docs]: https://docs.dev");
        let Block::Paragraph(p) = only(&doc) else {
            panic!()
        };
        let link = marks_of(p, "the docs").link.unwrap();
        assert_eq!(p.links[link as usize].as_ref(), "https://docs.dev");
    }

    #[test]
    fn loose_lists_keep_paragraphs_and_tight_ones_do_not() {
        let doc = parse("1. one\n\n2. two\n   - nested\n");
        let Block::List(list) = only(&doc) else {
            panic!()
        };
        assert!(list.ordered);
        assert_eq!(list.start, 1);
        assert!(matches!(list.items[0].blocks[0], Block::Paragraph(_)));
        let Block::List(nested) = &list.items[1].blocks[1] else {
            panic!("{:?}", list.items[1].blocks)
        };
        assert!(matches!(nested.items[0].blocks[0], Block::Plain(_)));
    }

    #[test]
    fn task_items_carry_their_state() {
        let doc = parse("- [x] done\n- [ ] todo\n- plain");
        let Block::List(list) = only(&doc) else {
            panic!()
        };
        let states: Vec<_> = list.items.iter().map(|item| item.checked).collect();
        assert_eq!(states, [Some(true), Some(false), None]);
    }

    #[test]
    fn github_alerts_lose_their_marker() {
        let doc = parse("> [!NOTE]\n> An alert\n\n> [!warning] lower\n> case");
        assert_eq!(doc.blocks.len(), 2);
        let Block::Alert(Alert::Note, blocks) = &doc.blocks[0] else {
            panic!("{:?}", doc.blocks[0])
        };
        assert!(matches!(&blocks[..], [Block::Paragraph(p)] if p.text.as_ref() == "An alert"));
        assert!(matches!(&doc.blocks[1], Block::Quote(_)));
    }

    #[test]
    fn code_fences_default_to_text_and_expand_tabs() {
        let doc = parse("```\n\tindented\n```\n\n```rust title=\"src/main.rs\"\nfn main() {}\n```");
        let Block::Code(plain) = &doc.blocks[0] else {
            panic!()
        };
        assert_eq!(plain.lang.as_ref(), "text");
        assert_eq!(plain.display.text.as_ref(), "    indented");
        assert_eq!(plain.raw.as_ref(), "\tindented");
        let Block::Code(rust) = &doc.blocks[1] else {
            panic!()
        };
        assert_eq!(rust.lang.as_ref(), "rust");
        assert_eq!(rust.index, 1);
        assert_eq!(rust.title.as_ref().map(|t| t.as_ref()), Some("src/main.rs"));
    }

    #[test]
    fn table_rows_pad_to_the_header() {
        let doc = parse("| a | b |\n| :-: | --: |\n| 1 |\n| 1 | 2 | 3 |");
        let Block::Table(table) = only(&doc) else {
            panic!()
        };
        assert_eq!(table.align, [Align::Center, Align::End]);
        assert!(table.rows.iter().all(|row| row.len() == 2));
        assert_eq!(table.rows[1][1].text.as_ref(), "");
        assert_eq!(table.rows[2][1].text.as_ref(), "2");
    }

    #[test]
    fn footnotes_collect_at_the_end_in_reference_order() {
        let doc = parse("A[^b] and B[^a].\n\n[^a]: second\n\n[^b]: first");
        assert_eq!(doc.blocks.len(), 2);
        let Block::Paragraph(p) = &doc.blocks[0] else {
            panic!()
        };
        assert_eq!(p.text.as_ref(), "A[1] and B[2].");
        let Block::Footnotes(list) = &doc.blocks[1] else {
            panic!()
        };
        let texts: Vec<_> = list
            .items
            .iter()
            .map(|item| match &item.blocks[0] {
                Block::Paragraph(p) | Block::Plain(p) => p.text.to_string(),
                other => format!("{other:?}"),
            })
            .collect();
        assert_eq!(texts, ["first", "second"]);
    }

    #[test]
    fn html_breaks_and_blocks_become_text() {
        let doc = parse("one<br>two\n\n<details>\n<summary>More</summary>\n\nBody\n</details>");
        let Block::Paragraph(p) = &doc.blocks[0] else {
            panic!()
        };
        assert_eq!(p.text.as_ref(), "one\ntwo");
        let Some(Block::Details(details)) = doc.blocks.get(1) else {
            panic!("{:?}", doc.blocks)
        };
        assert_eq!(details.summary.text.as_ref(), "More");
        assert!(!details.open);
        assert!(matches!(&details.blocks[..], [Block::Paragraph(p)] if p.text.as_ref() == "Body"));
    }

    #[test]
    fn details_hold_the_blocks_up_to_their_close() {
        let doc = parse("<details open>\n<summary>Why</summary>\n\n- one\n- two\n\n<details><summary>Inner</summary>x</details>\n\n</details>\n\nAfter");
        assert_eq!(doc.blocks.len(), 2, "{:?}", doc.blocks);
        let Block::Details(outer) = &doc.blocks[0] else {
            panic!()
        };
        assert!(outer.open);
        assert_eq!(outer.summary.text.as_ref(), "Why");
        assert!(matches!(outer.blocks[0], Block::List(_)));
        assert!(matches!(&outer.blocks[1], Block::Details(inner) if inner.summary.text.as_ref() == "Inner"));
        assert!(matches!(&doc.blocks[1], Block::Paragraph(p) if p.text.as_ref() == "After"));
    }

    #[test]
    fn images_show_as_media_blocks() {
        let doc = parse("![Shot](shots/a.png)\n\nSee <img src=\"b.png\" alt=\"B\" width=\"120\" height=\"80\"> here");
        let Block::Media(lone) = &doc.blocks[0] else {
            panic!("{:?}", doc.blocks)
        };
        assert_eq!((lone.alt.as_ref(), lone.src.as_ref(), lone.standalone), ("Shot", "shots/a.png", true));
        assert!(matches!(&doc.blocks[1], Block::Paragraph(p) if p.text.as_ref() == "See"));
        let Block::Media(inline) = &doc.blocks[2] else {
            panic!("{:?}", doc.blocks)
        };
        assert_eq!((inline.width, inline.height, inline.standalone), (Some(120.), Some(80.), false));
        assert!(matches!(&doc.blocks[3], Block::Paragraph(p) if p.text.as_ref() == "here"));
    }

    #[test]
    fn assistant_file_and_thread_links_are_chips() {
        let doc = parse("Edit [math.ts](src/math.ts#L4), see `src/ui/chat.rs` and [the plan](t3-thread://v1/thread_a).");
        let Block::Paragraph(p) = only(&doc) else {
            panic!()
        };
        let chips: Vec<_> = p.chips.iter().map(|c| c.icon.clone()).collect();
        assert_eq!(
            chips,
            [
                ChipIcon::File("src/math.ts".into()),
                ChipIcon::File("src/ui/chat.rs".into()),
                ChipIcon::Thread(None),
            ]
        );
        assert!(p.text.contains("math.ts:4"));
        assert!(p.links.iter().any(|l| l.as_ref() == "src/math.ts#L4"));
        // A web link stays a link, after its favicon.
        let doc = parse("[docs](https://x.dev/a.md)");
        let Block::Paragraph(p) = only(&doc) else {
            panic!()
        };
        assert_eq!(p.chips.len(), 1);
        assert_eq!(p.chips[0].icon, ChipIcon::Favicon("x.dev".into()));
        assert_eq!(p.text.as_ref(), "\u{fffc}docs");
        assert!(p.spans.iter().all(|span| span.marks.chip.is_none()));
    }

    #[test]
    fn open_fences_are_not_closed() {
        let doc = parse("```mermaid\nflowchart LR\n  A --> B\n```\n\n```mermaid\nflowchart LR");
        let closed: Vec<bool> = doc
            .blocks
            .iter()
            .filter_map(|b| match b {
                Block::Code(code) => Some(code.closed),
                _ => None,
            })
            .collect();
        assert_eq!(closed, [true, false]);
    }

    #[test]
    fn quoted_passages_are_cards() {
        let citation = super::links::Citation {
            environment_id: "env".into(),
            thread_id: "t1".into(),
            message_id: "m1".into(),
            text: "clamp".into(),
            start: 8,
            end: 13,
            prefix: "I added ".into(),
            suffix: " next".into(),
            comment: Some("why?".into()),
        };
        let doc = user(&format!("{} ok", citation.markdown()));
        assert!(matches!(&doc.blocks[0], Block::Citation(c) if **c == citation), "{:?}", doc.blocks);
        assert!(matches!(&doc.blocks[1], Block::Paragraph(p) if p.text.as_ref() == "ok"));
    }

    #[test]
    fn fence_titles() {
        assert_eq!(fence_title("title='a b.ts'").as_deref(), Some("a b.ts"));
        assert_eq!(fence_title("filename=x.rs other").as_deref(), Some("x.rs"));
        assert_eq!(
            fence_title("{1,3} src/app.tsx").as_deref(),
            Some("src/app.tsx")
        );
        assert_eq!(fence_title("showLineNumbers"), None);
    }

    #[test]
    fn rendered_text_reads_blocks_as_lines() {
        assert_eq!(
            rendered_text("## Done\n\nI added `clamp` next to `sum`.\n\n- Reads\n- Asks\n\n```ts\nclamp(1)\n```"),
            "Done\nI added clamp next to sum.\nReads\nAsks\nclamp(1)"
        );
        assert_eq!(rendered_text("a\nb"), "a\nb");
    }

    fn user(text: &str) -> Document {
        let chips = UserChips {
            skills: vec![("review".into(), "Review".into())],
            threads: vec![("thread_t3".into(), "Replay todo-list".into(), Some("replay-project".into()))],
            responses: vec![("response_m1".into(), "Done\nI added clamp".into())],
            ..UserChips::default()
        };
        parse_user(text, &chips)
    }

    fn chips_of(inline: &Inline) -> Vec<(ChipIcon, String)> {
        inline
            .chips
            .iter()
            .enumerate()
            .map(|(index, chip)| {
                let label: String = inline
                    .spans
                    .iter()
                    .filter(|s| s.marks.chip == Some(index as u16))
                    .map(|s| &inline.text[s.range.clone()])
                    .collect();
                (chip.icon.clone(), label.trim_start_matches(CHIP_ICON).to_owned())
            })
            .collect()
    }

    #[test]
    fn user_messages_draw_what_the_composer_sent_as_chips() {
        let doc = user("[math.ts](math.ts) and [README.md](docs/README.md) with $review and $nope");
        let Block::Paragraph(inline) = only(&doc) else {
            panic!("{doc:?}");
        };
        assert_eq!(
            chips_of(inline),
            [
                (ChipIcon::File("math.ts".into()), "math.ts".to_owned()),
                (ChipIcon::File("docs/README.md".into()), "README.md".to_owned()),
                (ChipIcon::Skill, "Review".to_owned()),
            ]
        );
        assert!(inline.text.ends_with("and $nope"));
        // A chip never breaks inside, so its icon stays with its label.
        let icon = inline.chips[0].at;
        assert!(!inline.breaks.iter().any(|(at, _)| *at > icon && *at < icon + 10));
        // A link labeled otherwise is a link.
        let doc = user("[see](math.ts)");
        let Block::Paragraph(inline) = only(&doc) else {
            panic!();
        };
        assert!(inline.chips.is_empty() && inline.links.len() == 1);
    }

    #[test]
    fn user_messages_keep_line_breaks_and_tildes() {
        let doc = user("one\ntwo ~x~");
        let Block::Paragraph(inline) = only(&doc) else {
            panic!();
        };
        assert_eq!(inline.text.as_ref(), "one\ntwo ~x~");
        let doc = parse("one\ntwo");
        let Block::Paragraph(inline) = only(&doc) else {
            panic!();
        };
        assert_eq!(inline.text.as_ref(), "one two");
    }

    #[test]
    fn a_reply_reads_as_a_card_above_the_text() {
        let doc = user("[Done I added clamp](t3-context://v1/response/response_m1) thanks [Replay todo-list](t3-context://v1/thread/thread_t3)");
        assert_eq!(doc.blocks.len(), 2, "{:?}", doc.blocks);
        assert!(matches!(&doc.blocks[0], Block::Reply(text, _) if text.as_ref() == "Done I added clamp"));
        let Block::Paragraph(inline) = &doc.blocks[1] else {
            panic!();
        };
        assert_eq!(
            chips_of(inline),
            [(ChipIcon::Thread(Some("replay-project".into())), "Replay todo-list".to_owned())]
        );
        assert!(inline.text.starts_with("thanks"));
    }
}
