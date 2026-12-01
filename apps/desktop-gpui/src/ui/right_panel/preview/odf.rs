//! `openDocument`: OpenDocument text and slides as the document pages' HTML, and spreadsheets as
//! their cell values. Hidden text, hidden sheets, rows and columns stay out, as Writer and Calc
//! hide them; pictures come along as data URLs.

use super::archive::Archive;
use super::pages::{self, Document};
use super::table::{Cells, TablePreview};
use super::xml::{XmlNode, decode, escape, find, parse, repeat, text};
use crate::model::file_preview::format_size;
use crate::ui::widgets::Typography;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::collections::HashMap;

const MAX_ROWS: usize = 500;
const MAX_COLUMNS: usize = 50;
const MAX_MARKUP: usize = 8 * 1024 * 1024;
const MAX_IMAGE: usize = 4 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    Sheets,
    Slides,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Sheet {
    pub name: Option<String>,
    pub rows: Vec<Vec<String>>,
    pub truncated: bool,
    pub columns: usize,
    /// The sheet positions of the rows and columns shown, when some are hidden.
    pub row_indexes: Option<Vec<usize>>,
    pub column_indexes: Option<Vec<usize>>,
}

pub enum Opened {
    Pages(Vec<(Option<String>, Document)>),
    Sheets(Vec<Sheet>),
}

struct Converter<'a> {
    archive: &'a Archive,
    unlocked: &'a HashMap<String, Vec<u8>>,
    styles: HashMap<String, &'a XmlNode>,
    notes: Vec<String>,
    markup: usize,
}

/// `odfListStart`.
fn list_start(node: Option<&XmlNode>) -> Option<i64> {
    let start = node?.attr("text:start-value")?.trim();
    let value: i64 = start.parse().ok()?;
    (0..=2_147_483_647).contains(&value).then_some(value)
}

/// `odfFieldHidden`: only a literal condition decides.
fn field_hidden(field: &XmlNode) -> Option<bool> {
    let condition = field.attr("text:condition").unwrap_or("").trim();
    let condition = condition.strip_prefix("ooow:").unwrap_or(condition).trim();
    if condition.is_empty() || condition.eq_ignore_ascii_case("false") {
        return Some(false);
    }
    if condition.eq_ignore_ascii_case("true") {
        return Some(true);
    }
    condition.parse::<f64>().ok().map(|value| value != 0.)
}

fn own_fields(parent: &XmlNode) -> Vec<&XmlNode> {
    parent
        .children
        .iter()
        .flat_map(|child| match child.name.as_str() {
            "text:hidden-paragraph" => vec![child],
            "text:p" | "text:h" => Vec::new(),
            _ => own_fields(child),
        })
        .collect()
}

const DROPPED: &[&str] = &[
    "office:annotation",
    "presentation:notes",
    "svg:title",
    "svg:desc",
    "text:tracked-changes",
    "office:scripts",
    "draw:object",
    "draw:object-ole",
    "text:table-of-content-source",
    "text:illustration-index-source",
    "text:table-index-source",
    "text:object-index-source",
    "text:user-index-source",
    "text:alphabetical-index-source",
    "text:bibliography-source",
    "table:covered-table-cell",
];

