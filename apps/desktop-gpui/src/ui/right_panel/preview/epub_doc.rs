//! A book chapter as the reading frame lays it out (`epubPreview`'s `page` and the iframe's
//! cascade): the browser's default sheet, then the book's own sheets and `style` attributes,
//! computed into blocks of styled text with the chapter's pictures, inline SVG, MathML, sound and
//! links, floats and positioned boxes. What the page renderer cannot draw (generated content)
//! falls back to the flow.

use super::css::{self, Context, Declaration, Owned, Sheet};
use super::xml::XmlNode;
use gpui_kit::{Hsla, Rgba};
use std::collections::HashMap;
use std::sync::Arc;

/// Chromium's `html.css`, as far as it reaches the elements a chapter keeps.
const DEFAULT_SHEET: &str = r#"
html, address, blockquote, body, dd, div, dl, dt, fieldset, form, frame, frameset, h1, h2, h3, h4, h5, h6, noframes, ol, p, ul, center, dir, hr, menu, pre, article, aside, footer, header, hgroup, main, nav, section, figure, figcaption, details, summary, legend, picture { display: block }
head, link, meta, script, style, title, template, noscript, area, base, param, datalist, rp { display: none }
li { display: list-item }
table { display: table; border-spacing: 2px }
caption { display: table-caption; text-align: center }
tr { display: table-row }
thead, tbody, tfoot { display: table-row-group }
td, th { display: table-cell; padding: 1px }
th { font-weight: bold; text-align: center }
body { margin: 8px }
p, dl, multicol { margin: 1em 0 }
dd { margin-left: 40px }
blockquote, figure { margin: 1em 40px }
address, i, cite, em, var, dfn { font-style: italic }
h1 { font-size: 2em; margin: 0.67em 0; font-weight: bold }
h2 { font-size: 1.5em; margin: 0.83em 0; font-weight: bold }
h3 { font-size: 1.17em; margin: 1em 0; font-weight: bold }
h4 { margin: 1.33em 0; font-weight: bold }
h5 { font-size: 0.83em; margin: 1.67em 0; font-weight: bold }
h6 { font-size: 0.67em; margin: 2.33em 0; font-weight: bold }
ul, menu, dir { list-style-type: disc; margin: 1em 0; padding-left: 40px }
ol { list-style-type: decimal; margin: 1em 0; padding-left: 40px }
li ul, li ol, ul ul, ul ol, ol ul, ol ol { margin: 0 }
ul ul, ol ul { list-style-type: circle }
ol ol ul, ol ul ul, ul ol ul, ul ul ul { list-style-type: square }
pre, xmp, plaintext, listing { font-family: monospace; white-space: pre; margin: 1em 0 }
tt, code, kbd, samp { font-family: monospace }
pre, tt, code, kbd, samp { font-size: 13px }
b, strong { font-weight: bold }
u, ins { text-decoration: underline }
s, strike, del { text-decoration: line-through }
small { font-size: smaller }
big { font-size: larger }
sub { vertical-align: sub; font-size: smaller }
sup { vertical-align: super; font-size: smaller }
mark { background-color: yellow; color: black }
center { text-align: center }
hr { margin: 0.5em auto; border-style: inset; border-width: 1px; color: gray }
a[href] { text-decoration: underline; color: #0000ee }
nobr { white-space: nowrap }
"#;

/// `CanvasText` on the dark page a book without styles gets.
pub fn dark_link() -> Hsla {
    rgb(0x9e9eff)
}

fn rgb(value: u32) -> Hsla {
    Rgba {
        r: ((value >> 16) & 0xff) as f32 / 255.,
        g: ((value >> 8) & 0xff) as f32 / 255.,
        b: (value & 0xff) as f32 / 255.,
        a: 1.,
    }
    .into()
}

fn default_sheet() -> &'static Sheet {
    static SHEET: std::sync::OnceLock<Sheet> = std::sync::OnceLock::new();
    SHEET.get_or_init(|| {
        let mut sheet = css::parse(DEFAULT_SHEET);
        sheet.origin = 0;
        sheet
    })
}

/// A font family as CSS names it, generic or the book's.
#[derive(Clone, Debug, PartialEq)]
pub enum Family {
    Serif,
    Sans,
    Mono,
    Named(String),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Align {
    Start,
    Center,
    End,
    Justify,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Len {
    Px(f32),
    Percent(f32),
    Auto,
}

impl Len {
    pub fn resolve(self, of: f32) -> f32 {
        match self {
            Len::Px(px) => px,
            Len::Percent(percent) => of * percent / 100.,
            Len::Auto => 0.,
        }
    }
}

/// `float`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Float {
    #[default]
    None,
    Left,
    Right,
}

/// `position`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Position {
    #[default]
    Static,
    Relative,
    Absolute,
    Fixed,
}

