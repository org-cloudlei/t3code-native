//! Chat markdown as the web's `ChatMarkdown` draws it (`apps/web/src/components/ChatMarkdown.tsx`,
//! `chat/MarkdownCodeBlock.tsx`, `chat/MarkdownTable.tsx` and the `.chat-markdown` rules in
//! `apps/web/src/index.css`). Each message is parsed once per text change and cached by its id; a
//! frame only rebuilds elements from the cached blocks.

mod find;
mod flow;
pub mod links;
pub(crate) mod math;
mod media;
mod mermaid;
mod parse;
pub(crate) mod syntax;
pub mod tasks;

pub use find::{FindColors, FindMarks, FindProbe};
pub use flow::Painted;
pub use links::Citation;
pub use media::Place;
pub use mermaid::{
    Layout as DiagramLayout, Palette as DiagramPalette,
    SlotRef as DiagramSlot, hash_source as diagram_key, layout as diagram_layout,
    raster as diagram_raster, rasterize_svg_image, retry as retry_diagram,
};
pub use parse::{UserChips, rendered_text};
pub use syntax::ICONS;

use crate::i18n::t;
use crate::i18n::t_jsx;
use super::popup;
use super::widgets::{Typography, lucide, tip};
use crate::theme;
use flow::{Flow, FlowFind, FlowStyle, Root, Scope};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use parse::{Alert, Align, Block, Code, Document, Inline, Item, List, Table};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::time::{Duration, Instant};

const REM: f32 = 16.;
/// `.chat-markdown p, ul, ol, blockquote, pre, .chat-markdown-table-container { margin: 0.65rem 0 }`.
const BLOCK_MARGIN: f32 = 0.65 * REM;
const HEADING_TOP: f32 = 1.25 * REM;
const HEADING_BOTTOM: f32 = 0.5 * REM;
const LIST_GUTTER: f32 = 1.25 * REM;
/// `.chat-markdown li + li`.
const ITEM_GAP: f32 = 0.25 * REM;
const FOOTNOTE_ITEM_GAP: f32 = 0.35 * REM;
/// `.chat-markdown :is(th, td) { max-width: 24rem }`.
const CELL_MAX: f32 = 24. * REM;
const CELL_PAD_X: f32 = 0.75 * REM;
const TH_PAD_Y: f32 = 0.55 * REM;
const TD_PAD_Y: f32 = 0.45 * REM;
/// `leading-snug` on `.chat-markdown-codeblock` (its size is `--font-size-code`).
const CODE_LEADING: f32 = 1.375;
const COPIED: Duration = Duration::from_millis(1200);
const MAX_DOCUMENTS: usize = 512;

/// A message's markdown. Build one per frame; the parse is reused while `text` is unchanged.
pub fn markdown(id: impl Into<SharedString>, text: &str) -> Markdown {
    let id = id.into();
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    math::enabled().hash(&mut hasher);
    let hash = hasher.finish();
    let entry = DOCUMENTS.with(|docs| docs.borrow_mut().entry(&id, text, hash, None));
    Markdown {
        id,
        entry,
        find: None,
        place: Place::default(),
        streaming: false,
        on_task: None,
    }
}

/// A user message's markdown (`UserMessageBody`): line breaks kept, and what the composer sent
/// as chips drawn as chips. The parse is reused while the text and `chips` are unchanged.
pub fn user_markdown(id: impl Into<SharedString>, text: &str, chips: &UserChips) -> Markdown {
    let id = id.into();
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    chips.hash(&mut hasher);
    math::enabled().hash(&mut hasher);
    let hash = hasher.finish();
    let entry = DOCUMENTS.with(|docs| docs.borrow_mut().entry(&id, text, hash, Some(chips)));
    Markdown {
        id,
        entry,
        find: None,
        place: Place::default(),
        streaming: false,
        on_task: None,
    }
}

/// Ticks or clears the task whose `[ ]` is at the offset (`onTaskListChange`).
pub type TaskHandler = Rc<dyn Fn(usize, bool, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Markdown {
    id: SharedString,
    entry: Rc<Entry>,
    find: Option<FindMarks>,
    place: Place,
    streaming: bool,
    on_task: Option<TaskHandler>,
}

impl Markdown {
    /// Paints thread find's matches; `None` while find is closed.
    pub fn find(mut self, marks: Option<FindMarks>) -> Self {
        self.find = marks;
        self
    }

    /// The thread the message is in, which its relative paths and media resolve in.
    pub fn place(mut self, place: Place) -> Self {
        self.place = place;
        self
    }

    /// The message is still streaming: its last open fence shows as code.
    pub fn streaming(mut self, streaming: bool) -> Self {
        self.streaming = streaming;
        self
    }

    /// Task checkboxes can be ticked, each press reporting its marker and the new state.
    pub fn on_task(mut self, handler: TaskHandler) -> Self {
        self.on_task = Some(handler);
        self
    }
}

/// Marks `ranges` (by flow order and byte range) in the message drawn under `id`, or clears the
/// mark.
pub fn set_highlight(id: &str, highlight: Option<flow::Highlight>) {
    DOCUMENTS.with(|docs| {
        let docs = docs.borrow();
        if let Some(scope) = docs
            .entries
            .get(&SharedString::from(id.to_owned()))
            .and_then(|entry| entry.scope.borrow().clone())
        {
            *scope.highlight.borrow_mut() = highlight;
        }
    })
}

/// The text and selection the last frame painted of the message drawn under `id`.
pub fn painted(id: &str) -> Option<Painted> {
    DOCUMENTS.with(|docs| {
        let docs = docs.borrow();
        let entry = docs.entries.get(&SharedString::from(id.to_owned()))?;
        let scope = entry.scope.borrow();
        scope.as_ref().map(|scope| scope.painted.borrow().clone())
    })
}

thread_local! {
    static DOCUMENTS: RefCell<Documents> = RefCell::default();
}

#[derive(Default)]
struct Documents {
    entries: HashMap<SharedString, Rc<Entry>>,
    tick: u64,
}

impl Documents {
    fn entry(
        &mut self,
        id: &SharedString,
        text: &str,
        hash: u64,
        user: Option<&UserChips>,
    ) -> Rc<Entry> {
        let parse = |text: &str| match user {
            Some(chips) => parse::parse_user(text, chips),
            None => parse::parse(text),
        };
        self.tick += 1;
        let tick = self.tick;
        if let Some(entry) = self.entries.get(id) {
            entry.used.set(tick);
            if entry.hash.get() != hash {
                entry.hash.set(hash);
                *entry.doc.borrow_mut() = Rc::new(parse(text));
                entry.columns.borrow_mut().clear();
            }
            return entry.clone();
        }
        if self.entries.len() >= MAX_DOCUMENTS {
            let oldest = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.used.get())
                .map(|(id, _)| id.clone());
            if let Some(oldest) = oldest {
                self.entries.remove(&oldest);
            }
        }
        let entry = Rc::new(Entry {
            hash: Cell::new(hash),
            doc: RefCell::new(Rc::new(parse(text))),
            scope: RefCell::default(),
            ui: RefCell::default(),
            columns: RefCell::default(),
            find: RefCell::default(),
            used: Cell::new(tick),
        });
        self.entries.insert(id.clone(), entry.clone());
        entry
    }
}