impl<'a> Converter<'a> {
    fn bounded(&mut self, value: String) -> Result<String, &'static str> {
        self.reserve(value.len())?;
        Ok(value)
    }

    fn reserve(&mut self, size: usize) -> Result<(), &'static str> {
        self.markup += size;
        if self.markup > MAX_MARKUP {
            return Err("The rendered document is too large to preview.");
        }
        Ok(())
    }

    /// `odfStyleHidden`.
    fn style_hidden(&self, family: &str, name: &str) -> Option<bool> {
        let mut style = self
            .styles
            .get(&format!("auto\n{family}\n{name}"))
            .or_else(|| self.styles.get(&format!("common\n{family}\n{name}")))
            .copied();
        let mut seen: Vec<*const XmlNode> = Vec::new();
        while let Some(current) = style {
            if seen.contains(&(current as *const _)) {
                break;
            }
            seen.push(current);
            if let Some(display) = find(current, "style:text-properties", None)
                .first()
                .and_then(|p| p.attr("text:display"))
            {
                return Some(display.trim() == "none");
            }
            let parent = current.attr("style:parent-style-name").unwrap_or("");
            style = self.styles.get(&format!("common\n{family}\n{parent}")).copied();
        }
        None
    }

    /// `imageData`.
    fn image(&self, href: &str) -> String {
        use base64::Engine;
        let path = href.trim_start_matches("./");
        let mime = match path.rsplit('.').next().map(str::to_ascii_lowercase).as_deref() {
            Some("png") => "png",
            Some("jpg" | "jpeg") => "jpeg",
            Some("gif") => "gif",
            Some("webp") => "webp",
            _ => return String::new(),
        };
        match part(self.archive, self.unlocked, path) {
            Some(bytes) if bytes.len() <= MAX_IMAGE => format!(
                "data:image/{mime};base64,{}",
                base64::engine::general_purpose::STANDARD.encode(bytes)
            ),
            _ => String::new(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn html(
        &mut self,
        node: &XmlNode,
        image_alt: &str,
        in_repeated_row: bool,
        list: (&str, usize),
        in_ordered_list: bool,
        list_ends: &mut HashMap<String, i64>,
        hidden: bool,
    ) -> Result<String, &'static str> {
        let name = node.name.as_str();
        if hidden
            && matches!(
                name,
                "#text" | "text:s" | "text:tab" | "text:line-break" | "text:note" | "draw:image"
            )
        {
            return Ok(String::new());
        }
        match name {
            "#text" => return self.bounded(escape(&node.text)),
            "text:s" | "text:tab" => {
                let spaces = if name == "text:tab" {
                    "&#9;".to_owned()
                } else {
                    " ".repeat(repeat(node.attr("text:c"), 100))
                };
                return self.bounded(format!("<span data-odf-whitespace>{spaces}</span>"));
            }
            "text:line-break" => return self.bounded("<br>".into()),
            "text:hidden-text" => {
                let value = node.attr("text:string-value");
                match field_hidden(node) {
                    Some(true) => return Ok(String::new()),
                    Some(false) if value.is_some() => {
                        return if hidden {
                            Ok(String::new())
                        } else {
                            self.bounded(escape(value.unwrap_or_default()))
                        };
                    }
                    _ => {}
                }
            }
            "text:p" | "text:h" => {
                let fields = own_fields(node);
                if !fields.is_empty() && fields.iter().all(|f| field_hidden(f) == Some(true)) {
                    return Ok(String::new());
                }
            }
            "text:note" => {
                let citation: String = find(node, "text:note-citation", Some("text:note-body"))
                    .into_iter()
                    .map(text)
                    .collect();
                let mark = format!("<sup>{}</sup>", escape(&citation));
                let body = find(node, "text:note-body", None).first().copied();
                let html = match body {
                    Some(body) => self
                        .html(body, "", false, ("", 0), false, &mut HashMap::new(), false)?
                        .trim_start()
                        .to_owned(),
                    None => String::new(),
                };
                let note = match html.strip_prefix("<p>") {
                    Some(rest) => format!("<p>{mark}{rest}"),
                    None => format!("<p>{mark}</p>{html}"),
                };
                self.reserve(mark.len())?;
                self.notes.push(note);
                return Ok(mark);
            }
            "draw:image" => {
                let src = self.image(node.attr("xlink:href").unwrap_or(""));
                return if src.is_empty() {
                    Ok(String::new())
                } else {
                    self.bounded(format!("<img src=\"{src}\" alt=\"{}\">", escape(image_alt)))
                };
            }
            _ => {}
        }
        if DROPPED.contains(&name)
            || (name == "text:section" && node.attr("text:display").map(str::trim) == Some("none"))
            || matches!(node.attr("drawooo:display").map(str::trim), Some("none" | "printer"))
        {
            return Ok(String::new());
        }
        let child_alt = if name == "draw:frame" {
            ["svg:title", "svg:desc"]
                .iter()
                .filter_map(|tag| node.children.iter().find(|c| c.name == *tag))
                .map(|c| text(c).trim().to_owned())
                .filter(|t| !t.is_empty())
                .collect::<Vec<_>>()
                .join(" ")
        } else {
            String::new()
        };
        let paragraph = name == "text:p" || name == "text:h";
        let child_hidden = if name == "text:span" || paragraph {
            self.style_hidden(
                if paragraph { "paragraph" } else { "text" },
                node.attr("text:style-name").unwrap_or(""),
            )
            .unwrap_or(hidden)
        } else {
            hidden
        };
        let repeated_row = if name == "table:table-row" {
            node.attr("table:number-rows-repeated")
                .and_then(|v| v.trim().parse::<usize>().ok())
                .is_some_and(|n| n > 1)
        } else {
            in_repeated_row
        };
        let list_style_name = node.attr("text:style-name").filter(|s| !s.is_empty());
        let next_list: (String, usize) = match name {
            "text:list" => (list_style_name.unwrap_or(list.0).to_owned(), list.1 + 1),
            "text:list-item" | "text:list-header" => (list.0.to_owned(), list.1),
            _ => (String::new(), 0),
        };
        let numbering = if name == "text:list" {
            self.styles.get(&next_list.0).and_then(|style| {
                style.children.iter().find(|level| {
                    level.name == "text:list-level-style-number"
                        && level.attr("text:level") == Some(next_list.1.to_string().as_str())
                        && level.attr("style:num-format").is_some_and(|f| !f.is_empty())
                })
            })
        } else {
            None
        };
        let mut children = String::new();
        for child in &node.children {
            children.push_str(&self.html(
                child,
                &child_alt,
                repeated_row,
                (&next_list.0, next_list.1),
                numbering.is_some(),
                list_ends,
                child_hidden,
            )?);
        }
        if paragraph && child_hidden && children.is_empty() {
            return Ok(String::new());
        }
        let level = if name == "text:h" {
            node.attr("text:outline-level").and_then(|l| l.trim().parse::<usize>().ok())
        } else {
            None
        };
        let tag = match (level, name) {
            (Some(level), _) if level >= 1 => format!("h{}", level.min(6)),
            (_, "text:p") => "p".into(),
            (_, "text:h") => "h2".into(),
            (_, "text:span") => "span".into(),
            (_, "text:list") => if numbering.is_some() { "ol" } else { "ul" }.into(),
            (_, "text:list-item") => "li".into(),
            (_, "table:table") => "table".into(),
            (_, "table:table-row") => "tr".into(),
            (_, "table:table-cell") => "td".into(),
            (_, "text:ruby") => "ruby".into(),
            (_, "text:ruby-text") => "rt".into(),
            _ => return Ok(children),
        };
        if tag == "span" && child_hidden {
            return Ok(children);
        }
        let count = match tag.as_str() {
            "tr" => repeat(node.attr("table:number-rows-repeated"), MAX_ROWS),
            "td" => repeat(node.attr("table:number-columns-repeated"), MAX_COLUMNS),
            _ => 1,
        };
        let style_key = format!("{}\n{}", next_list.0, next_list.1);
        let continue_key = node.attr("text:continue-list").map(str::to_owned).or_else(|| {
            (node.attr("text:continue-numbering") == Some("true")).then(|| style_key.clone())
        });
        let continued = numbering
            .and(continue_key.as_ref())
            .and_then(|key| list_ends.get(key).copied());
        let start = match continued {
            Some(end) => Some(end + 1),
            None => list_start(if tag == "li" && in_ordered_list { Some(node) } else { numbering }),
        };
        if numbering.is_some() {
            let mut last = start.unwrap_or(1) - 1;
            for item in node.children.iter().filter(|c| c.name == "text:list-item") {
                last = list_start(Some(item)).unwrap_or(last + 1);
            }
            list_ends.insert(style_key, last);
            if let Some(id) = node.attr("xml:id") {
                list_ends.insert(id.to_owned(), last);
            }
        }
        let mut attributes = match start {
            Some(start) => format!(" {}=\"{start}\"", if tag == "ol" { "start" } else { "value" }),
            None => String::new(),
        };
        let format = numbering.and_then(|n| n.attr("style:num-format")).unwrap_or("");
        if matches!(format, "a" | "A" | "i" | "I") {
            attributes.push_str(&format!(" type=\"{format}\""));
        }
        if tag == "td" && count == 1 {
            for (attr_name, attr, max) in [
                ("colspan", "table:number-columns-spanned", MAX_COLUMNS),
                ("rowspan", "table:number-rows-spanned", if repeated_row { 1 } else { MAX_ROWS }),
            ] {
                if let Some(span) = node.attr(attr).and_then(|v| v.trim().parse::<usize>().ok())
                    && max > 1
                    && span > 1
                {
                    attributes.push_str(&format!(" {attr_name}=\"{}\"", span.min(max)));
                }
            }
        }
        let markup = format!("<{tag}{attributes}>{children}</{tag}>");
        self.reserve((count * markup.len()).saturating_sub(children.len()))?;
        Ok(markup.repeat(count))
    }
}

/// A part's bytes, decrypted when the manifest encrypted it.
fn part(archive: &Archive, unlocked: &HashMap<String, Vec<u8>>, path: &str) -> Option<Vec<u8>> {
    if let Some(bytes) = unlocked.get(path) {
        return Some(bytes.clone());
    }
    let entry = archive.entries.iter().find(|e| e.path == path)?;
    archive.read(entry).ok()
}

/// `odsCellText`: a cell's paragraphs without its notes or drawings.
fn cell_text(cell: &XmlNode) -> String {
    fn without_drawings(node: &XmlNode) -> Option<XmlNode> {
        if node.name.starts_with("draw:") {
            return None;
        }
        Some(XmlNode {
            children: node.children.iter().filter_map(without_drawings).collect(),
            ..node.clone()
        })
    }
    let paragraphs: Vec<String> = cell
        .children
        .iter()
        .filter(|c| c.name != "office:annotation")
        .filter_map(without_drawings)
        .flat_map(|child| {
            if child.name == "text:p" {
                vec![text(&child)]
            } else {
                find(&child, "text:p", None).into_iter().map(text).collect()
            }
        })
        .collect();
    if paragraphs.iter().any(|p| !p.is_empty()) {
        paragraphs.join("\n")
    } else {
        String::new()
    }
}

fn sheets(root: &XmlNode) -> Result<Vec<Sheet>, &'static str> {
    let tables = find(root, "table:table", None);
    let invalid = "This workbook has no sheets or too many sheets to preview.";
    if tables.is_empty() || tables.len() > 100 {
        return Err(invalid);
    }
    let hidden: Vec<&str> = find(root, "style:style", Some("office:body"))
        .into_iter()
        .filter(|style| style.attr("style:family") == Some("table"))
        .filter(|style| {
            find(style, "style:table-properties", None)
                .first()
                .and_then(|p| p.attr("table:display"))
                .map(str::trim)
                == Some("false")
        })
        .filter_map(|style| style.attr("style:name"))
        .collect();
    let visible: Vec<&XmlNode> = tables
        .into_iter()
        .filter(|table| !hidden.contains(&table.attr("table:style-name").unwrap_or("")))
        .collect();
    if visible.is_empty() {
        return Err(invalid);
    }
    let shown = |node: &XmlNode| {
        !matches!(node.attr("table:visibility").map(str::trim), Some("collapse" | "filter"))
    };
    let mut cell_bytes = 0usize;
    let mut out = Vec::with_capacity(visible.len());
    for table in visible {
        let mut column_indexes = Vec::new();
        let mut omitted: Vec<(usize, usize)> = Vec::new();
        let mut add_columns = |mut start: usize, end: usize, indexes: &mut Vec<usize>| {
            while start < end && indexes.len() < MAX_COLUMNS {
                indexes.push(start);
                start += 1;
            }
            if start < end {
                omitted.push((start, end));
            }
        };
        let mut source_column = 0usize;
        let mut hides_columns = false;
        for column in find(table, "table:table-column", None) {
            let end = source_column + repeat(column.attr("table:number-columns-repeated"), usize::MAX / 4);
            if shown(column) {
                add_columns(source_column, end, &mut column_indexes);
            } else {
                hides_columns = true;
            }
            source_column = end;
        }
        add_columns(source_column, usize::MAX / 2, &mut column_indexes);
        let mut rows: Vec<Vec<String>> = Vec::new();
        let mut row_indexes = Vec::new();
        let mut truncated = false;
        let mut pending_empty: Vec<usize> = Vec::new();
        let mut source_row = 0usize;
        let mut hides_rows = false;
        for row in find(table, "table:table-row", None) {
            let first = source_row;
            source_row += repeat(row.attr("table:number-rows-repeated"), usize::MAX / 4);
            if !shown(row) {
                hides_rows = true;
                continue;
            }
            let mut cells: Vec<String> = Vec::new();
            let mut column = 0usize;
            for cell in row
                .children
                .iter()
                .filter(|c| c.name == "table:table-cell" || c.name == "table:covered-table-cell")
            {
                let value = if cell.name == "table:covered-table-cell" {
                    String::new()
                } else {
                    let text = cell_text(cell);
                    if !text.is_empty() {
                        text
                    } else {
                        [
                            "office:value",
                            "office:date-value",
                            "office:time-value",
                            "office:boolean-value",
                            "office:string-value",
                        ]
                        .iter()
                        .find_map(|attr| cell.attr(attr).filter(|v| !v.is_empty()))
                        .unwrap_or("")
                        .to_owned()
                    }
                };
                let end = column + repeat(cell.attr("table:number-columns-repeated"), usize::MAX / 4);
                if column_indexes.get(cells.len()).is_some_and(|c| *c < end) && value.len() > 10_000 {
                    return Err("A spreadsheet cell is too large to preview.");
                }
                while column_indexes.get(cells.len()).is_some_and(|c| *c < end) {
                    cells.push(value.clone());
                }
                if !value.is_empty() && !truncated {
                    truncated = omitted.iter().any(|(start, stop)| *stop > column && *start < end);
                }
                column = end;
            }
            while cells.last().is_some_and(String::is_empty) {
                cells.pop();
            }
            let count = (source_row - first).min(MAX_ROWS + 1);
            if cells.is_empty() {
                for index in 0..count {
                    if pending_empty.len() > MAX_ROWS {
                        break;
                    }
                    pending_empty.push(first + index);
                }
                continue;
            }
            for index in pending_empty.drain(..) {
                if rows.len() >= MAX_ROWS {
                    break;
                }
                rows.push(Vec::new());
                row_indexes.push(index);
            }
            if rows.len() + count > MAX_ROWS {
                truncated = true;
            }
            if rows.len() >= MAX_ROWS {
                break;
            }
            for index in 0..count {
                if rows.len() >= MAX_ROWS {
                    break;
                }
                cell_bytes += cells.iter().map(String::len).sum::<usize>();
                if cell_bytes > 8 * 1024 * 1024 {
                    return Err("This spreadsheet has too much text to preview.");
                }
                rows.push(cells.clone());
                row_indexes.push(first + index);
            }
        }
        let columns = if rows.is_empty() {
            0
        } else {
            rows.iter().map(Vec::len).max().unwrap_or(1).max(1)
        };
        out.push(Sheet {
            name: table.attr("table:name").filter(|n| !n.trim().is_empty()).map(str::to_owned),
            rows,
            truncated,
            columns,
            row_indexes: hides_rows.then_some(row_indexes),
            column_indexes: hides_columns.then_some(column_indexes),
        });
    }
    Ok(out)
}