impl Position {
    /// Absolutely positioned: out of the flow, placed in its containing block.
    pub fn out_of_flow(self) -> bool {
        matches!(self, Position::Absolute | Position::Fixed)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Display {
    None,
    Inline,
    Block,
    ListItem,
    Table,
    Row,
    RowGroup,
    Cell,
    Caption,
}

/// An element's computed style: what text inherits, then the box's own.
#[derive(Clone, Debug)]
pub struct Style {
    pub color: Option<Hsla>,
    pub families: Vec<Family>,
    pub size: f32,
    pub weight: u16,
    pub italic: bool,
    pub align: Align,
    /// `line-height`: a factor of the font size, or pixels; `None` is `normal`.
    pub leading: Option<Len>,
    pub leading_factor: Option<f32>,
    pub indent: Len,
    pub pre: bool,
    pub nowrap: bool,
    pub transform: Option<&'static str>,
    pub list_style: String,
    pub hidden: bool,
    pub underline: bool,
    pub strike: bool,
    pub display: Display,
    pub margin: [Len; 4],
    pub padding: [Len; 4],
    pub background: Option<Hsla>,
    /// Each side's width and color.
    pub border: [Option<(f32, Option<Hsla>)>; 4],
    pub width: Len,
    pub height: Len,
    pub max_width: Len,
    pub raised: i8,
    pub span: usize,
    pub float: Float,
    /// `clear`: below the left floats, the right ones.
    pub clear: (bool, bool),
    pub position: Position,
    /// `top`, `right`, `bottom`, `left`.
    pub inset: [Len; 4],
}

impl Default for Style {
    fn default() -> Self {
        Style {
            color: None,
            families: vec![Family::Serif],
            size: 16.,
            weight: 400,
            italic: false,
            align: Align::Start,
            leading: None,
            leading_factor: None,
            indent: Len::Px(0.),
            pre: false,
            nowrap: false,
            transform: None,
            list_style: "disc".into(),
            hidden: false,
            underline: false,
            strike: false,
            display: Display::Inline,
            margin: [Len::Px(0.); 4],
            padding: [Len::Px(0.); 4],
            background: None,
            border: [None; 4],
            width: Len::Auto,
            height: Len::Auto,
            max_width: Len::Auto,
            raised: 0,
            span: 1,
            float: Float::None,
            clear: (false, false),
            position: Position::Static,
            inset: [Len::Auto; 4],
        }
    }
}

impl Style {
    /// What a child inherits before its own declarations.
    fn inherited(&self) -> Style {
        Style {
            color: self.color,
            families: self.families.clone(),
            size: self.size,
            weight: self.weight,
            italic: self.italic,
            align: self.align,
            leading: self.leading,
            leading_factor: self.leading_factor,
            indent: self.indent,
            pre: self.pre,
            nowrap: self.nowrap,
            transform: self.transform,
            list_style: self.list_style.clone(),
            hidden: self.hidden,
            underline: self.underline,
            strike: self.strike,
            ..Style::default()
        }
    }

    /// The line box height for text at the style's size, `normal` being 1.2.
    pub fn line(&self) -> f32 {
        match (self.leading_factor, self.leading) {
            (Some(factor), _) => self.size * factor,
            (None, Some(len)) => len.resolve(self.size),
            _ => self.size * 1.2,
        }
    }
}

const NAMED: &[(&str, u32)] = &[
    ("black", 0x000000), ("white", 0xffffff), ("red", 0xff0000), ("green", 0x008000), ("blue", 0x0000ff),
    ("yellow", 0xffff00), ("gray", 0x808080), ("grey", 0x808080), ("silver", 0xc0c0c0), ("maroon", 0x800000),
    ("purple", 0x800080), ("fuchsia", 0xff00ff), ("lime", 0x00ff00), ("olive", 0x808000), ("navy", 0x000080),
    ("teal", 0x008080), ("aqua", 0x00ffff), ("orange", 0xffa500), ("brown", 0xa52a2a), ("darkred", 0x8b0000),
    ("darkblue", 0x00008b), ("darkgreen", 0x006400), ("darkgray", 0xa9a9a9), ("darkgrey", 0xa9a9a9),
    ("lightgray", 0xd3d3d3), ("lightgrey", 0xd3d3d3), ("dimgray", 0x696969), ("dimgrey", 0x696969),
    ("gold", 0xffd700), ("pink", 0xffc0cb), ("crimson", 0xdc143c), ("indigo", 0x4b0082), ("violet", 0xee82ee),
    ("beige", 0xf5f5dc), ("ivory", 0xfffff0), ("khaki", 0xf0e68c), ("tan", 0xd2b48c), ("salmon", 0xfa8072),
    ("coral", 0xff7f50), ("tomato", 0xff6347), ("steelblue", 0x4682b4), ("skyblue", 0x87ceeb),
    ("whitesmoke", 0xf5f5f5), ("gainsboro", 0xdcdcdc), ("firebrick", 0xb22222), ("seagreen", 0x2e8b57),
    ("slategray", 0x708090), ("slategrey", 0x708090), ("darkslategray", 0x2f4f4f), ("midnightblue", 0x191970),
    ("royalblue", 0x4169e1), ("sienna", 0xa0522d), ("chocolate", 0xd2691e), ("goldenrod", 0xdaa520),
    ("lavender", 0xe6e6fa), ("linen", 0xfaf0e6), ("snow", 0xfffafa), ("honeydew", 0xf0fff0),
];

/// A CSS color; `None` for `transparent`, `inherit` and anything unread.
pub fn color(value: &str) -> Option<Hsla> {
    let value = value.trim().to_ascii_lowercase();
    if let Some(hex) = value.strip_prefix('#') {
        let digits: Vec<u32> = hex.chars().map(|c| c.to_digit(16)).collect::<Option<_>>()?;
        let (r, g, b, a) = match digits.len() {
            3 => (digits[0] * 17, digits[1] * 17, digits[2] * 17, 255),
            4 => (digits[0] * 17, digits[1] * 17, digits[2] * 17, digits[3] * 17),
            6 => (digits[0] * 16 + digits[1], digits[2] * 16 + digits[3], digits[4] * 16 + digits[5], 255),
            8 => (digits[0] * 16 + digits[1], digits[2] * 16 + digits[3], digits[4] * 16 + digits[5], digits[6] * 16 + digits[7]),
            _ => return None,
        };
        return Some(Rgba { r: r as f32 / 255., g: g as f32 / 255., b: b as f32 / 255., a: a as f32 / 255. }.into());
    }
    if let Some(inner) = value.strip_prefix("rgba(").or_else(|| value.strip_prefix("rgb(")) {
        let inner = inner.trim_end_matches(')');
        let parts: Vec<&str> = inner.split([',', ' ', '/']).filter(|p| !p.is_empty()).collect();
        let channel = |text: &str| -> Option<f32> {
            match text.strip_suffix('%') {
                Some(percent) => percent.parse::<f32>().ok().map(|p| p / 100.),
                None => text.parse::<f32>().ok().map(|v| v / 255.),
            }
        };
        let alpha = |text: &str| -> Option<f32> {
            match text.strip_suffix('%') {
                Some(percent) => percent.parse::<f32>().ok().map(|p| p / 100.),
                None => text.parse::<f32>().ok(),
            }
        };
        let (r, g, b) = (channel(parts.first()?)?, channel(parts.get(1)?)?, channel(parts.get(2)?)?);
        let a = parts.get(3).and_then(|a| alpha(a)).unwrap_or(1.);
        return Some(Rgba { r: r.clamp(0., 1.), g: g.clamp(0., 1.), b: b.clamp(0., 1.), a: a.clamp(0., 1.) }.into());
    }
    NAMED.iter().find(|(name, _)| *name == value).map(|(_, hex)| rgb(*hex))
}

/// A length against the element's font size `em` and the root's `rem`.
pub fn length(value: &str, em: f32, rem: f32) -> Option<Len> {
    let value = value.trim().to_ascii_lowercase();
    if value == "auto" {
        return Some(Len::Auto);
    }
    if let Some(percent) = value.strip_suffix('%') {
        return percent.trim().parse().ok().map(Len::Percent);
    }
    let split = value.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(value.len());
    let (number, unit) = value.split_at(split);
    let number: f32 = number.trim().parse().ok()?;
    let px = match unit {
        "" | "px" => number,
        "pt" => number * 4. / 3.,
        "pc" => number * 16.,
        "in" => number * 96.,
        "cm" => number * 96. / 2.54,
        "mm" => number * 96. / 25.4,
        "q" => number * 96. / 101.6,
        "em" => number * em,
        "rem" => number * rem,
        "ex" | "ch" => number * em * 0.5,
        "vw" | "vh" | "vmin" | "vmax" => return Some(Len::Percent(number)),
        _ => return None,
    };
    Some(Len::Px(px))
}

fn families(value: &str) -> Vec<Family> {
    value
        .split(',')
        .map(css::unquote)
        .filter(|name| !name.is_empty())
        .map(|name| match name.to_ascii_lowercase().as_str() {
            "serif" | "times" | "times new roman" | "georgia" => Family::Serif,
            "sans-serif" | "arial" | "helvetica" | "system-ui" | "verdana" => Family::Sans,
            "monospace" | "courier" | "courier new" => Family::Mono,
            _ => Family::Named(name),
        })
        .collect()
}

fn edges(value: &str, em: f32, rem: f32) -> Option<[Len; 4]> {
    let parts: Vec<Len> = value.split_whitespace().map(|part| length(part, em, rem)).collect::<Option<_>>()?;
    Some(match parts.as_slice() {
        [all] => [*all; 4],
        [vertical, horizontal] => [*vertical, *horizontal, *vertical, *horizontal],
        [top, horizontal, bottom] => [*top, *horizontal, *bottom, *horizontal],
        [top, right, bottom, left, ..] => [*top, *right, *bottom, *left],
        [] => return None,
    })
}

/// A border shorthand's width and color; `none` takes the side away.
fn border(value: &str, em: f32, rem: f32) -> Option<(f32, Option<Hsla>)> {
    let mut width = 3.;
    let mut paint = None;
    let mut visible = true;
    for part in value.split_whitespace() {
        match part {
            "none" | "hidden" => visible = false,
            "thin" => width = 1.,
            "medium" => width = 3.,
            "thick" => width = 5.,
            "solid" | "dotted" | "dashed" | "double" | "groove" | "ridge" | "inset" | "outset" => {}
            other => {
                if let Some(Len::Px(px)) = length(other, em, rem) {
                    width = px;
                } else if let Some(found) = color(other) {
                    paint = Some(found);
                }
            }
        }
    }
    (visible && width > 0.).then_some((width, paint))
}

/// Applies the declarations that reached an element to its inherited style.
fn compute(parent: &Style, declarations: &[&Declaration], rem: f32) -> Style {
    let mut style = parent.inherited();
    // The font size first: the other lengths are in its ems.
    for declaration in declarations.iter().filter(|d| d.name == "font-size" || d.name == "font") {
        let value = declaration.value.trim().to_ascii_lowercase();
        let size = if declaration.name == "font" {
            value.split_whitespace().find_map(|part| match length(part.split('/').next().unwrap_or(""), parent.size, rem) {
                Some(Len::Px(px)) => Some(px),
                Some(Len::Percent(p)) => Some(parent.size * p / 100.),
                _ => None,
            })
        } else {
            match value.as_str() {
                "xx-small" => Some(9.),
                "x-small" => Some(10.),
                "small" => Some(13.),
                "medium" => Some(16.),
                "large" => Some(18.),
                "x-large" => Some(24.),
                "xx-large" => Some(32.),
                "smaller" => Some(parent.size / 1.2),
                "larger" => Some(parent.size * 1.2),
                "inherit" => Some(parent.size),
                other => match length(other, parent.size, rem) {
                    Some(Len::Px(px)) => Some(px),
                    Some(Len::Percent(p)) => Some(parent.size * p / 100.),
                    _ => None,
                },
            }
        };
        if let Some(size) = size.filter(|size| *size > 0. && size.is_finite()) {
            style.size = size.min(400.);
        }
    }
    let em = style.size;
    for declaration in declarations {
        let value = declaration.value.trim();
        let lower = value.to_ascii_lowercase();
        let side = |index: usize, style: &mut Style, len: Option<Len>, padding: bool| {
            if let Some(len) = len {
                if padding {
                    style.padding[index] = len;
                } else {
                    style.margin[index] = len;
                }
            }
        };
        match declaration.name.as_str() {
            "color" => {
                if let Some(found) = color(value) {
                    style.color = Some(found);
                }
            }
            "background-color" | "background" => {
                if let Some(found) = value.split_whitespace().find_map(color).or_else(|| color(value)) {
                    style.background = Some(found);
                }
            }
            "font-family" => style.families = families(value),
            "font-weight" => {
                style.weight = match lower.as_str() {
                    "bold" => 700,
                    "bolder" => (parent.weight + 300).min(900),
                    "lighter" => parent.weight.saturating_sub(300).max(100),
                    "normal" => 400,
                    other => other.parse().unwrap_or(style.weight),
                }
            }
            "font-style" => style.italic = matches!(lower.as_str(), "italic" | "oblique"),
            "font" => {
                for part in lower.split_whitespace() {
                    match part {
                        "italic" | "oblique" => style.italic = true,
                        "bold" => style.weight = 700,
                        _ => {}
                    }
                }
                if let Some(comma) = value.find(',').or_else(|| value.rfind(' ')) {
                    let tail_start = value[..comma].rfind(' ').map_or(0, |at| at + 1);
                    style.families = families(&value[tail_start..]);
                }
            }
            "text-align" => {
                style.align = match lower.as_str() {
                    "center" | "-webkit-center" => Align::Center,
                    "right" | "end" => Align::End,
                    "justify" => Align::Justify,
                    _ => Align::Start,
                }
            }
            "line-height" => {
                if lower == "normal" {
                    style.leading = None;
                    style.leading_factor = None;
                } else if let Ok(factor) = lower.parse::<f32>() {
                    style.leading_factor = Some(factor);
                    style.leading = None;
                } else if let Some(len) = length(&lower, em, rem) {
                    style.leading_factor = None;
                    style.leading = Some(match len {
                        Len::Percent(p) => Len::Px(em * p / 100.),
                        other => other,
                    });
                }
            }
            "text-indent" => {
                if let Some(len) = length(&lower, em, rem) {
                    style.indent = len;
                }
            }
            "white-space" => {
                style.pre = matches!(lower.as_str(), "pre" | "pre-wrap" | "pre-line" | "break-spaces");
                style.nowrap = lower == "nowrap" || lower == "pre";
            }
            "text-transform" => {
                style.transform = match lower.as_str() {
                    "uppercase" => Some("uppercase"),
                    "lowercase" => Some("lowercase"),
                    "capitalize" => Some("capitalize"),
                    _ => None,
                }
            }
            "list-style-type" | "list-style" => {
                if let Some(kind) = lower.split_whitespace().find(|part| !part.starts_with("url(") && !matches!(*part, "inside" | "outside")) {
                    style.list_style = kind.to_owned();
                }
            }
            "visibility" => style.hidden = lower == "hidden" || lower == "collapse",
            "text-decoration" | "text-decoration-line" => {
                if lower.contains("none") {
                    style.underline = false;
                    style.strike = false;
                }
                style.underline |= lower.contains("underline");
                style.strike |= lower.contains("line-through");
            }
            "display" => {
                style.display = match lower.as_str() {
                    "none" => Display::None,
                    "inline" | "inline-block" | "inline-flex" | "inline-grid" | "contents" | "ruby" => Display::Inline,
                    "list-item" => Display::ListItem,
                    "table" | "inline-table" => Display::Table,
                    "table-row" => Display::Row,
                    "table-row-group" | "table-header-group" | "table-footer-group" => Display::RowGroup,
                    "table-cell" => Display::Cell,
                    "table-caption" => Display::Caption,
                    _ => Display::Block,
                }
            }
            "margin" => {
                if let Some(found) = edges(&lower, em, rem) {
                    style.margin = found;
                }
            }
            "padding" => {
                if let Some(found) = edges(&lower, em, rem) {
                    style.padding = found;
                }
            }
            "margin-top" => side(0, &mut style, length(&lower, em, rem), false),
            "margin-right" => side(1, &mut style, length(&lower, em, rem), false),
            "margin-bottom" => side(2, &mut style, length(&lower, em, rem), false),
            "margin-left" => side(3, &mut style, length(&lower, em, rem), false),
            "padding-top" => side(0, &mut style, length(&lower, em, rem), true),
            "padding-right" => side(1, &mut style, length(&lower, em, rem), true),
            "padding-bottom" => side(2, &mut style, length(&lower, em, rem), true),
            "padding-left" => side(3, &mut style, length(&lower, em, rem), true),
            "border" => style.border = [border(&lower, em, rem); 4],
            "border-top" => style.border[0] = border(&lower, em, rem),
            "border-right" => style.border[1] = border(&lower, em, rem),
            "border-bottom" => style.border[2] = border(&lower, em, rem),
            "border-left" => style.border[3] = border(&lower, em, rem),
            "border-color" => {
                if let Some(paint) = color(value) {
                    for side in style.border.iter_mut().flatten() {
                        side.1 = Some(paint);
                    }
                }
            }
            "border-width" => {
                if let Some(Len::Px(px)) = length(&lower, em, rem) {
                    for side in &mut style.border {
                        *side = Some((px, side.and_then(|s| s.1)));
                    }
                }
            }
            "border-style" => {
                if lower == "none" || lower == "hidden" {
                    style.border = [None; 4];
                } else {
                    for side in &mut style.border {
                        side.get_or_insert((3., None));
                    }
                }
            }
            "width" => style.width = length(&lower, em, rem).unwrap_or(Len::Auto),
            "height" => style.height = length(&lower, em, rem).unwrap_or(Len::Auto),
            "max-width" => style.max_width = length(&lower, em, rem).unwrap_or(Len::Auto),
            "vertical-align" => {
                style.raised = match lower.as_str() {
                    "super" | "text-top" => 1,
                    "sub" | "text-bottom" => -1,
                    _ => 0,
                }
            }
            "float" => {
                style.float = match lower.as_str() {
                    "left" | "inline-start" => Float::Left,
                    "right" | "inline-end" => Float::Right,
                    _ => Float::None,
                }
            }
            "clear" => {
                style.clear = match lower.as_str() {
                    "left" | "inline-start" => (true, false),
                    "right" | "inline-end" => (false, true),
                    "both" => (true, true),
                    _ => (false, false),
                }
            }
            "position" => {
                style.position = match lower.as_str() {
                    "relative" | "sticky" => Position::Relative,
                    "absolute" => Position::Absolute,
                    "fixed" => Position::Fixed,
                    _ => Position::Static,
                }
            }
            "top" => style.inset[0] = length(&lower, em, rem).unwrap_or(Len::Auto),
            "right" => style.inset[1] = length(&lower, em, rem).unwrap_or(Len::Auto),
            "bottom" => style.inset[2] = length(&lower, em, rem).unwrap_or(Len::Auto),
            "left" => style.inset[3] = length(&lower, em, rem).unwrap_or(Len::Auto),
            _ => {}
        }
    }
    blockify(&mut style);
    style
}

/// An absolutely positioned box does not float, and a float or one so positioned is a block.
fn blockify(style: &mut Style) {
    if style.position.out_of_flow() {
        style.float = Float::None;
    }
    if (style.float != Float::None || style.position.out_of_flow()) && style.display == Display::Inline {
        style.display = Display::Block;
    }
}

/// Where a link in a chapter leads.
#[derive(Clone, Debug, PartialEq)]
pub enum Link {
    Chapter { index: usize, anchor: Option<String> },
    Web(String),
}

/// A piece of a paragraph.
#[derive(Clone, Debug)]
pub enum Inline {
    Text {
        text: String,
        style: Arc<Style>,
        link: Option<usize>,
        /// The ids of the elements around it, for narration's highlight.
        anchors: Vec<usize>,
    },
    Break,
    Picture(Picture),
    /// Inline SVG markup with its resources inlined, at its CSS size.
    Svg { markup: Arc<str>, size: (f32, f32) },
    /// MathML read as TeX.
    Math { tex: String, display: bool },
    /// An `<audio>`, by its index in the page's sounds.
    Audio(usize),
    /// A `<video>`, which plays in the app's player.
    Video(Video),
}

/// A `<video>`: its poster, its media by its index in the page's videos, and the size its element
/// asks for.
#[derive(Clone, Debug)]
pub struct Video {
    pub poster: Option<Picture>,
    pub media: Option<usize>,
    pub title: Option<String>,
    pub width: Len,
    pub height: Len,
    pub max_width: Len,
}

#[derive(Clone)]
pub struct Picture {
    pub bytes: Arc<Vec<u8>>,
    /// Its own size, and the size its element asks for.
    pub size: (f32, f32),
    pub width: Len,
    pub height: Len,
    pub max_width: Len,
}

impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Picture({:?})", self.size)
    }
}

