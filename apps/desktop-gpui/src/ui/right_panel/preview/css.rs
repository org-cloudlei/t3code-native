//! The CSS a book's chapter ships, as far as the EPUB page renderer can apply it: style rules
//! with the usual selectors and their specificity, `@media` for the screen, `@supports`,
//! `@font-face` and declarations with `!important`. Pseudo-elements and interactive pseudo-classes
//! never match, as no generated content or pointer state is drawn.

/// One `property: value` with its importance.
#[derive(Clone, Debug, PartialEq)]
pub struct Declaration {
    pub name: String,
    pub value: String,
    pub important: bool,
}

#[derive(Clone, Debug, PartialEq)]
enum Matcher {
    Exists,
    Equals(String),
    Includes(String),
    Dash(String),
    Prefix(String),
    Suffix(String),
    Substring(String),
}

#[derive(Clone, Debug, PartialEq)]
enum Simple {
    Type(String),
    Universal,
    Id(String),
    Class(String),
    Attr(String, Matcher),
    FirstChild,
    LastChild,
    OnlyChild,
    FirstOfType,
    LastOfType,
    Root,
    Empty,
    NthChild(i32, i32),
    Not(Vec<Simple>),
    /// A state or pseudo-element no drawn page has.
    Never,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Combinator {
    Descendant,
    Child,
    Next,
    Later,
}

/// A selector, rightmost compound first, each with the combinator to the compound on its left.
#[derive(Clone, Debug, PartialEq)]
pub struct Selector {
    parts: Vec<(Vec<Simple>, Option<Combinator>)>,
    pub specificity: (u32, u32, u32),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Rule {
    pub selectors: Vec<Selector>,
    pub declarations: Vec<Declaration>,
}

/// `@font-face`: a family's face and its sources.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FontFace {
    pub family: String,
    pub sources: Vec<String>,
    pub bold: bool,
    pub italic: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sheet {
    pub rules: Vec<Rule>,
    pub fonts: Vec<FontFace>,
    /// The browser's sheet is 0 and loses to an author's (1) whatever its specificity.
    pub origin: u8,
}

/// What an element offers the selectors: its name, id, classes and attributes, its place among
/// its parent's elements and among those of its type, and whether it is empty.
#[derive(Clone, Debug, Default)]
pub struct Owned {
    pub name: String,
    pub id: Option<String>,
    pub classes: Vec<String>,
    pub attrs: Vec<(String, String)>,
    pub index: usize,
    pub count: usize,
    pub type_index: usize,
    pub type_count: usize,
    pub empty: bool,
}

/// An element in place: itself, its ancestors (root first) and its earlier siblings (nearest
/// last).
pub struct Context<'a> {
    pub element: &'a Owned,
    pub ancestors: &'a [Owned],
    pub before: &'a [Owned],
}

fn strip_comments(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(at) = rest.find("/*") {
        out.push_str(&rest[..at]);
        match rest[at + 2..].find("*/") {
            Some(end) => rest = &rest[at + 2 + end + 2..],
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

/// The text up to the `}` that closes the block starting after `open`, skipping strings.
fn block(css: &str, open: usize) -> (usize, usize) {
    let bytes = css.as_bytes();
    let mut depth = 0usize;
    let mut quote: Option<u8> = None;
    let mut at = open;
    while at < bytes.len() {
        let b = bytes[at];
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) if b == b'\\' => at += 1,
            Some(_) => {}
            None => match b {
                b'"' | b'\'' => quote = Some(b),
                b'{' => depth += 1,
                b'}' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return (open + 1, at);
                    }
                }
                _ => {}
            },
        }
        at += 1;
    }
    (open + 1, bytes.len())
}

/// Whether a media query list applies to the screen.
pub fn media_matches(query: &str) -> bool {
    let query = query.trim().to_ascii_lowercase();
    if query.is_empty() {
        return true;
    }
    query.split(',').any(|part| {
        let part = part.trim();
        let (negated, part) = match part.strip_prefix("not ") {
            Some(rest) => (true, rest.trim()),
            None => (false, part.strip_prefix("only ").unwrap_or(part).trim()),
        };
        let kind = part.split(|c: char| c.is_whitespace() || c == '(').next().unwrap_or("");
        let typed = matches!(kind, "" | "and" | "all" | "screen");
        typed != negated
    })
}