/// `openDocument` over the file's archive and the parts `odf_crypto::unlock` decrypted.
pub fn open(archive: &Archive, kind: Kind, unlocked: &HashMap<String, Vec<u8>>) -> Result<Opened, &'static str> {
    let content = part(archive, unlocked, "content.xml")
        .filter(|c| !c.is_empty())
        .ok_or("This OpenDocument file has no readable content.")?;
    let root = parse(&decode(&content))?;
    if kind == Kind::Sheets {
        return sheets(&root).map(Opened::Sheets);
    }
    let pages = if kind == Kind::Slides {
        find(&root, "draw:page", None)
    } else {
        find(&root, "office:text", None)
    };
    if pages.is_empty() || pages.len() > 500 {
        return Err("This document has no pages or too many pages to preview.");
    }
    let named_root = if !find(&root, "text:list", None).is_empty() || kind == Kind::Text {
        part(archive, unlocked, "styles.xml").and_then(|bytes| parse(&decode(&bytes)).ok())
    } else {
        None
    };
    let named: Vec<&XmlNode> = named_root
        .as_ref()
        .map(|styles| find(styles, "office:styles", None))
        .unwrap_or_default();
    let mut styles: HashMap<String, &XmlNode> = HashMap::new();
    for part in named.iter().copied().chain(std::iter::once(&root)) {
        for style in find(part, "text:list-style", Some("office:body")) {
            if let Some(name) = style.attr("style:name") {
                styles.insert(name.to_owned(), style);
            }
        }
    }
    if kind == Kind::Text {
        let parts = named.iter().map(|part| ("common", *part)).chain(std::iter::once(("auto", &root)));
        for (prefix, part) in parts {
            for style in find(part, "style:style", Some("office:body")) {
                let family = style.attr("style:family").unwrap_or("");
                if let (true, Some(name)) = (family == "text" || family == "paragraph", style.attr("style:name")) {
                    styles.insert(format!("{prefix}\n{family}\n{name}"), style);
                }
            }
        }
    }
    let mut converter = Converter {
        archive,
        unlocked,
        styles,
        notes: Vec::new(),
        markup: 0,
    };
    let mut rendered = Vec::with_capacity(pages.len());
    for page in pages {
        let mut html = converter.html(page, "", false, ("", 0), false, &mut HashMap::new(), false)?;
        if !converter.notes.is_empty() {
            converter.reserve(4)?;
            html.push_str("<hr>");
            html.push_str(&converter.notes.drain(..).collect::<String>());
        }
        let title = page.attr("draw:name").filter(|n| !n.trim().is_empty()).map(str::to_owned);
        rendered.push((title, pages::parse(&html)));
    }
    Ok(Opened::Pages(rendered))
}