struct Entry {
    hash: Cell<u64>,
    doc: RefCell<Rc<Document>>,
    scope: RefCell<Option<Rc<Scope>>>,
    ui: RefCell<Ui>,
    columns: RefCell<HashMap<(usize, SharedString), Columns>>,
    /// Find's matches for the query last painted, flow by flow.
    find: RefCell<find::Cache>,
    used: Cell<u64>,
}

/// A table's `(min, max)` column widths, keyed by table and font family.
type Columns = Rc<Vec<(f32, f32)>>;

#[derive(Default)]
struct Ui {
    /// Code blocks whose wrap toggle differs from the `wordWrap` default (on).
    wrap: HashMap<usize, bool>,
    copied: HashMap<(Copied, usize), Instant>,
    /// Mermaid blocks showing their code (`MarkdownMermaidCodeBlock`'s "Show code").
    show_code: std::collections::HashSet<usize>,
    /// `<details>` toggled from how they were written.
    details: HashMap<usize, bool>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Copied {
    Code,
    Table,
}

impl RenderOnce for Markdown {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scope = self
            .entry
            .scope
            .borrow_mut()
            .get_or_insert_with(|| Scope::new(window, cx))
            .clone();
        let doc = self.entry.doc.borrow().clone();
        let place = self.place.clone();
        *scope.on_link.borrow_mut() = Some(Rc::new({
            let place = place.clone();
            move |url: &str, window: &mut Window, cx: &mut App| {
                media::open_link(url, &place, window, cx)
            }
        }));
        *scope.on_menu.borrow_mut() = Some(Rc::new({
            let place = place.clone();
            move |url: &str, position, window: &mut Window, cx: &mut App| {
                media::show_file_menu(url, &place, position, window, cx)
            }
        }));
        let renderer = Renderer {
            entry: self.entry.clone(),
            scope: scope.clone(),
            pal: Pal::new(window, cx),
            order: Cell::new(0),
            carry: Cell::new(0.),
            scale: window.scale_factor(),
            view: window.current_view(),
            user: doc.user,
            doc: Rc::as_ptr(&doc) as usize,
            document: doc.clone(),
            place,
            streaming: self.streaming,
            find: self.find,
            find_flow: Cell::new(0),
            find_next: Cell::new(0),
            on_task: self.on_task,
        };
        let child = renderer
            .blocks(&doc.blocks, &Ctx::default(), px(0.), window, cx)
            .into_any_element();
        Root {
            id: ElementId::Name(self.id),
            scope,
            child,
        }
    }
}

/// The colors `.chat-markdown` resolves to in the current theme.
struct Pal {
    dark: bool,
    /// `--contrast-foreground`.
    fg: Hsla,
    /// Inline code's text.
    code_fg: Hsla,
    muted: Hsla,
    /// The color the markdown inherits (`text-foreground/90` for replies).
    text: Hsla,
    border: Hsla,
    code_bg: Hsla,
    block_bg: Hsla,
    block_border: Hsla,
    header: Hsla,
    rule: Hsla,
    table_rule: Hsla,
    link: Hsla,
    accent: Hsla,
    secondary: Hsla,
    secondary_fg: Hsla,
    background: Hsla,
    /// `--muted`, the surface of media placeholders.
    muted_bg: Hsla,
    /// `text-destructive`.
    danger: Hsla,
    sans: SharedString,
    mono: SharedString,
    /// `--font-size-code`.
    code_size: f32,
}

impl Pal {
    fn new(window: &Window, cx: &App) -> Self {
        let theme = cx.theme();
        let extra = theme::extra(cx);
        let dark = theme.is_dark();
        Self {
            dark,
            fg: theme.foreground,
            code_fg: extra.inline_code_fg,
            muted: theme.muted_foreground,
            text: window.text_style().color,
            border: theme.border,
            code_bg: extra.inline_code_bg,
            block_bg: extra.code_block_bg,
            block_border: extra.code_block_border,
            header: extra.code_block_header,
            rule: if dark {
                theme.muted_foreground
            } else {
                theme.border
            },
            table_rule: theme.border.opacity(0.6),
            link: theme::extra(cx).info_foreground,
            accent: theme.accent,
            secondary: theme.secondary,
            secondary_fg: theme.secondary_foreground,
            background: theme.background,
            muted_bg: theme.muted,
            danger: theme.danger,
            sans: theme.font_family.clone(),
            mono: theme.mono_font_family.clone(),
            code_size: theme::fonts::get(cx).code_size(),
        }
    }
}

/// What a block inherits from the blocks around it.
#[derive(Clone, Default)]
struct Ctx {
    size: Option<f32>,
    color: Option<Hsla>,
    ul_depth: usize,
    ol_depth: usize,
}

impl Ctx {
    fn size(&self) -> f32 {
        self.size.unwrap_or(14.)
    }
}

struct Renderer {
    entry: Rc<Entry>,
    scope: Rc<Scope>,
    pal: Pal,
    /// The next flow's place in the message's reading order.
    order: Cell<u32>,
    /// What snapping the vertical lengths so far to device pixels has lost (see `snap`).
    carry: Cell<f32>,
    scale: f32,
    view: EntityId,
    /// `.user-message-markdown`.
    user: bool,
    /// The parse being drawn, which keys find's cached matches.
    doc: usize,
    document: Rc<Document>,
    place: Place,
    streaming: bool,
    find: Option<FindMarks>,
    /// The next searchable flow's index, and its first match's place among the message's.
    find_flow: Cell<usize>,
    find_next: Cell<usize>,
    on_task: Option<TaskHandler>,
}

/// The collapsed `(top, bottom)` margins of a block: a container without padding or a border on
/// a side shares its first or last child's margin there, as CSS margins collapse.
fn margins(block: &Block) -> (f32, f32) {
    match block {
        Block::Paragraph(_)
        | Block::Code(_)
        | Block::Table(_)
        | Block::Reply(..)
        | Block::Citation(_)
        | Block::Media(_) => (BLOCK_MARGIN, BLOCK_MARGIN),
        // `my-2`.
        Block::Details(_) => (0.5 * REM, 0.5 * REM),
        Block::Plain(_) | Block::Rule | Block::Math(_) => (0., 0.),
        Block::Group(children) => edges(children, BLOCK_MARGIN),
        Block::Heading(..) => (HEADING_TOP, HEADING_BOTTOM),
        Block::Quote(children) => edges(children, BLOCK_MARGIN),
        // `my-1`, around a title paragraph.
        Block::Alert(_, children) => (
            BLOCK_MARGIN,
            children
                .last()
                .map_or(BLOCK_MARGIN, |last| margins(last).1)
                .max(0.25 * REM),
        ),
        Block::List(list) => list_margins(list, BLOCK_MARGIN, ITEM_GAP),
        Block::Footnotes(_) => (HEADING_TOP, 0.),
    }
}

fn edges(children: &[Block], own: f32) -> (f32, f32) {
    (
        own.max(children.first().map_or(0., |b| margins(b).0)),
        own.max(children.last().map_or(0., |b| margins(b).1)),
    )
}

fn item_margins(item: &Item, first: bool, gap: f32) -> (f32, f32) {
    let (top, bottom) = edges(&item.blocks, 0.);
    (if first { top } else { top.max(gap) }, bottom)
}