#[derive(Clone, Debug)]
pub enum Content {
    Blocks(Vec<Block>),
    Text(Vec<Inline>),
    Table(Vec<Vec<Block>>),
    Rule,
}

#[derive(Clone, Debug)]
pub struct Block {
    pub style: Arc<Style>,
    pub content: Content,
    /// A list item's marker.
    pub marker: Option<String>,
    /// The ids of the elements that start in it.
    pub ids: Vec<usize>,
}

/// One sound the page plays: its bytes and its label.
#[derive(Clone)]
pub struct Sound {
    pub bytes: Arc<Vec<u8>>,
    pub name: String,
}

/// A narration cue (`EpubNarrationCue`).
#[derive(Clone, Debug, PartialEq)]
pub struct Cue {
    pub sound: usize,
    pub begin: f64,
    pub end: Option<f64>,
    pub anchor: Option<String>,
}

/// A chapter laid out for the reading frame.
#[derive(Clone, Default)]
pub struct Page {
    pub root: Option<Block>,
    pub ids: Vec<String>,
    pub links: Vec<Link>,
    pub sounds: Vec<Sound>,
    /// The `<video>` media the page plays.
    pub videos: Vec<Sound>,
    pub narration: Vec<Cue>,
    /// The book's faces: CSS family, bold, italic and the font's bytes.
    pub fonts: Vec<(String, bool, bool, Arc<Vec<u8>>)>,
    pub styled: bool,
    /// `fixed`: a pre-paginated page's own size.
    pub fixed: Option<(f32, f32)>,
    pub image_page: bool,
    pub title: Option<String>,
}