/// `declarations` of a block: `name: value` pairs split at top-level semicolons.
pub fn declarations(text: &str) -> Vec<Declaration> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    let mut start = 0;
    let mut push = |piece: &str| {
        let Some((name, value)) = piece.split_once(':') else { return };
        let name = name.trim().to_ascii_lowercase();
        let mut value = value.trim().to_owned();
        let lower = value.to_ascii_lowercase();
        let important = match lower.rfind("!important") {
            Some(at) if lower[at..].trim() == "!important" => {
                value.truncate(at);
                true
            }
            _ => false,
        };
        let value = value.trim().to_owned();
        if !name.is_empty() && !value.is_empty() {
            out.push(Declaration { name, value, important });
        }
    };
    for (at, c) in text.char_indices() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None => match c {
                '"' | '\'' => quote = Some(c),
                '(' => depth += 1,
                ')' => depth -= 1,
                ';' if depth <= 0 => {
                    push(&text[start..at]);
                    start = at + 1;
                }
                _ => {}
            },
        }
    }
    push(&text[start..]);
    out
}

/// The `url(...)` references in a value, in order.
pub fn urls(value: &str) -> Vec<String> {
    let mut out = Vec::new();
    let lower = value.to_ascii_lowercase();
    let mut from = 0;
    while let Some(at) = lower[from..].find("url(") {
        let start = from + at + 4;
        let Some(end) = value[start..].find(')') else { break };
        let inner = value[start..start + end].trim().trim_matches(['"', '\'']).trim();
        out.push(inner.to_owned());
        from = start + end + 1;
    }
    out
}

fn font_face(text: &str) -> Option<FontFace> {
    let mut face = FontFace::default();
    for declaration in declarations(text) {
        match declaration.name.as_str() {
            "font-family" => face.family = unquote(&declaration.value),
            "src" => face.sources = urls(&declaration.value),
            "font-weight" => {
                face.bold = matches!(declaration.value.trim(), "bold" | "bolder")
                    || declaration.value.trim().parse::<f32>().is_ok_and(|w| w >= 600.)
            }
            "font-style" => face.italic = matches!(declaration.value.trim(), "italic" | "oblique"),
            _ => {}
        }
    }
    (!face.family.is_empty() && !face.sources.is_empty()).then_some(face)
}

pub fn unquote(value: &str) -> String {
    value.trim().trim_matches(['"', '\'']).trim().to_owned()
}

/// Parses a style sheet, keeping what applies to the screen.
pub fn parse(css: &str) -> Sheet {
    let mut sheet = Sheet { origin: 1, ..Sheet::default() };
    parse_into(&strip_comments(css), &mut sheet, 0);
    sheet
}

fn parse_into(css: &str, sheet: &mut Sheet, depth: usize) {
    let mut at = 0;
    let bytes = css.as_bytes();
    while at < bytes.len() {
        let rest = &css[at..];
        let trimmed = rest.trim_start();
        if trimmed.is_empty() {
            return;
        }
        at += rest.len() - trimmed.len();
        if let Some(after_at) = trimmed.strip_prefix('@') {
            let keyword: String = after_at.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
            let keyword = keyword.to_ascii_lowercase();
            let brace = trimmed.find('{');
            let semicolon = trimmed.find(';');
            if let Some(semicolon) = semicolon
                && brace.is_none_or(|brace| semicolon < brace)
            {
                at += semicolon + 1;
                continue;
            }
            let Some(brace) = brace else { return };
            let prelude = trimmed[1 + keyword.len()..brace].trim();
            let (start, end) = block(css, at + brace);
            let inner = &css[start..end];
            match keyword.as_str() {
                "media" if depth < 8 && media_matches(prelude) => parse_into(inner, sheet, depth + 1),
                "supports" | "document" if depth < 8 => parse_into(inner, sheet, depth + 1),
                "font-face" => sheet.fonts.extend(font_face(inner)),
                _ => {}
            }
            at = (end + 1).min(css.len());
            continue;
        }
        let Some(brace) = trimmed.find('{') else { return };
        let prelude = &trimmed[..brace];
        let (start, end) = block(css, at + brace);
        let selectors: Vec<Selector> = split_top(prelude, ',').iter().filter_map(|s| selector(s)).collect();
        if !selectors.is_empty() {
            sheet.rules.push(Rule { selectors, declarations: declarations(&css[start..end]) });
        }
        at = (end + 1).min(css.len());
    }
}