fn list_margins(list: &List, own: f32, gap: f32) -> (f32, f32) {
    (
        own.max(
            list.items
                .first()
                .map_or(0., |item| item_margins(item, true, gap).0),
        ),
        own.max(
            list.items
                .last()
                .map_or(0., |item| item_margins(item, false, gap).1),
        ),
    )
}

impl Renderer {
    fn style(&self, ctx: &Ctx) -> FlowStyle {
        FlowStyle {
            size: ctx.size.map(px),
            leading: None,
            weight: None,
            color: ctx.color,
            family: None,
            wrap: true,
            align: Align::Start,
            indent: px(0.),
            mono: self.pal.mono.clone(),
            code_fg: self.pal.code_fg,
            code_bg: self.pal.code_bg,
            link: self.pal.link,
            highlights: None,
            chip_ink: Rc::default(),
            find: None,
        }
    }

    /// A flow of the message's text, which find searches.
    fn flow(&self, inline: &Inline, style: FlowStyle, tab: bool) -> Flow {
        let find = self.find.as_ref().map(|marks| {
            let index = self.find_flow.get();
            self.find_flow.set(index + 1);
            let ranges = self
                .entry
                .find
                .borrow_mut()
                .ranges(self.doc, &marks.query, index, inline);
            let first = self.find_next.get();
            self.find_next.set(first + ranges.len());
            FlowFind {
                active: marks
                    .active
                    .and_then(|active| active.checked_sub(first))
                    .filter(|active| *active < ranges.len()),
                ranges,
                colors: marks.colors,
                probe: marks.probe.clone(),
                entry: marks.entry.clone(),
            }
        });
        self.label_flow(inline, FlowStyle { find, ..style }, tab)
    }

    /// A flow of text the renderer adds (an alert's title), which find skips as the server does.
    fn label_flow(&self, inline: &Inline, style: FlowStyle, tab: bool) -> Flow {
        let order = self.order.get();
        self.order.set(order + 1);
        Flow::new(inline.clone(), style).selectable(self.scope.clone(), order, tab)
    }

    /// GPUI rounds every authored length to a device pixel, while Chrome keeps `0.65rem` at
    /// 10.4px. Rounding each vertical length with the remainder of those before it, in reading
    /// order, keeps a long message from creeping above the web's layout.
    fn snap(&self, length: f32) -> Pixels {
        let wanted = length + self.carry.get();
        let snapped = (wanted * self.scale).round() / self.scale;
        self.carry.set(wanted - snapped);
        px(snapped)
    }

    fn id(&self, name: &'static str, index: usize) -> ElementId {
        ElementId::NamedInteger(name.into(), index as u64)
    }

    /// Display math (`chat-markdown-math-display`): the SVG at `1.21em`, centered with `1em`
    /// above and below (`margin: 1em auto`) inside the wrapper's padding, scrolling sideways when
    /// it is wider than the message.
    fn display_math(&self, formula: &Rc<math::Formula>, ctx: &Ctx, window: &mut Window, cx: &mut App) -> Div {
        let em = px(math::Formula::em(ctx.size()));
        let (width, height) = (em * formula.width, em * formula.height);
        let color = ctx.color.unwrap_or(self.pal.text);
        let image = math::raster(formula, em, color, self.scale, self.view, window, cx);
        let (pad_x, pad_y) = (px(math::PAD_X), px(math::PAD_Y));
        div().w_full().px(pad_x).py(pad_y).child(
            div()
                .id(self.id("md-math", formula.range.start))
                .w_full()
                .flex()
                .overflow_x_scroll()
                .child(
                    div()
                        .relative()
                        .flex_none()
                        .mx_auto()
                        .my(em)
                        .w(width)
                        .h(height)
                        .when_some(image, |d, image| {
                            d.child(
                                img(image)
                                    .absolute()
                                    .left(-pad_x)
                                    .top(-pad_y)
                                    .w(width + pad_x * 2.)
                                    .h(height + pad_y * 2.),
                            )
                        }),
                ),
        )
    }

    /// Lays `blocks` out in a column, `indent` moving the first line of the first one.
    fn blocks(
        &self,
        blocks: &[Block],
        ctx: &Ctx,
        indent: Pixels,
        window: &mut Window,
        cx: &mut App,
    ) -> Div {
        let mut column = div().w_full().flex().flex_col();
        let mut below: Option<f32> = None;
        for (index, block) in blocks.iter().enumerate() {
            let (top, bottom) = margins(block);
            let gap = below.map_or(px(0.), |below| self.snap(below.max(top)));
            let indent = if index == 0 { indent } else { px(0.) };
            column = column.child(
                self.block(block, ctx, indent, window, cx)
                    .when(gap > px(0.), |d| d.mt(gap)),
            );
            below = Some(bottom);
        }
        column
    }

    fn block(
        &self,
        block: &Block,
        ctx: &Ctx,
        indent: Pixels,
        window: &mut Window,
        cx: &mut App,
    ) -> Div {
        match block {
            Block::Math(formula) => self.display_math(formula, ctx, window, cx),
            Block::Group(children) => self.blocks(children, ctx, indent, window, cx),
            Block::Paragraph(inline) | Block::Plain(inline) => div().child(self.flow(
                inline,
                FlowStyle {
                    indent,
                    ..self.style(ctx)
                },
                false,
            )),
            Block::Heading(level, inline) => {
                let size = match level {
                    1 => 1.25 * REM,
                    2 => 1.125 * REM,
                    3 => REM,
                    _ => 0.875 * REM,
                };
                let color = if *level == 6 {
                    self.pal.muted
                } else {
                    self.pal.fg
                };
                div().child(self.flow(
                    inline,
                    FlowStyle {
                        size: Some(px(size)),
                        leading: Some(1.3),
                        weight: Some(FontWeight::SEMIBOLD),
                        color: Some(color),
                        ..self.style(ctx)
                    },
                    false,
                ))
            }
            Block::Rule => div().w_full().h(px(1.)).bg(self.pal.rule),
            Block::Quote(children) => div()
                .border_l_2()
                .border_color(ctx.color.unwrap_or(self.pal.text).opacity(0.35))
                .pl(px(0.8 * REM))
                .child(self.blocks(children, ctx, px(0.), window, cx)),
            Block::Alert(kind, children) => self.alert(*kind, children, ctx, window, cx),
            Block::List(list) => self.list(list, ctx, ITEM_GAP, window, cx),
            Block::Footnotes(list) => {
                let ctx = Ctx {
                    size: Some(0.75 * REM),
                    color: Some(self.pal.muted),
                    ..Ctx::default()
                };
                let inner = list_margins(list, 0., FOOTNOTE_ITEM_GAP).0;
                div()
                    .border_t_1()
                    .border_color(self.pal.border)
                    .pt(self.snap(0.75 * REM + inner))
                    .child(self.list(list, &ctx, FOOTNOTE_ITEM_GAP, window, cx))
            }
            Block::Code(code) => self.code(code, ctx, window, cx),
            Block::Table(table) => self.table(table, ctx, window, cx),
            Block::Reply(text, citation) => {
                self.response_card(StyledText::new(text.clone()), citation.clone(), None)
            }
            Block::Citation(citation) => self.citation(citation, ctx),
            Block::Media(media) => div().flex().child(media::render(
                media,
                &self.document,
                &self.place,
                &self.pal,
                window,
                cx,
            )),
            Block::Details(details) => self.details(details, ctx, window, cx),
        }
    }