/// What the builder reads from the book.
pub trait Source {
    /// A resource's bytes by its path in the book, when it is one the page may use.
    fn bytes(&self, path: &str) -> Option<Arc<Vec<u8>>>;
    /// A path against the file it is written in.
    fn resolve(&self, base: &str, href: &str) -> Option<String>;
    /// A link's target as a chapter and anchor.
    fn chapter(&self, base: &str, href: &str) -> Option<(usize, Option<String>)>;
    fn media_type(&self, path: &str) -> Option<String>;
}

pub fn tag(node: &XmlNode) -> &str {
    let name = node.name.rsplit('}').next().unwrap_or(&node.name);
    name.strip_prefix("svg:").or_else(|| name.strip_prefix("math:")).unwrap_or(name)
}

fn owned(node: &XmlNode, index: usize, count: usize, type_index: usize, type_count: usize) -> Owned {
    let attrs: Vec<(String, String)> = node.attrs.iter().map(|(k, v)| (k.to_ascii_lowercase(), v.clone())).collect();
    Owned {
        name: tag(node).to_ascii_lowercase(),
        id: node.attr("id").map(str::to_owned),
        classes: node.attr("class").map(|c| c.split_whitespace().map(str::to_owned).collect()).unwrap_or_default(),
        attrs,
        index,
        count,
        type_index,
        type_count,
        empty: node.children.iter().all(|child| child.name == "#text" && child.text.is_empty()),
    }
}