/// An OpenDocument spreadsheet (`OfficeViewer`'s `ods` branch): the sheet picker, its counts,
/// what the preview leaves out, and the cell values.
pub struct SheetsView {
    name: String,
    sheets: Vec<Sheet>,
    size: u64,
    page: usize,
    table: Option<Entity<TablePreview>>,
}

impl SheetsView {
    pub fn new(name: String, sheets: Vec<Sheet>, size: u64, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            name,
            sheets,
            size,
            page: 0,
            table: None,
        };
        this.select(0, cx);
        this
    }

    fn sheet_name(&self, index: usize) -> String {
        self.sheets
            .get(index)
            .and_then(|sheet| sheet.name.clone())
            .unwrap_or_else(|| crate::i18n::t_with("Sheet {number}", &[("number", &(index + 1).to_string())]))
    }

    fn select(&mut self, page: usize, cx: &mut Context<Self>) {
        let Some(sheet) = self.sheets.get(page) else { return };
        self.page = page;
        let cells = Cells {
            rows: sheet.rows.clone(),
            columns: sheet.columns,
            row_indexes: sheet.row_indexes.clone(),
            column_indexes: sheet.column_indexes.clone(),
        };
        let name = format!("{}: {}", self.name, self.sheet_name(page));
        self.table = (!sheet.rows.is_empty()).then(|| cx.new(|_| TablePreview::cells(name, cells)));
        cx.notify();
    }
}