    /// `ResponseCard`: `rounded-lg bg-black/10 px-2.5 py-1.5 text-sm text-muted-foreground`, two
    /// lines at most; it goes to the quoted response, and a comment follows as text.
    fn response_card(
        &self,
        preview: StyledText,
        citation: Option<Rc<Citation>>,
        comment: Option<&str>,
    ) -> Div {
        let dark = self.pal.dark;
        let hover = gpui_kit::black().opacity(if dark { 0.5 } else { 0.14 });
        let card = div()
            .id(ElementId::Name(
                format!(
                    "md-response-{}",
                    citation
                        .as_ref()
                        .map_or(0, |c| { Rc::as_ptr(c) as usize })
                )
                .into(),
            ))
            .min_w_0()
            .rounded(px(8.))
            .bg(gpui_kit::black().opacity(if dark { 0.35 } else { 0.1 }))
            .px(px(10.))
            .py(px(6.))
            .tw_sm()
            .text_color(self.pal.muted)
            .line_clamp(2)
            .child(preview)
            .when_some(citation, |d, citation| {
                d.cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .on_click(move |_, window, cx| {
                        crate::ui::citation::reveal(&citation, window, cx)
                    })
            });
        div().flex().flex_col().child(card).when_some(comment, |d, comment| {
            d.child(div().mt(px(6.)).child(comment.to_owned()))
        })
    }

    /// `AssistantCitationEmbed`: the quote marked in its context, and the user's comment.
    fn citation(&self, citation: &Rc<Citation>, ctx: &Ctx) -> Div {
        let flat = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
        let mut preview = String::new();
        let mut marked = 0..0;
        if citation.whole() {
            preview = flat(&citation.text);
        } else {
            if !citation.prefix.is_empty() {
                preview.push('…');
                preview.push_str(&flat(&citation.prefix));
            }
            let quote = flat(&citation.text);
            // `flat` trims; a prefix that ended in a space keeps it before the mark.
            if citation.prefix.ends_with(char::is_whitespace) && !preview.is_empty() {
                preview.push(' ');
            }
            marked = preview.len()..preview.len() + quote.len();
            preview.push_str(&quote);
            if !citation.suffix.is_empty() {
                if citation.suffix.starts_with(char::is_whitespace) {
                    preview.push(' ');
                }
                preview.push_str(&flat(&citation.suffix));
                preview.push('…');
            }
        }
        let mark = HighlightStyle {
            color: Some(self.pal.fg),
            background_color: Some(self.pal.fg.opacity(0.12)),
            ..HighlightStyle::default()
        };
        let text = StyledText::new(preview).with_highlights(
            (!marked.is_empty()).then_some((marked, mark)),
        );
        let _ = ctx;
        self.response_card(text, Some(citation.clone()), citation.comment.as_deref())
    }

    /// `MarkdownDetails`: a disclosure row over its blocks, between hairlines.
    fn details(
        &self,
        details: &parse::Details,
        ctx: &Ctx,
        window: &mut Window,
        cx: &mut App,
    ) -> Div {
        let open = self
            .entry
            .ui
            .borrow()
            .details
            .get(&details.index)
            .copied()
            .unwrap_or(details.open);
        let entry = self.entry.clone();
        let view = self.view;
        let index = details.index;
        let summary = Flow::new(
            details.summary.clone(),
            FlowStyle {
                size: Some(px(0.875 * REM)),
                leading: Some(20. / 14.),
                weight: Some(FontWeight::MEDIUM),
                color: Some(self.pal.fg),
                ..self.style(ctx)
            },
        );
        let trigger = h_flex()
            .id(self.id("md-details", index))
            .w_full()
            .gap_2()
            .py_2()
            .cursor_pointer()
            .child(
                lucide(if open {
                    Lucide::ChevronDown
                } else {
                    Lucide::ChevronRight
                })
                .size(px(16.))
                .flex_none()
                .text_color(self.pal.muted),
            )
            .child(div().min_w_0().flex_1().child(summary))
            .on_click(move |_, _, cx| {
                entry.ui.borrow_mut().details.insert(index, !open);
                cx.notify(view);
            });
        let inner = Ctx {
            color: Some(self.pal.text.opacity(0.9)),
            ..ctx.clone()
        };
        div()
            .w_full()
            .border_t_1()
            .border_b_1()
            .border_color(self.pal.border.opacity(0.6))
            .child(trigger)
            .when(open && !details.blocks.is_empty(), |d| {
                d.child(
                    div()
                        .pb_3()
                        .pl_6()
                        .text_color(self.pal.text.opacity(0.9))
                        .child(self.blocks(&details.blocks, &inner, px(0.), window, cx)),
                )
            })
    }

    fn alert(
        &self,
        kind: Alert,
        children: &[Block],
        ctx: &Ctx,
        window: &mut Window,
        cx: &mut App,
    ) -> Div {
        let dark = self.pal.dark;
        // `GITHUB_ALERT_PRESENTATIONS`: Tailwind's -500/70 borders and -600 (dark -400) titles.
        let (label, icon, border, title) = match kind {
            Alert::Note => (
                t("Note"),
                Lucide::Info,
                0x2b7fff,
                if dark { 0x51a2ff } else { 0x155dfc },
            ),
            Alert::Tip => (
                t("Tip"),
                Lucide::Lightbulb,
                0x00bc7d,
                if dark { 0x00d492 } else { 0x009966 },
            ),
            Alert::Important => (
                t("Important"),
                Lucide::MessageSquareWarning,
                0xad46ff,
                if dark { 0xc27aff } else { 0x9810fa },
            ),
            Alert::Warning => (
                t("Warning"),
                Lucide::TriangleAlert,
                0xfe9a00,
                if dark { 0xfe9a00 } else { 0xe17100 },
            ),
            Alert::Caution => (
                t("Caution"),
                Lucide::OctagonAlert,
                0xfb2c36,
                if dark { 0xff6467 } else { 0xe7000b },
            ),
        };
        let title: Hsla = rgb(title).into();
        let line_height = ctx.size() * 1.625;
        let heading = h_flex()
            .h(px(line_height))
            .gap(px(6.))
            .text_color(title)
            .child(lucide(icon).size(px(14.)))
            .child(self.label_flow(
                &Inline::plain(label),
                FlowStyle {
                    weight: Some(FontWeight::MEDIUM),
                    color: Some(title),
                    ..self.style(ctx)
                },
                false,
            ));
        let first_gap = children
            .first()
            .map_or(0., |first| BLOCK_MARGIN.max(margins(first).0));
        div()
            .border_l_2()
            .border_color(Hsla::from(rgb(border)).opacity(0.7))
            .pl(px(12.))
            .child(heading)
            .when(!children.is_empty(), |d| {
                d.child(
                    self.blocks(children, ctx, px(0.), window, cx)
                        .mt(self.snap(first_gap)),
                )
            })
    }