/// Splits at `separator` outside parentheses, brackets and strings.
fn split_top(text: &str, separator: char) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    let mut start = 0;
    for (at, c) in text.char_indices() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None => match c {
                '"' | '\'' => quote = Some(c),
                '(' | '[' => depth += 1,
                ')' | ']' => depth -= 1,
                c if c == separator && depth == 0 => {
                    out.push(&text[start..at]);
                    start = at + c.len_utf8();
                }
                _ => {}
            },
        }
    }
    out.push(&text[start..]);
    out
}

fn ident(text: &str) -> (String, &str) {
    let mut out = String::new();
    let mut chars = text.char_indices().peekable();
    let mut end = text.len();
    while let Some((at, c)) = chars.next() {
        if c == '\\' {
            if let Some((_, escaped)) = chars.next() {
                out.push(escaped);
            }
            continue;
        }
        if c.is_alphanumeric() || c == '-' || c == '_' || !c.is_ascii() {
            out.push(c);
        } else {
            end = at;
            break;
        }
    }
    (out, &text[end.min(text.len())..])
}

/// `an+b` of `:nth-child`.
fn nth(text: &str) -> Option<(i32, i32)> {
    let text = text.trim().to_ascii_lowercase().replace(' ', "");
    match text.as_str() {
        "odd" => return Some((2, 1)),
        "even" => return Some((2, 0)),
        _ => {}
    }
    match text.split_once('n') {
        Some((a, b)) => {
            let a = match a {
                "" | "+" => 1,
                "-" => -1,
                a => a.parse().ok()?,
            };
            let b = if b.is_empty() { 0 } else { b.parse().ok()? };
            Some((a, b))
        }
        None => Some((0, text.parse().ok()?)),
    }
}

fn compound(mut text: &str) -> Option<Vec<Simple>> {
    let mut out = Vec::new();
    while !text.is_empty() {
        let c = text.chars().next()?;
        match c {
            '*' => {
                out.push(Simple::Universal);
                text = &text[1..];
            }
            '#' => {
                let (name, rest) = ident(&text[1..]);
                out.push(Simple::Id(name));
                text = rest;
            }
            '.' => {
                let (name, rest) = ident(&text[1..]);
                out.push(Simple::Class(name));
                text = rest;
            }
            '[' => {
                let end = text.find(']')?;
                let inner = &text[1..end];
                text = &text[end + 1..];
                let ops = ["~=", "|=", "^=", "$=", "*=", "="];
                let found = ops.iter().find_map(|op| inner.find(op).map(|at| (at, *op)));
                let attr = |name: &str| name.trim().replace('|', ":").replace("\\:", ":").to_ascii_lowercase();
                let simple = match found {
                    None => Simple::Attr(attr(inner), Matcher::Exists),
                    Some((at, op)) => {
                        let name = attr(&inner[..at]);
                        let value = inner[at + op.len()..].trim();
                        let value = value.strip_suffix(" i").unwrap_or(value);
                        let value = unquote(value);
                        Simple::Attr(
                            name,
                            match op {
                                "~=" => Matcher::Includes(value),
                                "|=" => Matcher::Dash(value),
                                "^=" => Matcher::Prefix(value),
                                "$=" => Matcher::Suffix(value),
                                "*=" => Matcher::Substring(value),
                                _ => Matcher::Equals(value),
                            },
                        )
                    }
                };
                out.push(simple);
            }
            ':' => {
                let element = text.starts_with("::");
                let rest = text.trim_start_matches(':');
                let (name, after) = ident(rest);
                let name = name.to_ascii_lowercase();
                let (argument, after) = match after.strip_prefix('(') {
                    Some(inside) => {
                        let mut depth = 1;
                        let mut end = inside.len();
                        for (at, c) in inside.char_indices() {
                            match c {
                                '(' => depth += 1,
                                ')' => {
                                    depth -= 1;
                                    if depth == 0 {
                                        end = at;
                                        break;
                                    }
                                }
                                _ => {}
                            }
                        }
                        (Some(&inside[..end]), inside.get(end + 1..).unwrap_or(""))
                    }
                    None => (None, after),
                };
                text = after;
                if element || matches!(name.as_str(), "before" | "after" | "first-letter" | "first-line" | "selection" | "marker") {
                    return None;
                }
                out.push(match (name.as_str(), argument) {
                    ("first-child", _) => Simple::FirstChild,
                    ("last-child", _) => Simple::LastChild,
                    ("only-child", _) => Simple::OnlyChild,
                    ("first-of-type", _) => Simple::FirstOfType,
                    ("last-of-type", _) => Simple::LastOfType,
                    ("root", _) => Simple::Root,
                    ("empty", _) => Simple::Empty,
                    ("link" | "any-link", _) => Simple::Attr("href".into(), Matcher::Exists),
                    ("nth-child", Some(argument)) => {
                        let (a, b) = nth(argument)?;
                        Simple::NthChild(a, b)
                    }
                    ("not", Some(argument)) => Simple::Not(compound(argument.trim())?),
                    ("is" | "where" | "matches", Some(argument)) => compound(argument.trim())?.into_iter().next()?,
                    _ => Simple::Never,
                });
            }
            _ if c.is_alphabetic() || c == '_' || c == '\\' || c == '-' => {
                let (name, rest) = ident(text);
                // `svg|rect`: the namespace prefix names nothing the tree keeps.
                let (name, rest) = match rest.strip_prefix('|') {
                    Some(rest) => ident(rest),
                    None => (name, rest),
                };
                out.push(Simple::Type(name.to_ascii_lowercase()));
                text = rest;
            }
            '|' => text = &text[1..],
            _ => return None,
        }
    }
    (!out.is_empty()).then_some(out)
}