/// `previewImageSize`: a PNG's, JPEG's, GIF's or WebP's pixel size from its header.
pub fn image_size(bytes: &[u8]) -> Option<(f32, f32)> {
    let reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?;
    let (w, h) = reader.into_dimensions().ok()?;
    (w > 0 && h > 0 && w <= 16_384 && h <= 16_384).then_some((w as f32, h as f32))
}

struct Builder<'a> {
    source: &'a dyn Source,
    sheets: Vec<Sheet>,
    base: String,
    rem: f32,
    ids: Vec<String>,
    links: Vec<Link>,
    sounds: Vec<Sound>,
    videos: Vec<Sound>,
    ancestors: Vec<Owned>,
    /// Ids opened by the inline elements around the current text.
    anchors: Vec<usize>,
    link: Option<usize>,
    markup: usize,
}

const MAX_MARKUP: usize = 48 * 1024 * 1024;

impl Builder<'_> {
    fn style(&self, node: &XmlNode, element: &Owned, before: &[Owned], parent: &Style) -> Style {
        let inline = node.attr("style").map(css::declarations).unwrap_or_default();
        let context = Context { element, ancestors: &self.ancestors, before };
        let mut sheets: Vec<&Sheet> = vec![default_sheet()];
        sheets.extend(self.sheets.iter());
        let found = css::cascade(&sheets, &context, &inline);
        let mut style = compute(parent, &found, self.rem);
        // Presentational attributes, beneath every rule.
        if style.width == Len::Auto
            && let Some(width) = node.attr("width").and_then(|w| length(w, style.size, self.rem))
        {
            style.width = width;
        }
        if style.height == Len::Auto
            && let Some(height) = node.attr("height").and_then(|h| length(h, style.size, self.rem))
        {
            style.height = height;
        }
        if let Some(align) = node.attr("align") {
            let align = align.to_ascii_lowercase();
            // `align` floats a picture or a table, as Chromium's presentational hints do.
            if matches!(element.name.as_str(), "img" | "table" | "object" | "video") {
                if style.float == Float::None && !style.position.out_of_flow() {
                    style.float = match align.as_str() {
                        "left" => Float::Left,
                        "right" => Float::Right,
                        _ => Float::None,
                    };
                    blockify(&mut style);
                }
            } else {
                style.align = match align.as_str() {
                    "center" => Align::Center,
                    "right" => Align::End,
                    "justify" => Align::Justify,
                    _ => style.align,
                };
            }
        }
        if let Some(span) = node.attr("colspan").and_then(|s| s.trim().parse().ok()) {
            style.span = usize::clamp(span, 1, 1000);
        }
        style
    }

    fn id(&mut self, node: &XmlNode) -> Option<usize> {
        let id = node.attr("id").or_else(|| node.attr("name").filter(|_| tag(node) == "a"))?;
        self.ids.push(id.to_owned());
        Some(self.ids.len() - 1)
    }

    fn picture(&self, href: &str, style: &Style) -> Option<Picture> {
        let path = self.source.resolve(&self.base, href)?;
        let bytes = self.source.bytes(&path)?;
        let size = image_size(&bytes)?;
        Some(Picture { bytes, size, width: style.width, height: style.height, max_width: style.max_width })
    }

    /// The children of `node`, styled in place.
    fn children(&mut self, node: &XmlNode, style: &Style, out: &mut Vec<Item>) {
        let elements: Vec<&XmlNode> = node.children.iter().filter(|child| child.name != "#text").collect();
        let count = elements.len();
        let mut before: Vec<Owned> = Vec::new();
        let mut types: HashMap<String, (usize, usize)> = HashMap::new();
        for element in &elements {
            types.entry(tag(element).to_ascii_lowercase()).or_default().1 += 1;
        }
        let mut index = 0;
        for child in &node.children {
            if child.name == "#text" {
                let text = match style.transform {
                    Some("uppercase") => child.text.to_uppercase(),
                    Some("lowercase") => child.text.to_lowercase(),
                    _ => child.text.clone(),
                };
                self.markup += text.len();
                out.push(Item::Inline(Inline::Text {
                    text,
                    style: Arc::new(style.clone()),
                    link: self.link,
                    anchors: self.anchors.clone(),
                }));
                continue;
            }
            let name = tag(child).to_ascii_lowercase();
            let entry = types.entry(name.clone()).or_default();
            let element = owned(child, index, count, entry.0, entry.1);
            entry.0 += 1;
            index += 1;
            self.element(child, &element, &before, style, out);
            before.push(element);
        }
    }

    fn element(&mut self, node: &XmlNode, element: &Owned, before: &[Owned], parent: &Style, out: &mut Vec<Item>) {
        if self.markup > MAX_MARKUP {
            return;
        }
        let name = element.name.as_str();
        if matches!(name, "head" | "script" | "style" | "iframe" | "embed" | "foreignobject" | "template" | "noscript" | "annotation" | "annotation-xml") {
            return;
        }
        let style = self.style(node, element, before, parent);
        if style.display == Display::None {
            return;
        }
        let id = self.id(node);
        if node.name.starts_with("svg:") || name == "svg" {
            if let Some(svg) = self.svg(node, &style) {
                out.push(Item::Inline(svg));
            }
            return;
        }
        if node.name.starts_with("math:") || name == "math" {
            out.push(Item::Inline(Inline::Math {
                tex: super::mathml::tex(node),
                display: node.attr("display") == Some("block") || style.display == Display::Block,
            }));
            return;
        }
        match name {
            "br" => return out.push(Item::Inline(Inline::Break)),
            "img" | "image" | "input" => {
                let href = node.attr("src").or_else(|| node.attr("href")).or_else(|| node.attr("xlink:href")).unwrap_or("").trim();
                match self.picture(href, &style) {
                    // A floated or positioned picture is a box of its own.
                    Some(mut picture) if style.float != Float::None || style.position != Position::Static => {
                        // The box takes the element's width; the picture fills it.
                        picture.width = if style.width == Len::Auto { Len::Auto } else { Len::Percent(100.) };
                        picture.max_width = Len::Auto;
                        out.push(Item::Block(Block {
                            content: Content::Text(vec![Inline::Picture(picture)]),
                            style: Arc::new(style),
                            marker: None,
                            ids: id.into_iter().collect(),
                        }));
                    }
                    Some(picture) => out.push(Item::Inline(Inline::Picture(picture))),
                    None if name == "img" => {
                        if let Some(alt) = node.attr("alt").filter(|alt| !alt.is_empty()) {
                            out.push(Item::Inline(Inline::Text { text: alt.to_owned(), style: Arc::new(style), link: self.link, anchors: self.anchors.clone() }));
                        }
                    }
                    None => {}
                }
                return;
            }
            "object" => {
                let data = node.attr("data").unwrap_or("");
                if let Some(picture) = self.picture(data, &style) {
                    return out.push(Item::Inline(Inline::Picture(picture)));
                }
            }
            "audio" | "video" => {
                let src = node.attr("src").map(str::to_owned).or_else(|| {
                    node.children.iter().find(|c| tag(c) == "source").and_then(|s| s.attr("src")).map(str::to_owned)
                });
                let path = src.and_then(|src| self.source.resolve(&self.base, src.split('#').next().unwrap_or(&src)));
                if name == "video" {
                    let poster = node.attr("poster").and_then(|poster| self.picture(poster, &style));
                    let media = path.as_ref().and_then(|path| Some((path, self.source.bytes(path)?))).map(|(path, bytes)| {
                        let file = path.rsplit('/').next().unwrap_or("video").to_owned();
                        self.videos.push(Sound { bytes, name: file });
                        self.videos.len() - 1
                    });
                    let title = node.attr("title").or_else(|| node.attr("aria-label")).filter(|title| !title.is_empty()).map(str::to_owned);
                    return out.push(Item::Inline(Inline::Video(Video {
                        poster,
                        media,
                        title,
                        width: style.width,
                        height: style.height,
                        max_width: style.max_width,
                    })));
                }
                if let Some(bytes) = path.as_ref().and_then(|path| self.source.bytes(path)) {
                    let file = path.as_deref().and_then(|p| p.rsplit('/').next()).unwrap_or("audio").to_owned();
                    self.sounds.push(Sound { bytes, name: file });
                    out.push(Item::Inline(Inline::Audio(self.sounds.len() - 1)));
                }
                return;
            }
            "hr" => {
                return out.push(Item::Block(Block { style: Arc::new(style), content: Content::Rule, marker: None, ids: id.into_iter().collect() }));
            }
            _ => {}
        }
        let link = (name == "a").then(|| node.attr("href").or_else(|| node.attr("xlink:href"))).flatten().and_then(|href| {
            let target = match self.source.chapter(&self.base, href) {
                Some((index, anchor)) => Link::Chapter { index, anchor },
                None => Link::Web(super::external_url(href)?),
            };
            self.links.push(target);
            Some(self.links.len() - 1)
        });
        let saved_link = self.link;
        if link.is_some() {
            self.link = link;
        }
        self.ancestors.push(element.clone());
        let inline = style.display == Display::Inline;
        if inline {
            let opened = id.is_some();
            if let Some(id) = id {
                self.anchors.push(id);
            }
            self.children(node, &style, out);
            if opened {
                self.anchors.pop();
            }
        } else {
            let mut items = Vec::new();
            self.children(node, &style, &mut items);
            let block = self.block(style, items, id, name);
            out.push(Item::Block(block));
        }
        self.ancestors.pop();
        self.link = saved_link;
    }

    /// A block from its children: one paragraph of inline pieces, or blocks with the inline runs
    /// between them in anonymous ones.
    fn block(&self, style: Style, items: Vec<Item>, id: Option<usize>, name: &str) -> Block {
        let style = Arc::new(style);
        let ids: Vec<usize> = id.into_iter().collect();
        if matches!(style.display, Display::Table) {
            let mut rows: Vec<Vec<Block>> = Vec::new();
            let mut caption: Vec<Block> = Vec::new();
            fn gather(items: Vec<Item>, rows: &mut Vec<Vec<Block>>, caption: &mut Vec<Block>) {
                for item in items {
                    let Item::Block(block) = item else { continue };
                    match block.style.display {
                        Display::Row => {
                            let cells = match block.content {
                                Content::Blocks(cells) => cells,
                                Content::Text(_) | Content::Table(_) | Content::Rule => Vec::new(),
                            };
                            rows.push(cells.into_iter().filter(|c| c.style.display == Display::Cell).collect());
                        }
                        Display::RowGroup => {
                            if let Content::Blocks(inner) = block.content {
                                gather(inner.into_iter().map(Item::Block).collect(), rows, caption);
                            }
                        }
                        Display::Caption => caption.push(block),
                        _ => {}
                    }
                }
            }
            gather(items, &mut rows, &mut caption);
            let table = Block { style: style.clone(), content: Content::Table(rows), marker: None, ids: ids.clone() };
            if caption.is_empty() {
                return table;
            }
            caption.push(table);
            return Block { style: Arc::new(Style { display: Display::Block, ..Style::default() }), content: Content::Blocks(caption), marker: None, ids };
        }
        let _ = name;
        let has_blocks = items.iter().any(|item| matches!(item, Item::Block(_)));
        if !has_blocks {
            let inlines = collapse(items.into_iter().filter_map(|item| match item {
                Item::Inline(inline) => Some(inline),
                Item::Block(_) => None,
            }).collect());
            return Block { style, content: Content::Text(inlines), marker: None, ids };
        }
        let mut blocks = Vec::new();
        let mut pending: Vec<Inline> = Vec::new();
        let anonymous = |pending: &mut Vec<Inline>, blocks: &mut Vec<Block>, style: &Arc<Style>| {
            let inlines = collapse(std::mem::take(pending));
            if !inlines.is_empty() {
                let anonymous = Style { display: Display::Block, ..style.inherited() };
                blocks.push(Block { style: Arc::new(anonymous), content: Content::Text(inlines), marker: None, ids: Vec::new() });
            }
        };
        for item in items {
            match item {
                Item::Inline(inline) => pending.push(inline),
                Item::Block(block) => {
                    anonymous(&mut pending, &mut blocks, &style);
                    blocks.push(block);
                }
            }
        }
        anonymous(&mut pending, &mut blocks, &style);
        Block { style, content: Content::Blocks(blocks), marker: None, ids }
    }

    /// Inline SVG with its pictures inlined and its size, as `resource` serializes it.
    fn svg(&mut self, node: &XmlNode, style: &Style) -> Option<Inline> {
        let view: Vec<f32> = node
            .attr("viewBox")
            .unwrap_or("")
            .split([' ', ','])
            .filter(|p| !p.is_empty())
            .filter_map(|p| p.parse().ok())
            .collect();
        let width = match style.width {
            Len::Px(px) => Some(px),
            _ => view.get(2).copied(),
        };
        let height = match style.height {
            Len::Px(px) => Some(px),
            _ => view.get(3).copied(),
        };
        let (width, height) = match (width, height, view.get(2), view.get(3)) {
            (Some(w), Some(h), _, _) => (w, h),
            (Some(w), None, Some(vw), Some(vh)) => (w, w * vh / vw.max(1.)),
            _ => (300., 150.),
        };
        let mut markup = String::new();
        self.serialize_svg(node, &mut markup, 0);
        self.markup += markup.len();
        (width > 0. && height > 0.).then(|| Inline::Svg { markup: markup.into(), size: (width.min(16_384.), height.min(16_384.)) })
    }

    fn serialize_svg(&self, node: &XmlNode, out: &mut String, depth: usize) {
        use std::fmt::Write;
        if depth > 64 {
            return;
        }
        if node.name == "#text" {
            out.push_str(&super::xml::escape(&node.text));
            return;
        }
        let name = tag(node);
        if matches!(name, "script" | "foreignObject" | "foreignobject") {
            return;
        }
        let _ = write!(out, "<{name}");
        if depth == 0 {
            out.push_str(" xmlns=\"http://www.w3.org/2000/svg\" xmlns:xlink=\"http://www.w3.org/1999/xlink\"");
        }
        for (key, value) in &node.attrs {
            let value = if key == "href" || key == "xlink:href" {
                if value.starts_with('#') {
                    value.clone()
                } else {
                    match self.source.resolve(&self.base, value).and_then(|path| Some((self.source.bytes(&path)?, path))) {
                        Some((bytes, path)) => {
                            use base64::Engine;
                            let mime = self.source.media_type(&path).unwrap_or_else(|| "image/png".into());
                            if !mime.starts_with("image/") || mime == "image/svg+xml" {
                                continue;
                            }
                            format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes.as_slice()))
                        }
                        None => continue,
                    }
                }
            } else {
                value.clone()
            };
            if key.starts_with("on") {
                continue;
            }
            let _ = write!(out, " {key}=\"{}\"", super::xml::escape(&value));
        }
        out.push('>');
        for child in &node.children {
            self.serialize_svg(child, out, depth + 1);
        }
        let _ = write!(out, "</{name}>");
    }
}