    fn list(&self, list: &List, ctx: &Ctx, gap: f32, window: &mut Window, cx: &mut App) -> Div {
        let size = ctx.size();
        let line_height = size * 1.625;
        let color = ctx.color.unwrap_or(self.pal.text);
        let (gutter, space) = if list.ordered {
            self.ordered_gutter(list, size, window)
        } else {
            (LIST_GUTTER, 0.)
        };
        let inner = Ctx {
            ul_depth: ctx.ul_depth + usize::from(!list.ordered),
            ol_depth: ctx.ol_depth + usize::from(list.ordered),
            ..ctx.clone()
        };
        let mut column = div().w_full().flex().flex_col();
        let mut below: Option<f32> = None;
        for (index, item) in list.items.iter().enumerate() {
            let (top, bottom) = item_margins(item, index == 0, gap);
            let item_gap = below.map_or(px(0.), |below| self.snap(below.max(top)));
            below = Some(bottom);
            let marker: AnyElement = match item.checked {
                Some(checked) => match (item.marker, self.on_task.clone()) {
                    (Some(marker), Some(on_task)) => self.task_checkbox(checked, marker, on_task),
                    _ => self.checkbox(checked).into_any_element(),
                },
                None if list.ordered => {
                    let number = list.start as usize + index;
                    let label = match ctx.ol_depth {
                        _ if self.user => format!("{number}."),
                        0 => format!("{number}."),
                        1 => format!("{}.", alpha(number)),
                        _ => format!("{}.", roman(number)),
                    };
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .w(px(gutter - space))
                        .child(Flow::new(
                            Inline::plain(label),
                            FlowStyle {
                                align: Align::End,
                                wrap: false,
                                ..self.style(ctx)
                            },
                        ))
                        .into_any_element()
                }
                None => bullet(ctx.ul_depth, color)
                    .left(px(gutter - 16.))
                    .top(px((line_height - 5.) / 2.))
                    .into_any_element(),
            };
            // `li.task-list-item input`: the checkbox sits in the gutter with `0.35em` after it,
            // inline with the first line.
            let indent = if item.checked.is_some() {
                px(13. + 0.35 * size - gutter)
            } else {
                px(0.)
            };
            column = column.child(
                div()
                    .relative()
                    .pl(px(gutter))
                    .child(self.blocks(&item.blocks, &inner, indent, window, cx))
                    .child(marker)
                    .when(item_gap > px(0.), |d| d.mt(item_gap)),
            );
        }
        column
    }

    /// `--list-gutter`: 1.25rem, or `(digits + 2)ch` once markers need two digits; and the width
    /// of the space after the marker, which Chrome's `1. ` marker ends with.
    fn ordered_gutter(&self, list: &List, size: f32, window: &mut Window) -> (f32, f32) {
        let last = list.start as usize + list.items.len().saturating_sub(1);
        let digits = last.to_string().len().max(list.start.to_string().len());
        let text_system = window.text_system().clone();
        let font_id = text_system.resolve_font(&font(self.pal.sans.clone()));
        let advance = |c| {
            text_system
                .advance(font_id, px(size), c)
                .map_or(size * 0.5, |advance| f32::from(advance.width))
        };
        let gutter = if digits <= 1 {
            LIST_GUTTER
        } else {
            LIST_GUTTER.max((digits + 2) as f32 * advance('0'))
        };
        (gutter, advance(' '))
    }

    fn checkbox(&self, checked: bool) -> Div {
        let pal = &self.pal;
        let tone = pal.muted.opacity(0.5);
        div()
            .absolute()
            .left_0()
            .top(px(5.5))
            .size(px(13.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(2.5))
            .border_1()
            .border_color(tone)
            .when(checked, |d| {
                d.bg(tone)
                    .text_color(pal.background)
                    .child(lucide(Lucide::Check).size(px(10.)))
            })
            .when(!checked, |d| d.bg(pal.background))
    }

    /// An enabled `input[type=checkbox]`, as Chromium draws one, that ticks its task.
    fn task_checkbox(&self, checked: bool, marker: usize, on_task: TaskHandler) -> AnyElement {
        let dark = self.pal.dark;
        let (border, fill, hover, tick) = if dark {
            (rgb(0x858585), rgb(0x3b3b3b), rgb(0xacacac), rgb(0x99c8ff))
        } else {
            (rgb(0x767676), rgb(0xffffff), rgb(0x4f4f4f), rgb(0x0075ff))
        };
        let (checked_hover, mark) = if dark { (rgb(0xd1e6ff), rgb(0x3b3b3b)) } else { (rgb(0x005cc8), rgb(0xffffff)) };
        div()
            .id(("markdown-task", marker))
            .absolute()
            .left_0()
            .top(px(5.5))
            .size(px(13.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(2.5))
            .cursor_default()
            .map(|d| {
                if checked {
                    d.bg(tick)
                        .hover(move |d| d.bg(checked_hover))
                        .text_color(mark)
                        .child(lucide(Lucide::Check).size(px(10.)))
                } else {
                    d.border_1().border_color(border).bg(fill).hover(move |d| d.border_color(hover))
                }
            })
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                on_task(marker, !checked, window, cx);
            })
            .into_any_element()
    }

    fn copied(&self, kind: Copied, index: usize) -> bool {
        self.entry
            .ui
            .borrow()
            .copied
            .get(&(kind, index))
            .is_some_and(|at| at.elapsed() < COPIED)
    }