fn specificity(simples: &[Simple], total: &mut (u32, u32, u32)) {
    for simple in simples {
        match simple {
            Simple::Id(_) => total.0 += 1,
            Simple::Class(_)
            | Simple::Attr(..)
            | Simple::FirstChild
            | Simple::LastChild
            | Simple::OnlyChild
            | Simple::FirstOfType
            | Simple::LastOfType
            | Simple::Root
            | Simple::Empty
            | Simple::NthChild(..)
            | Simple::Never => total.1 += 1,
            Simple::Not(inner) => specificity(inner, total),
            Simple::Type(_) => total.2 += 1,
            Simple::Universal => {}
        }
    }
}

/// Parses one selector of a list.
pub fn selector(text: &str) -> Option<Selector> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let mut parts: Vec<(Vec<Simple>, Option<Combinator>)> = Vec::new();
    let mut pending: Option<Combinator> = None;
    let mut current = String::new();
    let mut depth = 0i32;
    let flush = |current: &mut String, pending: &mut Option<Combinator>, parts: &mut Vec<(Vec<Simple>, Option<Combinator>)>| -> Option<()> {
        if current.trim().is_empty() {
            return Some(());
        }
        let simples = compound(current.trim())?;
        parts.push((simples, pending.take()));
        current.clear();
        Some(())
    };
    for c in text.chars() {
        match c {
            '(' | '[' => {
                depth += 1;
                current.push(c);
            }
            ')' | ']' => {
                depth -= 1;
                current.push(c);
            }
            '>' | '+' | '~' if depth == 0 => {
                flush(&mut current, &mut pending, &mut parts)?;
                pending = Some(match c {
                    '>' => Combinator::Child,
                    '+' => Combinator::Next,
                    _ => Combinator::Later,
                });
            }
            c if c.is_whitespace() && depth == 0 => {
                if !current.trim().is_empty() {
                    flush(&mut current, &mut pending, &mut parts)?;
                    pending.get_or_insert(Combinator::Descendant);
                }
            }
            c => current.push(c),
        }
    }
    flush(&mut current, &mut pending, &mut parts)?;
    if parts.is_empty() {
        return None;
    }
    // Stored rightmost first: each compound keeps the combinator joining it to the one before.
    let mut ordered: Vec<(Vec<Simple>, Option<Combinator>)> = Vec::new();
    for index in (0..parts.len()).rev() {
        ordered.push((parts[index].0.clone(), if index == 0 { None } else { parts[index].1 }));
    }
    let mut total = (0, 0, 0);
    for (simples, _) in &ordered {
        specificity(simples, &mut total);
    }
    Some(Selector { parts: ordered, specificity: total })
}