enum Item {
    Inline(Inline),
    Block(Block),
}

/// The browser's white space: runs collapse to one space, trimmed at the paragraph's ends and
/// around breaks; `white-space: pre` keeps its own.
fn collapse(items: Vec<Inline>) -> Vec<Inline> {
    let mut out: Vec<Inline> = Vec::new();
    let mut last_space = true;
    for item in items {
        match item {
            Inline::Text { text, style, link, anchors } if style.pre => {
                last_space = text.ends_with([' ', '\n']);
                out.push(Inline::Text { text, style, link, anchors });
            }
            Inline::Text { text, style, link, anchors } => {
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
                    out.push(Inline::Text { text: collapsed, style, link, anchors });
                }
            }
            Inline::Break => {
                trim_end(&mut out);
                out.push(Inline::Break);
                last_space = true;
            }
            other => {
                out.push(other);
                last_space = false;
            }
        }
    }
    trim_end(&mut out);
    out
}

fn trim_end(items: &mut Vec<Inline>) {
    if let Some(Inline::Text { text, style, .. }) = items.last_mut()
        && !style.pre
    {
        let trimmed = text.trim_end_matches(' ').len();
        text.truncate(trimmed);
        if text.is_empty() {
            items.pop();
        }
    }
}

/// List markers for a block's items, as `list-style-type` counts them.
fn number_lists(block: &mut Block) {
    match &mut block.content {
        Content::Blocks(children) => {
            let mut counter = 0i64;
            for child in children.iter_mut() {
                if child.style.display == Display::ListItem {
                    counter += 1;
                    child.marker = marker(&child.style.list_style, counter);
                }
                number_lists(child);
            }
        }
        Content::Table(rows) => rows.iter_mut().flatten().for_each(number_lists),
        Content::Text(_) | Content::Rule => {}
    }
}