    /// Writes `text` to the clipboard and shows the check for `COPIED`.
    fn copy_handler(
        &self,
        kind: Copied,
        index: usize,
    ) -> impl Fn(String, &mut Window, &mut App) + 'static {
        let entry = self.entry.clone();
        let view = self.view;
        move |text, window, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            entry
                .ui
                .borrow_mut()
                .copied
                .insert((kind, index), Instant::now());
            cx.notify(view);
            window
                .spawn(cx, async move |cx| {
                    cx.background_executor().timer(COPIED).await;
                    let _ = cx.update(|_, cx| cx.notify(view));
                })
                .detach();
        }
    }

    /// `ui/button.tsx` at `icon-xs`: `ghost-muted`, or `secondary` while pressed.
    fn action(&self, id: ElementId, icon: Lucide, pressed: bool) -> Stateful<Div> {
        let pal = &self.pal;
        let (accent, fg, secondary) = (pal.accent, pal.fg, pal.secondary);
        div()
            .id(id)
            .size(px(24.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(8.))
            .cursor_pointer()
            .map(|d| {
                if pressed {
                    d.bg(secondary)
                        .text_color(pal.secondary_fg)
                        .hover(move |s| s.bg(secondary.opacity(0.9)))
                } else {
                    d.text_color(pal.muted)
                        .hover(move |s| s.bg(accent).text_color(fg))
                }
            })
            .child(lucide(icon).size(px(12.)))
    }

    fn code(&self, code: &Code, ctx: &Ctx, window: &mut Window, cx: &mut App) -> Div {
        let mermaid = code.lang.as_ref() == "mermaid";
        let streaming = self.streaming && !code.closed;
        let show_code = self.entry.ui.borrow().show_code.contains(&code.index);
        if mermaid && !streaming && !show_code && !code.raw.trim().is_empty() {
            return self.diagram(code, window, cx);
        }
        let toggle = (mermaid && !streaming).then(|| self.view_toggle(code.index, true));
        let pal = &self.pal;
        let wrapped = self
            .entry
            .ui
            .borrow()
            .wrap
            .get(&code.index)
            .copied()
            .unwrap_or(true);
        let plain = syntax::is_plain(&code.lang);
        let highlights = syntax::highlight(&code.lang, &code.display.text, pal.dark);
        let flow = self.flow(
            &code.display,
            FlowStyle {
                size: Some(px(pal.code_size)),
                leading: Some(CODE_LEADING),
                family: Some(pal.mono.clone()),
                color: if plain {
                    ctx.color
                } else {
                    Some(syntax::foreground(pal.dark))
                },
                wrap: wrapped,
                highlights: Some(highlights),
                ..self.style(ctx)
            },
            false,
        );
        let body = div()
            .px(px(0.9 * REM))
            .pt(self.snap(0.8 * REM))
            .pb(self.snap(0.8 * REM))
            .child(flow);
        let body: AnyElement = if wrapped {
            body.into_any_element()
        } else {
            div()
                .id(self.id("md-code-scroll", code.index))
                .w_full()
                .overflow_x_scroll()
                .restrict_scroll_to_axis()
                .flex()
                .child(body.flex_none().flex())
                .into_any_element()
        };

        let wrap_label = if wrapped {
            t("Disable line wrap")
        } else {
            t("Wrap lines")
        };
        let entry = self.entry.clone();
        let view = self.view;
        let index = code.index;
        let wrap = self
            .action(self.id("md-code-wrap", index), Lucide::TextWrap, wrapped)
            .tooltip(tip(wrap_label))
            .on_click(move |_, _, cx| {
                entry.ui.borrow_mut().wrap.insert(index, !wrapped);
                cx.notify(view);
            });
        let copied = self.copied(Copied::Code, index);
        let copy_text = code.raw.clone();
        let copy = self.copy_handler(Copied::Code, index);
        let copy = self
            .action(
                self.id("md-code-copy", index),
                if copied { Lucide::Check } else { Lucide::Copy },
                false,
            )
            .tooltip(tip(if copied { t("Copied") } else { t("Copy code") }))
            .on_click(move |_, window, cx| copy(copy_text.to_string(), window, cx));

        let header = h_flex()
            .justify_between()
            .gap_2()
            .pt(px(6.))
            .pr(px(6.))
            .pl(px(12.))
            .text_color(pal.header)
            .child(self.code_title(code))
            .child(
                h_flex()
                    .gap(px(2.))
                    .child(wrap)
                    .children(toggle)
                    .child(copy),
            );
        div()
            .w_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(px(8.))
            .border_1()
            .border_color(pal.block_border)
            .bg(pal.block_bg)
            .child(header)
            .child(body)
    }

    /// `MarkdownMermaidCodeBlock`'s view toggle: "Show code" over the diagram, "Show diagram"
    /// over its code.
    fn view_toggle(&self, index: usize, showing_code: bool) -> Stateful<Div> {
        let entry = self.entry.clone();
        let view = self.view;
        self.action(
            self.id("md-mermaid-toggle", index),
            if showing_code {
                Lucide::Workflow
            } else {
                Lucide::Code
            },
            false,
        )
        .tooltip(tip(if showing_code {
            t("Show diagram")
        } else {
            t("Show code")
        }))
        .on_click(move |_, _, cx| {
            let mut ui = entry.ui.borrow_mut();
            if !ui.show_code.remove(&index) {
                ui.show_code.insert(index);
            }
            cx.notify(view);
        })
    }

    /// `MermaidDiagram` in `MarkdownCodeBlock`'s diagram frame: the view toggle and copy over the
    /// drawn diagram, which expands into the image viewer.
    fn diagram(&self, code: &Code, window: &mut Window, cx: &mut App) -> Div {
        let pal = &self.pal;
        let index = code.index;
        let copied = self.copied(Copied::Code, index);
        let copy_text = code.raw.clone();
        let copy = self.copy_handler(Copied::Code, index);
        let copy = self
            .action(
                self.id("md-code-copy", index),
                if copied { Lucide::Check } else { Lucide::Copy },
                false,
            )
            .tooltip(tip(if copied { t("Copied") } else { t("Copy code") }))
            .on_click(move |_, window, cx| copy(copy_text.to_string(), window, cx));
        let header = h_flex()
            .justify_end()
            .gap(px(2.))
            .pt(px(6.))
            .pr(px(6.))
            .child(self.view_toggle(index, false))
            .child(copy);
        let source = code.raw.to_string();
        let body: AnyElement = match mermaid::layout(&source, self.view, window, cx) {
            mermaid::SlotRef::Pending => {
                // `<pre className="invisible">{code}</pre>` holds the code's height.
                let lines = source.trim_end().lines().count().max(1) as f32;
                div()
                    .h(self.snap(lines * self.pal.code_size * CODE_LEADING))
                    .into_any_element()
            }
            mermaid::SlotRef::Failed(failure) => self.diagram_error(&failure, &source, index),
            mermaid::SlotRef::Ready(layout) => {
                let key = mermaid::hash_source(&source);
                let scale = self.scale;
                let raster = mermaid::raster(
                    &layout,
                    key,
                    mermaid::Palette::new(cx),
                    (layout.width * scale).round() as u32,
                    (layout.height * scale).round() as u32,
                    self.view,
                    window,
                    cx,
                );
                let aspect = layout.width.max(1.) / layout.height.max(1.);
                let expand = layout.clone();
                div()
                    .id(self.id("md-mermaid", index))
                    .w_full()
                    .flex()
                    .justify_center()
                    .cursor_pointer()
                    .child(
                        div()
                            .w(px(layout.width))
                            .max_w_full()
                            .map(|mut d| {
                                d.style().aspect_ratio = Some(aspect);
                                d
                            })
                            .when_some(raster, |d, raster| d.child(img(raster).size_full())),
                    )
                    .on_click(move |_, window, cx| {
                        crate::ui::media::viewer::open(
                            crate::ui::media::Preview {
                                items: vec![crate::ui::media::Item {
                                    name: t("Mermaid diagram").into(),
                                    kind: crate::ui::media::Kind::Diagram(expand.clone(), key),
                                    vector: true,
                                    snapshot: None,
                                    original_url: None,
                                }],
                                index: 0,
                            },
                            window,
                            cx,
                        )
                    })
                    .into_any_element()
            }
        };
        let _ = pal;
        div()
            .w_full()
            .flex()
            .flex_col()
            .border_1()
            .border_color(gpui_kit::transparent_black())
            .child(header)
            .child(div().w_full().overflow_hidden().child(body))
    }

    /// `DiagramError`: the reason in the destructive color, Retry when the renderer itself failed,
    /// and the source.
    fn diagram_error(&self, failure: &mermaid::Failure, source: &str, index: usize) -> AnyElement {
        let pal = &self.pal;
        let retry_source = source.to_owned();
        let view = self.view;
        let accent = pal.accent;
        v_flex()
            .child(
                h_flex()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .tw_xs()
                            .text_color(pal.danger)
                            // A `<p>`: the message's line breaks read as spaces.
                            .child(crate::i18n::t_text(
                                "Unable to render diagram: {1}",
                                // The renderer's own errors pass through; its fixed fallbacks translate.
                                &[&t(&failure.message).split_whitespace().collect::<Vec<_>>().join(" ")],
                                None,
                            )),
                    )
                    .when(failure.load, |d| {
                        d.child(
                            div()
                                .id(self.id("md-mermaid-retry", index))
                                .h(px(24.))
                                .px(px(7.))
                                .flex()
                                .items_center()
                                .rounded(px(8.))
                                .tw_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(pal.fg)
                                .cursor_pointer()
                                .hover(move |s| s.bg(accent))
                                .child(t_jsx("Retry"))
                                .on_click(move |_, _, cx| {
                                    mermaid::retry(&retry_source, cx);
                                    cx.notify(view);
                                }),
                        )
                    }),
            )
            .child(
                div()
                    .mt_2()
                    .font_family(pal.mono.clone())
                    .tw_xs()
                    .whitespace_normal()
                    .child(source.to_owned()),
            )
            .into_any_element()
    }

    /// `MarkdownCodeBlockTitleContent`: the fence's file name, the language's icon, or its name.
    fn code_title(&self, code: &Code) -> AnyElement {
        let dark = self.pal.dark;
        let label = || {
            div()
                .min_w_0()
                .font_family(self.pal.mono.clone())
                .tw_2xs()
                .truncate()
        };
        if let Some(title) = &code.title {
            let extension = title.rsplit_once('.').map(|(_, ext)| ext).unwrap_or("");
            return h_flex()
                .min_w_0()
                .gap(px(6.))
                .when_some(
                    syntax::language_icon(extension, dark),
                    |d, (icon, color)| {
                        d.child(svg().path(icon).size(px(14.)).flex_none().text_color(color))
                    },
                )
                .child(label().child(title.clone()))
                .into_any_element();
        }
        match syntax::language_icon(&code.lang, dark) {
            Some((icon, color)) => div()
                .id(self.id("md-code-language", code.index))
                .flex_none()
                .tooltip(tip(code.lang.clone()))
                .child(svg().path(icon).size(px(14.)).text_color(color))
                .into_any_element(),
            None => label().child(code.lang.clone()).into_any_element(),
        }
    }

    fn table(&self, table: &Table, ctx: &Ctx, window: &mut Window, cx: &mut App) -> Div {
        let columns = self.columns(table, ctx, window);
        let count = columns.len();
        let min_width: f32 = columns.iter().map(|(min, _)| min).sum();
        let mut body = div().w_full().min_w(px(min_width)).flex().flex_col();
        for (row_index, row) in table.rows.iter().enumerate() {
            let header = row_index == 0;
            let pad = if header { TH_PAD_Y } else { TD_PAD_Y };
            let (top, bottom) = (self.snap(pad), self.snap(pad));
            let mut line = div()
                .w_full()
                .flex()
                .border_b_1()
                .border_color(self.pal.table_rule);
            for (column, cell) in row.iter().enumerate() {
                let (min, max) = columns[column];
                let style = FlowStyle {
                    size: Some(px(0.875 * REM)),
                    weight: header.then_some(FontWeight::SEMIBOLD),
                    align: table.align[column],
                    ..self.style(ctx)
                };
                // CSS auto table layout as flex factors: columns share space past their widest
                // content by that width, and give up what they have past their narrowest.
                let mut cell_box = div()
                    .min_w(px(min))
                    .flex_basis(px(max))
                    .pl(px(if column == 0 { 0. } else { CELL_PAD_X }))
                    .pr(px(if column + 1 == count { 0. } else { CELL_PAD_X }))
                    .pt(top)
                    .pb(bottom)
                    .child(self.flow(cell, style, column > 0));
                cell_box.style().flex_grow = Some(max);
                cell_box.style().flex_shrink = Some(if max > 0. { (max - min) / max } else { 0. });
                line = line.child(cell_box);
            }
            body = body.child(line);
        }
        div()
            .w_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .id(self.id("md-table", table.index))
                    .w_full()
                    .overflow_x_scroll()
                    .restrict_scroll_to_axis()
                    .child(body),
            )
            .child(
                h_flex()
                    .mt(px(2.))
                    .mx(px(-4.))
                    .justify_end()
                    .child(self.table_copy(table, cx)),
            )
    }

    fn columns(&self, table: &Table, ctx: &Ctx, window: &mut Window) -> Columns {
        let key = (table.index, self.pal.sans.clone());
        if let Some(columns) = self.entry.columns.borrow().get(&key) {
            return columns.clone();
        }
        let count = table.align.len();
        let mut columns = vec![(0f32, 0f32); count];
        for (row_index, row) in table.rows.iter().enumerate() {
            for (column, cell) in row.iter().enumerate() {
                let style = FlowStyle {
                    size: Some(px(0.875 * REM)),
                    weight: (row_index == 0).then_some(FontWeight::SEMIBOLD),
                    ..self.style(ctx)
                };
                let (min, max) = flow::intrinsic_widths(cell, &style, window);
                let pad = if column == 0 { 0. } else { CELL_PAD_X }
                    + if column + 1 == count { 0. } else { CELL_PAD_X };
                columns[column].0 = columns[column].0.max(f32::from(min) + pad);
                columns[column].1 = columns[column].1.max(f32::from(max) + pad);
            }
        }
        for (min, max) in &mut columns {
            *max = max.min(CELL_MAX.max(*min)).max(*min);
        }
        let columns = Rc::new(columns);
        self.entry.columns.borrow_mut().insert(key, columns.clone());
        columns
    }

    /// `MarkdownTable`'s copy menu.
    fn table_copy(&self, table: &Table, cx: &App) -> impl IntoElement {
        let copied = self.copied(Copied::Table, table.index);
        let button = self
            .action(
                self.id("md-table-copy", table.index),
                if copied { Lucide::Check } else { Lucide::Copy },
                false,
            )
            .tooltip(tip(if copied { t("Copied") } else { t("Copy table") }));
        let cells: Rc<Vec<Vec<String>>> = Rc::new(
            table
                .rows
                .iter()
                .map(|row| row.iter().map(|cell| cell.text.to_string()).collect())
                .collect(),
        );
        let source = table.source.clone();
        let align = table.align.clone();
        let copy = Rc::new(self.copy_handler(Copied::Table, table.index));
        let _ = cx;
        Popover::new(self.id("md-table-menu", table.index))
            .appearance(false)
            .anchor(Anchor::TopRight)
            .trigger(popup::trigger(button))
            .content(move |_, _, cx| {
                let popover = cx.entity();
                let formats: [(String, String); 4] = [
                    (t_jsx("Copy as Markdown"), source.trim().to_owned()),
                    (t_jsx("Copy as CSV"), table_csv(&cells)),
                    (t_jsx("Copy as HTML"), table_html(&cells)),
                    (t_jsx("Copy for chat apps"), table_for_chat(&cells, &align)),
                ];
                let mut menu = popup::menu(cx);
                for (index, (label, text)) in formats.into_iter().enumerate() {
                    let copy = copy.clone();
                    let popover = popover.clone();
                    menu = menu.child(
                        popup::item(
                            ElementId::NamedInteger("md-table-format".into(), index as u64),
                            cx,
                        )
                        .child(label)
                        .on_click(move |_, window, cx| {
                            copy(text.clone(), window, cx);
                            popover.update(cx, |p, cx| p.dismiss(window, cx));
                        }),
                    );
                }
                menu
            })
    }
}