fn attr<'a>(element: &'a Owned, name: &str) -> Option<&'a str> {
    element
        .attrs
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

fn matches_simple(simple: &Simple, element: &Owned, root: bool) -> bool {
    match simple {
        Simple::Type(name) => element.name.eq_ignore_ascii_case(name),
        Simple::Universal => true,
        Simple::Id(id) => element.id.as_deref() == Some(id.as_str()),
        Simple::Class(class) => element.classes.iter().any(|c| c == class),
        Simple::Attr(name, matcher) => {
            let Some(value) = attr(element, name) else { return false };
            match matcher {
                Matcher::Exists => true,
                Matcher::Equals(v) => value == v,
                Matcher::Includes(v) => value.split_whitespace().any(|word| word == v),
                Matcher::Dash(v) => value == v || value.starts_with(&format!("{v}-")),
                Matcher::Prefix(v) => !v.is_empty() && value.starts_with(v.as_str()),
                Matcher::Suffix(v) => !v.is_empty() && value.ends_with(v.as_str()),
                Matcher::Substring(v) => !v.is_empty() && value.contains(v.as_str()),
            }
        }
        Simple::FirstChild => element.index == 0,
        Simple::LastChild => element.index + 1 == element.count,
        Simple::OnlyChild => element.count == 1,
        Simple::FirstOfType => element.type_index == 0,
        Simple::LastOfType => element.type_index + 1 == element.type_count,
        Simple::Root => root,
        Simple::Empty => element.empty,
        Simple::NthChild(a, b) => {
            let n = element.index as i32 + 1;
            if *a == 0 { n == *b } else { (n - b) % a == 0 && (n - b) / a >= 0 }
        }
        Simple::Not(inner) => !inner.iter().all(|simple| matches_simple(simple, element, root)),
        Simple::Never => false,
    }
}

fn compound_matches(simples: &[Simple], element: &Owned, root: bool) -> bool {
    simples.iter().all(|simple| matches_simple(simple, element, root))
}

impl Selector {
    /// Whether the selector matches the element in its context. Sibling combinators look only at
    /// the element's own earlier siblings, not at its ancestors'.
    pub fn matches(&self, context: &Context) -> bool {
        let Some((first, combinator)) = self.parts.first() else { return false };
        compound_matches(first, context.element, context.ancestors.is_empty())
            && self.matches_from(1, context, context.ancestors.len(), Some(context.before), *combinator)
    }

    fn matches_from(
        &self,
        part: usize,
        context: &Context,
        depth: usize,
        before: Option<&[Owned]>,
        combinator: Option<Combinator>,
    ) -> bool {
        let Some((simples, next)) = self.parts.get(part) else {
            return true;
        };
        let ancestor = |at: usize| {
            context.ancestors.get(at).is_some_and(|element| compound_matches(simples, element, at == 0))
        };
        match combinator {
            None => true,
            Some(Combinator::Child) => match depth.checked_sub(1) {
                Some(at) => ancestor(at) && self.matches_from(part + 1, context, at, None, *next),
                None => false,
            },
            Some(Combinator::Descendant) => {
                (0..depth).rev().any(|at| ancestor(at) && self.matches_from(part + 1, context, at, None, *next))
            }
            Some(Combinator::Next) => before.and_then(|before| before.last()).is_some_and(|sibling| {
                compound_matches(simples, sibling, false) && self.matches_from(part + 1, context, depth, None, *next)
            }),
            Some(Combinator::Later) => before.is_some_and(|before| {
                before.iter().any(|sibling| {
                    compound_matches(simples, sibling, false) && self.matches_from(part + 1, context, depth, None, *next)
                })
            }),
        }
    }
}