fn marker(kind: &str, number: i64) -> Option<String> {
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
        let table = [(1000, "m"), (900, "cm"), (500, "d"), (400, "cd"), (100, "c"), (90, "xc"), (50, "l"), (40, "xl"), (10, "x"), (9, "ix"), (5, "v"), (4, "iv"), (1, "i")];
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
    Some(match kind {
        "none" => return None,
        "disc" => "•".into(),
        "circle" => "◦".into(),
        "square" => "▪".into(),
        "lower-alpha" | "lower-latin" => format!("{}.", letters(number, false)),
        "upper-alpha" | "upper-latin" => format!("{}.", letters(number, true)),
        "lower-roman" => format!("{}.", roman(number, false)),
        "upper-roman" => format!("{}.", roman(number, true)),
        _ => format!("{number}."),
    })
}

/// A chapter's root (`html`, or the SVG of an SVG chapter), its sheets and where it sits.
pub fn build(root: &XmlNode, base: &str, sheets: Vec<Sheet>, source: &dyn Source) -> Page {
    let mut builder = Builder {
        source,
        sheets,
        base: base.to_owned(),
        rem: 16.,
        ids: Vec::new(),
        links: Vec::new(),
        sounds: Vec::new(),
        videos: Vec::new(),
        ancestors: Vec::new(),
        anchors: Vec::new(),
        link: None,
        markup: 0,
    };
    let html = root
        .children
        .iter()
        .find(|node| tag(node) == "html" || tag(node) == "svg")
        .or_else(|| (tag(root) == "html").then_some(root));
    let mut out = Vec::new();
    match html {
        Some(html) => {
            let element = owned(html, 0, 1, 0, 1);
            builder.element(html, &element, &[], &Style::default(), &mut out);
        }
        None => builder.children(root, &Style::default(), &mut out),
    }
    let mut root = match out.into_iter().next() {
        Some(Item::Block(block)) => block,
        Some(Item::Inline(inline)) => Block {
            style: Arc::new(Style { display: Display::Block, ..Style::default() }),
            content: Content::Text(vec![inline]),
            marker: None,
            ids: Vec::new(),
        },
        None => return Page::default(),
    };
    number_lists(&mut root);
    let styled = builder.sheets.iter().any(|sheet| !sheet.rules.is_empty() || !sheet.fonts.is_empty());
    Page {
        root: Some(root),
        ids: builder.ids,
        links: builder.links,
        sounds: builder.sounds,
        videos: builder.videos,
        styled,
        ..Page::default()
    }
}

#[cfg(test)]
mod tests {
    use super::{Block, Content, Display, Float, Inline, Len, Link, Position, Source, build, color, length};
    use crate::ui::right_panel::preview::css;
    use std::sync::Arc;

    struct Book;