/// A list marker: `disc`, then `circle` for `ul ul`, then `square`.
fn bullet(depth: usize, color: Hsla) -> Div {
    let dot = div().absolute().size(px(5.));
    match depth {
        0 => dot.rounded_full().bg(color),
        1 => dot.rounded_full().border_1().border_color(color),
        _ => dot.bg(color),
    }
}

fn alpha(mut number: usize) -> String {
    let mut out = Vec::new();
    while number > 0 {
        number -= 1;
        out.push(b'a' + (number % 26) as u8);
        number /= 26;
    }
    out.reverse();
    String::from_utf8(out).unwrap_or_default()
}

fn roman(mut number: usize) -> String {
    const NUMERALS: [(usize, &str); 13] = [
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ];
    let mut out = String::new();
    for (value, numeral) in NUMERALS {
        while number >= value {
            out.push_str(numeral);
            number -= value;
        }
    }
    out
}

fn table_csv(rows: &[Vec<String>]) -> String {
    let cell = |value: &str| {
        let value = value.split_whitespace().collect::<Vec<_>>().join(" ");
        if value.contains([',', '"', '\n']) {
            format!("\"{}\"", value.replace('"', "\"\""))
        } else {
            value
        }
    };
    rows.iter()
        .map(|row| {
            row.iter()
                .map(|value| cell(value))
                .collect::<Vec<_>>()
                .join(",")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn table_html(rows: &[Vec<String>]) -> String {
    let escape = |value: &str| {
        value
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    let mut out = String::from("<table>\n");
    for (index, row) in rows.iter().enumerate() {
        let tag = if index == 0 { "th" } else { "td" };
        if index == 0 {
            out.push_str("<thead>\n");
        } else if index == 1 {
            out.push_str("<tbody>\n");
        }
        out.push_str("<tr>");
        for value in row {
            out.push_str(&format!("<{tag}>{}</{tag}>", escape(value)));
        }
        out.push_str("</tr>\n");
        if index == 0 {
            out.push_str("</thead>\n");
        }
    }
    if rows.len() > 1 {
        out.push_str("</tbody>\n");
    }
    out.push_str("</table>");
    out
}

/// `serializeTableElementForChat`: the cells padded into columns inside a code fence.
fn table_for_chat(rows: &[Vec<String>], align: &[Align]) -> String {
    let width = |value: &str| value.chars().count();
    let columns = align.len();
    let widths: Vec<usize> = (0..columns)
        .map(|column| {
            rows.iter()
                .map(|row| row.get(column).map_or(0, |v| width(v)))
                .max()
                .unwrap_or(0)
                .max(1)
        })
        .collect();
    let line = |row: &[String]| {
        (0..columns)
            .map(|column| {
                let value = row.get(column).map_or("", String::as_str);
                let gap = widths[column] - width(value);
                match align[column] {
                    Align::End => format!("{}{value}", " ".repeat(gap)),
                    Align::Center => {
                        let left = gap / 2;
                        format!("{}{value}{}", " ".repeat(left), " ".repeat(gap - left))
                    }
                    Align::Start => format!("{value}{}", " ".repeat(gap)),
                }
            })
            .collect::<Vec<_>>()
            .join("  ")
            .trim_end()
            .to_owned()
    };
    let mut lines = Vec::new();
    if let Some((header, body)) = rows.split_first() {
        lines.push(line(header));
        lines.push(
            widths
                .iter()
                .map(|w| "-".repeat(*w))
                .collect::<Vec<_>>()
                .join("  "),
        );
        lines.extend(body.iter().map(|row| line(row)));
    }
    let aligned = lines.join("\n");
    let mut fence = String::from("```");
    while aligned.contains(&fence) {
        fence.push('`');
    }
    format!("{fence}\n{aligned}\n{fence}")
}

#[cfg(test)]
mod tests {
    use super::parse::{self, Align, Block};
    use super::{
        BLOCK_MARGIN, HEADING_BOTTOM, HEADING_TOP, ITEM_GAP, alpha, item_margins, list_margins,
        margins, markdown, roman, table_csv, table_for_chat, table_html,
    };
    use std::rc::Rc;

    fn blocks(source: &str) -> Vec<Block> {
        parse::parse(source).blocks
    }

    #[test]
    fn margins_collapse_like_css() {
        let doc = blocks("# Title\n\ntext\n\n- a\n- b\n\n1. one\n\n2. two");
        assert_eq!(margins(&doc[0]), (HEADING_TOP, HEADING_BOTTOM));
        assert_eq!(margins(&doc[1]), (BLOCK_MARGIN, BLOCK_MARGIN));
        assert_eq!(margins(&doc[2]), (BLOCK_MARGIN, BLOCK_MARGIN));
        let Block::List(loose) = &doc[3] else {
            panic!()
        };
        // A loose item's paragraph margin shows between items instead of `li + li`'s 0.25rem.
        assert_eq!(
            item_margins(&loose.items[1], false, ITEM_GAP).0,
            BLOCK_MARGIN
        );
        let Block::List(tight) = &doc[2] else {
            panic!()
        };
        assert_eq!(item_margins(&tight.items[1], false, ITEM_GAP).0, ITEM_GAP);
    }

    #[test]
    fn nested_lists_keep_their_own_margin() {
        let doc = blocks("- a\n  - b\n- c");
        let Block::List(list) = &doc[0] else { panic!() };
        let Block::List(nested) = &list.items[0].blocks[1] else {
            panic!()
        };
        assert_eq!(
            list_margins(nested, BLOCK_MARGIN, ITEM_GAP),
            (BLOCK_MARGIN, BLOCK_MARGIN)
        );
        assert_eq!(
            item_margins(&list.items[0], true, ITEM_GAP),
            (0., BLOCK_MARGIN)
        );
    }

    #[test]
    fn markers_count_like_css() {
        assert_eq!(alpha(1), "a");
        assert_eq!(alpha(27), "aa");
        assert_eq!(roman(4), "iv");
        assert_eq!(roman(1994), "mcmxciv");
    }

    #[test]
    fn tables_copy_in_every_format() {
        let rows = vec![
            vec!["Step".to_owned(), "Result".to_owned()],
            vec!["Read".to_owned(), "1, file".to_owned()],
        ];
        assert_eq!(table_csv(&rows), "Step,Result\nRead,\"1, file\"");
        assert!(table_html(&rows).contains("<th>Step</th>"));
        assert_eq!(
            table_for_chat(&rows, &[Align::Start, Align::End]),
            "```\nStep   Result\n----  -------\nRead  1, file\n```"
        );
    }

    #[test]
    fn a_changed_text_reparses_and_an_unchanged_one_does_not() {
        let first = markdown("test-doc", "one");
        let doc = first.entry.doc.borrow().clone();
        let again = markdown("test-doc", "one");
        assert!(Rc::ptr_eq(&doc, &again.entry.doc.borrow()));
        let changed = markdown("test-doc", "two");
        assert!(!Rc::ptr_eq(&doc, &changed.entry.doc.borrow()));
        assert!(Rc::ptr_eq(&first.entry, &changed.entry));
    }
}