/// A declaration's place in the cascade: importance, origin, specificity, source order.
type Precedence = (bool, u8, (u32, u32, u32), usize);

/// The declarations that apply to an element, in cascade order: by importance, origin,
/// specificity and source order, the inline style last among its level.
pub fn cascade<'s>(sheets: &[&'s Sheet], context: &Context, inline: &'s [Declaration]) -> Vec<&'s Declaration> {
    let mut found: Vec<(Precedence, &Declaration)> = Vec::new();
    let mut order = 0;
    for sheet in sheets {
        for rule in &sheet.rules {
            order += 1;
            let Some(best) = rule
                .selectors
                .iter()
                .filter(|selector| selector.matches(context))
                .map(|selector| selector.specificity)
                .max()
            else {
                continue;
            };
            for declaration in &rule.declarations {
                found.push(((declaration.important, sheet.origin, best, order), declaration));
            }
        }
    }
    for declaration in inline {
        found.push(((declaration.important, 1, (u32::MAX, 0, 0), usize::MAX), declaration));
    }
    found.sort_by_key(|(key, _)| *key);
    found.into_iter().map(|(_, declaration)| declaration).collect()
}

#[cfg(test)]
mod tests {
    use super::{Context, Owned, Sheet, cascade, media_matches, parse};

    fn element(name: &str, classes: &[&str], index: usize) -> Owned {
        Owned {
            name: name.into(),
            classes: classes.iter().map(|c| (*c).to_owned()).collect(),
            index,
            count: 2,
            type_index: index,
            type_count: 2,
            ..Owned::default()
        }
    }

    #[test]
    fn rules_cascade_by_specificity_and_order() {
        let sheet = parse(
            "/* c */ p { color: red; margin: 0 } .lead { color: blue !important } body p.lead { color: green } \
             @media print { p { color: gray } } @media screen and (min-width: 10px) { p { font-size: 2em } } \
             p::first-letter { color: pink } div > p + p { text-indent: 1em } \
             @font-face { font-family: \"Book Serif\"; src: url(../fonts/a.otf) format(\"opentype\"); font-weight: bold }",
        );
        assert_eq!(sheet.rules.len(), 5);
        assert_eq!(sheet.fonts.len(), 1);
        assert_eq!(sheet.fonts[0].family, "Book Serif");
        assert_eq!(sheet.fonts[0].sources, ["../fonts/a.otf"]);
        assert!(sheet.fonts[0].bold);
        let one = |name: &str| Owned { name: name.into(), count: 1, type_count: 1, ..Owned::default() };
        let ancestors = [one("html"), one("body"), one("div")];
        let first = element("p", &[], 0);
        let second = element("p", &["lead"], 1);
        let before = [first.clone()];
        let sheets: [&Sheet; 1] = [&sheet];
        let context = Context { element: &second, ancestors: &ancestors, before: &before };
        let applied: Vec<(String, String)> =
            cascade(&sheets, &context, &[]).into_iter().map(|d| (d.name.clone(), d.value.clone())).collect();
        let last = |name: &str| applied.iter().rev().find(|(n, _)| n == name).map(|(_, v)| v.as_str());
        assert_eq!(last("color"), Some("blue"));
        assert_eq!(last("font-size"), Some("2em"));
        assert_eq!(last("text-indent"), Some("1em"));
        let alone = Context { element: &first, ancestors: &ancestors, before: &[] };
        let plain: Vec<String> = cascade(&sheets, &alone, &[]).into_iter().map(|d| d.value.clone()).collect();
        assert!(plain.contains(&"red".to_owned()) && !plain.contains(&"1em".to_owned()));
        let elsewhere = [one("html"), one("body"), one("section")];
        let outside = Context { element: &second, ancestors: &elsewhere, before: &before };
        let found: Vec<String> = cascade(&sheets, &outside, &[]).into_iter().map(|d| d.value.clone()).collect();
        assert!(!found.contains(&"1em".to_owned()) && found.contains(&"green".to_owned()));
        assert!(media_matches("only screen"));
        assert!(!media_matches("print"));
        assert!(!media_matches("amzn-kf8"));
        assert!(media_matches("not print"));
    }
}