    /// A 2x1 PNG.
    fn png() -> Vec<u8> {
        let mut bytes = Vec::new();
        image::DynamicImage::new_rgba8(2, 1).write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png).unwrap();
        bytes
    }

    impl Source for Book {
        fn bytes(&self, path: &str) -> Option<Arc<Vec<u8>>> {
            match path {
                "fig.png" => Some(Arc::new(png())),
                "clip.mp4" => Some(Arc::new(b"video".to_vec())),
                _ => None,
            }
        }
        fn resolve(&self, _: &str, href: &str) -> Option<String> {
            Some(href.to_owned())
        }
        fn chapter(&self, _: &str, href: &str) -> Option<(usize, Option<String>)> {
            href.strip_prefix("two.xhtml").map(|rest| (1, rest.strip_prefix('#').map(str::to_owned)))
        }
        fn media_type(&self, _: &str) -> Option<String> {
            None
        }
    }

    #[test]
    fn chapters_cascade_their_styles_into_blocks() {
        let source = r#"<html xmlns="http://www.w3.org/1999/xhtml"><head><title>t</title></head><body><h1 class="title">Chapter <em>One</em></h1><p id="p1">It was <a href="two.xhtml#n1">a</a> <span style="color:#336699">dark</span> night.</p><ul><li>First</li><li>Second</li></ul><p class="hidden">x</p></body></html>"#;
        let root = crate::ui::right_panel::preview::xml::parse(source).unwrap();
        let sheet = css::parse(".title { font-size: 24px; text-align: center } .hidden { display: none } body { color: rgb(10, 20, 30) }");
        let page = build(&root, "one.xhtml", vec![sheet], &Book);
        assert!(page.styled);
        let html = page.root.unwrap();
        let Content::Blocks(html_children) = &html.content else { panic!("html") };
        let body = &html_children[0];
        assert_eq!(body.style.margin[0], Len::Px(8.));
        let Content::Blocks(blocks) = &body.content else { panic!("body") };
        assert_eq!(blocks.len(), 3);
        assert_eq!(blocks[0].style.size, 24.);
        assert_eq!(blocks[0].style.align, super::Align::Center);
        assert_eq!(blocks[0].style.weight, 700);
        let Content::Text(heading) = &blocks[0].content else { panic!("heading") };
        assert!(matches!(&heading[1], Inline::Text { text, style, .. } if text == "One" && style.italic));
        let Content::Text(paragraph) = &blocks[1].content else { panic!("paragraph") };
        let texts: Vec<&str> = paragraph.iter().filter_map(|i| match i { Inline::Text { text, .. } => Some(text.as_str()), _ => None }).collect();
        assert_eq!(texts.concat(), "It was a dark night.");
        assert!(matches!(&paragraph[1], Inline::Text { link: Some(0), .. }));
        assert_eq!(page.links, [Link::Chapter { index: 1, anchor: Some("n1".into()) }]);
        assert_eq!(page.ids, ["p1"]);
        assert_eq!(blocks[1].style.color, color("rgb(10,20,30)"));
        let Content::Blocks(items) = &blocks[2].content else { panic!("list") };
        assert_eq!(items[1].marker.as_deref(), Some("•"));
        assert_eq!(items[0].style.display, Display::ListItem);
        assert_eq!(length("1.5em", 10., 16.), Some(Len::Px(15.)));
        assert_eq!(length("12pt", 10., 16.), Some(Len::Px(16.)));
        assert_eq!(color("#fff"), color("white"));
    }

    /// The body's blocks of `body`, styled by `css`.
    fn body(body: &str, css_text: &str) -> Vec<Block> {
        let source = format!(r#"<html xmlns="http://www.w3.org/1999/xhtml"><body>{body}</body></html>"#);
        let root = crate::ui::right_panel::preview::xml::parse(&source).unwrap();
        let page = build(&root, "one.xhtml", vec![css::parse(css_text)], &Book);
        let Content::Blocks(html) = page.root.unwrap().content else { panic!("no html") };
        let Content::Blocks(blocks) = html[0].content.clone() else { panic!("no body") };
        blocks
    }

    #[test]
    fn floats_and_positioned_boxes_are_blocks_of_their_own() {
        // A drop cap: the floated letter is a box beside the paragraph's text.
        let blocks = body(r#"<p><span class="cap">O</span>nce upon a time.</p>"#, ".cap { float: left; font-size: 3em; line-height: 1 }");
        let Content::Blocks(parts) = &blocks[0].content else { panic!("{:?}", blocks[0].content) };
        assert_eq!(parts[0].style.float, Float::Left);
        assert_eq!(parts[0].style.display, Display::Block);
        assert!(matches!(&parts[1].content, Content::Text(text) if matches!(&text[0], Inline::Text { text, .. } if text == "nce upon a time.")));
        // `align` floats a picture, which becomes a box that fills its width.
        let blocks = body(r#"<p><img src="fig.png" align="right" width="40%"/>Text.</p>"#, "");
        let Content::Blocks(parts) = &blocks[0].content else { panic!() };
        assert_eq!(parts[0].style.float, Float::Right);
        assert_eq!(parts[0].style.width, Len::Percent(40.));
        let Content::Text(inlines) = &parts[0].content else { panic!() };
        assert!(matches!(&inlines[0], Inline::Picture(picture) if picture.width == Len::Percent(100.)));
        // Absolute positioning wins over a float, and keeps its offsets.
        let blocks = body(
            r#"<div class="box"><span class="badge">new</span>Box</div><p class="after">After</p>"#,
            ".box { position: relative; top: 2px } .badge { position: absolute; float: left; right: 8px; bottom: 10% } .after { clear: both }",
        );
        assert_eq!(blocks[0].style.position, Position::Relative);
        assert_eq!(blocks[0].style.inset[0], Len::Px(2.));
        let Content::Blocks(parts) = &blocks[0].content else { panic!() };
        assert_eq!(parts[0].style.position, Position::Absolute);
        assert_eq!(parts[0].style.float, Float::None);
        assert_eq!(parts[0].style.inset, [Len::Auto, Len::Px(8.), Len::Percent(10.), Len::Auto]);
        assert_eq!(blocks[1].style.clear, (true, true));
    }

    #[test]
    fn videos_keep_their_media_poster_and_size() {
        let source = r#"<html xmlns="http://www.w3.org/1999/xhtml"><body><p><video src="clip.mp4" poster="fig.png" width="320" title="The mill"/><video src="missing.mp4"/></p></body></html>"#;
        let root = crate::ui::right_panel::preview::xml::parse(source).unwrap();
        let page = build(&root, "one.xhtml", Vec::new(), &Book);
        assert_eq!(page.videos.len(), 1);
        assert_eq!(page.videos[0].name, "clip.mp4");
        let mut videos = Vec::new();
        fn walk(block: &Block, out: &mut Vec<super::Video>) {
            match &block.content {
                Content::Blocks(children) => children.iter().for_each(|child| walk(child, out)),
                Content::Text(inlines) => out.extend(inlines.iter().filter_map(|inline| match inline {
                    Inline::Video(video) => Some(video.clone()),
                    _ => None,
                })),
                _ => {}
            }
        }
        walk(page.root.as_ref().unwrap(), &mut videos);
        assert_eq!(videos.len(), 2);
        assert_eq!(videos[0].media, Some(0));
        assert_eq!(videos[0].title.as_deref(), Some("The mill"));
        assert_eq!(videos[0].width, Len::Px(320.));
        assert_eq!(videos[0].poster.as_ref().map(|poster| poster.size), Some((2., 1.)));
        assert_eq!(videos[1].media, None);
    }
}