impl Render for SheetsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let count = self.sheets.len();
        let page = self.page;
        let Some(sheet) = self.sheets.get(page) else {
            return super::loading(cx);
        };
        let choices = (0..count)
            .map(|index| crate::ui::settings::kit::choice(index.to_string(), self.sheet_name(index)))
            .collect();
        let view = cx.entity().downgrade();
        let picker = crate::ui::settings::kit::select("ods-sheet", choices, page.to_string(), move |value, _, cx| {
            if let Ok(index) = value.parse::<usize>() {
                let _ = view.update(cx, |this, cx| this.select(index, cx));
            }
        })
        .width(240.);
        let rows_label = super::table::rows_label(sheet.rows.len() as u64);
        let columns_label = super::table::columns_label(sheet.columns as u64);
        let size = format_size(self.size);
        let rule = theme.border.opacity(0.6);
        v_flex()
            .flex_1()
            .min_h_0()
            .size_full()
            .child(
                h_flex()
                    .h(px(40.))
                    .flex_none()
                    .gap_2()
                    .border_b_1()
                    .border_color(rule)
                    .px_3()
                    .tw_xs()
                    .child(
                        super::action("ods-previous", Lucide::ChevronLeft, "Previous sheet", None, page > 0, cx)
                            .when(page > 0, |d| {
                                d.on_click(cx.listener(move |this, _, _, cx| this.select(page - 1, cx)))
                            }),
                    )
                    .child(div().min_w_0().flex_1().child(picker))
                    .child(
                        super::action("ods-next", Lucide::ChevronRight, "Next sheet", None, page + 1 < count, cx)
                            .when(page + 1 < count, |d| {
                                d.on_click(cx.listener(move |this, _, _, cx| this.select(page + 1, cx)))
                            }),
                    ),
            )
            .child(
                div()
                    .min_h(px(40.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .border_b_1()
                    .border_color(rule)
                    .px_3()
                    .py_2()
                    .tw_xs()
                    .text_color(theme.muted_foreground)
                    .child(format!(
                        "{} · {rows_label} · {columns_label} · {size}",
                        crate::i18n::t_with(
                            "Sheet {page} of {count}",
                            &[("page", &(page + 1).to_string()), ("count", &count.to_string())],
                        ),
                    )),
            )
            .child(super::notice(
                crate::i18n::t(if sheet.truncated {
                    "Cell values only. Charts, images, and formatting are not shown. Limited to 500 rows and 50 columns."
                } else {
                    "Cell values only. Charts, images, and formatting are not shown."
                }),
                cx,
            ))
            .map(|d| match &self.table {
                Some(table) => d.child(table.clone()),
                None => d.child(
                    div()
                        .p_6()
                        .tw_xs()
                        .text_color(theme.muted_foreground)
                        .child(crate::i18n::t_jsx("This sheet is empty.")),
                ),
            })
            .into_any_element()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::{Kind, Opened, open};
    use crate::ui::right_panel::preview::archive::Archive;

    const NS: &str = r#"xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0""#;

    pub(crate) fn odf(body: &str, automatic: &str) -> Vec<u8> {
        let content = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><office:document-content {NS}><office:automatic-styles>{automatic}</office:automatic-styles><office:body>{body}</office:body></office:document-content>"#
        );
        crate::ui::right_panel::preview::archive::tests::zip(&[
            ("mimetype", b"application/vnd.oasis.opendocument.text"),
            ("content.xml", content.as_bytes()),
        ])
    }

    #[test]
    fn text_documents_read_like_open_document() {
        let bytes = odf(
            r#"<office:text><text:h text:outline-level="1">Title</text:h><text:p>One<text:s text:c="3"/>two<text:note><text:note-citation>1</text:note-citation><text:note-body><text:p>A note.</text:p></text:note-body></text:note></text:p><text:p text:style-name="P1">secret</text:p><text:list><text:list-item><text:p>item</text:p></text:list-item></text:list><table:table><table:table-row><table:table-cell table:number-columns-repeated="2"><text:p>c</text:p></table:table-cell></table:table-row></table:table></office:text>"#,
            r#"<style:style style:name="P1" style:family="paragraph"><style:text-properties text:display="none"/></style:style>"#,
        );
        let archive = Archive::open("a.odt", bytes, None).unwrap();
        let Ok(Opened::Pages(pages)) = open(&archive, Kind::Text, &Default::default()) else { panic!() };
        assert_eq!(pages.len(), 1);
        let text = pages[0].1.text();
        assert!(text.starts_with("Title\nOne   two1\n"), "{text}");
        assert!(!text.contains("secret"));
        assert!(text.contains("• item"));
        assert!(text.contains("c\nc\n"));
        assert!(text.contains("---\n1A note."));
    }

    #[test]
    fn spreadsheets_keep_values_and_hide_what_calc_hides() {
        let bytes = odf(
            r#"<office:spreadsheet><table:table table:name="Data"><table:table-column table:number-columns-repeated="2"/><table:table-column table:visibility="collapse"/><table:table-row><table:table-cell><text:p>a</text:p></table:table-cell><table:table-cell office:value-type="float" office:value="2"/><table:table-cell><text:p>hidden</text:p></table:table-cell></table:table-row><table:table-row table:number-rows-repeated="2"><table:table-cell/></table:table-row><table:table-row><table:table-cell><text:p>z</text:p></table:table-cell></table:table-row></table:table></office:spreadsheet>"#,
            "",
        );
        let archive = Archive::open("a.ods", bytes, None).unwrap();
        let Ok(Opened::Sheets(sheets)) = open(&archive, Kind::Sheets, &Default::default()) else { panic!() };
        let sheet = &sheets[0];
        assert_eq!(sheet.name.as_deref(), Some("Data"));
        assert_eq!(sheet.rows, vec![vec!["a".to_owned(), "2".into()], vec![], vec![], vec!["z".into()]]);
        assert_eq!(sheet.column_indexes.as_deref().map(|c| &c[..3]), Some(&[0, 1, 3][..]));
        assert_eq!(sheet.columns, 2);
    }
}
