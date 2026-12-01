//! `openRtf`: a rich text file read into pages of styled text, as the web's converter writes
//! them for `DocumentPages`: each page one paragraph that keeps its white space, with its
//! footnotes after a rule. Bytes decode in the font's code page.

use super::pages::{Block, Document, Inline, Marks, TextKind};
use encoding_rs::Encoding;
use std::collections::HashMap;

const MAX_BYTES: usize = 8 * 1024 * 1024;
const MAX_CONTENT: usize = 8 * 1024 * 1024;
const MAX_PAGES: usize = 500;
const MAX_DEPTH: usize = 100;

fn character(word: &str) -> Option<&'static str> {
    Some(match word {
        "~" => "\u{a0}",
        "_" => "\u{2011}",
        "-" => "\u{ad}",
        "tab" => "\t",
        "endash" => "–",
        "emdash" => "—",
        "bullet" => "•",
        "lquote" => "‘",
        "rquote" => "’",
        "ldblquote" => "“",
        "rdblquote" => "”",
        "enspace" => "\u{2002}",
        "emspace" => "\u{2003}",
        "qmspace" => "\u{2005}",
        "zwbo" => "\u{200b}",
        "zwnj" => "\u{200c}",
        "zwj" => "\u{200d}",
        "ltrmark" => "\u{200e}",
        "rtlmark" => "\u{200f}",
        _ => return None,
    })
}

fn underline(word: &str) -> bool {
    matches!(
        word,
        "ul" | "uld" | "uldash" | "uldashd" | "uldashdd" | "uldb" | "ulhair" | "ulhwave"
            | "ulldash" | "ulth" | "ulthd" | "ulthdash" | "ulthdashd" | "ulthdashdd"
            | "ulthldash" | "ululdbwave" | "ulw" | "ulwave"
    )
}

/// `rtfCodePageLabel`.
fn code_page(page: i64) -> Option<&'static Encoding> {
    let label = match page {
        0 => "windows-1252".to_owned(),
        866 => "ibm866".into(),
        65001 => "utf-8".into(),
        932 => "shift_jis".into(),
        936 => "gbk".into(),
        949 => "euc-kr".into(),
        950 => "big5".into(),
        874 => "windows-874".into(),
        10000 => "macintosh".into(),
        54936 => "gb18030".into(),
        other => format!("windows-{other}"),
    };
    Encoding::for_label(label.as_bytes())
}

fn charset(set: i64, current: &'static Encoding) -> Option<&'static Encoding> {
    let label = match set {
        0 => "windows-1252",
        1 => return Some(current),
        77 => "macintosh",
        128 => "shift_jis",
        129 => "euc-kr",
        134 => "gbk",
        136 => "big5",
        161 => "windows-1253",
        162 => "windows-1254",
        163 => "windows-1258",
        177 => "windows-1255",
        178 => "windows-1256",
        186 => "windows-1257",
        204 => "windows-1251",
        222 => "windows-874",
        238 => "windows-1250",
        255 => "ibm866",
        _ => return None,
    };
    Encoding::for_label(label.as_bytes())
}

#[derive(Clone)]
struct State {
    skip: bool,
    nested_table_properties: bool,
    deleted: bool,
    hidden_text: bool,
    in_table: bool,
    marks: Marks,
    uc: i64,
    font: i64,
    font_table: bool,
    font_file: bool,
    decoder: &'static Encoding,
}

const SKIPPED: &[&str] = &[
    "colortbl", "stylesheet", "info", "pict", "object", "fldinst", "sp", "shprslt",
    "nonesttables", "header", "headerl", "headerr", "headerf", "footer", "footerl", "footerr",
    "footerf", "filetbl", "datastore", "themedata",
];

struct Reader<'a> {
    source: &'a [u8],
    state: State,
    stack: Vec<State>,
    fonts: HashMap<i64, &'static Encoding>,
    default_font: i64,
    /// The page being read, as `html` is in the web's converter.
    html: Vec<Inline>,
    pages: Vec<Document>,
    completed: usize,
    length: usize,
    notes: Vec<Vec<Inline>>,
    note_count: usize,
    note_depth: Option<usize>,
    note_parent: Vec<Inline>,
    nested_row_end: Option<usize>,
    run: String,
    run_marks: Marks,
    fallback: i64,
    encoded: Vec<u8>,
}

fn starts_with_at(source: &[u8], at: usize, pattern: &[u8]) -> bool {
    source.get(at..at + pattern.len()) == Some(pattern)
}

fn skip_breaks(source: &[u8], mut at: usize) -> usize {
    while matches!(source.get(at), Some(b'\r' | b'\n')) {
        at += 1;
    }
    at
}

/// `\name` at `at` not followed by a letter.
fn control_at(source: &[u8], at: usize, name: &[u8]) -> Option<usize> {
    if source.get(at) != Some(&b'\\') || !starts_with_at(source, at + 1, name) {
        return None;
    }
    let end = at + 1 + name.len();
    (!source.get(end).is_some_and(u8::is_ascii_alphabetic)).then_some(end)
}

impl<'a> Reader<'a> {
    fn hidden(&self) -> bool {
        self.state.skip || self.state.deleted || self.state.hidden_text
    }

    fn too_much(&self) -> Result<(), &'static str> {
        if self.completed + self.length + self.run.len() > MAX_CONTENT {
            Err("This rich text document has too much content to preview.")
        } else {
            Ok(())
        }
    }

    fn decode_bytes(&mut self) {
        if self.encoded.is_empty() {
            return;
        }
        let decoder = self.fonts.get(&self.state.font).copied().unwrap_or(self.state.decoder);
        let (text, _) = decoder.decode_without_bom_handling(&self.encoded);
        self.run.push_str(&text);
        self.encoded.clear();
    }

    fn push(&mut self, item: Inline) {
        if let Inline::Text(text, _) = &item {
            self.length += text.len();
        } else {
            self.length += 1;
        }
        self.html.push(item);
    }

    fn flush(&mut self) -> Result<(), &'static str> {
        self.decode_bytes();
        self.too_much()?;
        if self.run.is_empty() {
            return Ok(());
        }
        let text = std::mem::take(&mut self.run);
        let marks = Marks {
            pre: true,
            ..self.run_marks
        };
        self.push(Inline::Text(text, marks));
        Ok(())
    }

    fn emit(&mut self, value: &str, skip: bool) -> Result<(), &'static str> {
        if self.fallback > 0 {
            self.fallback -= 1;
            return Ok(());
        }
        if skip {
            return Ok(());
        }
        self.decode_bytes();
        self.run_marks = self.state.marks;
        self.run.push_str(value);
        self.too_much()
    }

    fn emit_byte(&mut self, value: u8) {
        if self.fallback > 0 {
            self.fallback -= 1;
        } else if !self.hidden() {
            if self.encoded.is_empty() && self.run.is_empty() {
                self.run_marks = self.state.marks;
            }
            self.encoded.push(value);
        }
    }

    fn line_break(&mut self) {
        if self.state.in_table {
            self.push(Inline::Text(" ".into(), Marks { pre: true, ..Marks::default() }));
        } else {
            self.push(Inline::Break);
        }
    }

    fn ends_with_break(&self) -> bool {
        matches!(self.html.last(), Some(Inline::Break))
    }

    fn finish_page(&mut self) -> Result<(), &'static str> {
        if self.pages.len() >= MAX_PAGES {
            return Err("Rich text preview limited to 500 pages.");
        }
        let mut blocks = vec![Block::Text(TextKind::P, std::mem::take(&mut self.html))];
        let notes = std::mem::take(&mut self.notes);
        if !notes.is_empty() {
            blocks.push(Block::Rule);
            blocks.extend(notes.into_iter().map(|note| Block::Text(TextKind::P, note)));
        }
        self.pages.push(Document { blocks });
        self.completed += self.length;
        self.length = 0;
        self.nested_row_end = None;
        Ok(())
    }

    fn enter_group(&mut self) -> Result<(), &'static str> {
        if self.stack.len() > MAX_DEPTH {
            return Err("This rich text document is nested too deeply.");
        }
        self.stack.push(self.state.clone());
        Ok(())
    }

    /// Where the Unicode text of `\upr`'s `{\*\ud …}` group starts.
    fn unicode_body(&self, start: usize) -> Option<usize> {
        let source = self.source;
        let mut depth = 0usize;
        let mut at = start;
        loop {
            match source.get(at)? {
                b'{' => {
                    depth += 1;
                    at += 1;
                }
                b'}' if depth > 0 => {
                    depth -= 1;
                    at += 1;
                    if depth == 0 {
                        let mut next = skip_breaks(source, at);
                        if source.get(next) != Some(&b'{') {
                            return None;
                        }
                        next = skip_breaks(source, next + 1);
                        if source.get(next) != Some(&b'\\') || source.get(next + 1) != Some(&b'*') {
                            return None;
                        }
                        next = skip_breaks(source, next + 2);
                        let mut end = control_at(source, next, b"ud")?;
                        if source.get(end).is_some_and(|b| b.is_ascii_digit() || *b == b'-') {
                            return None;
                        }
                        if source.get(end) == Some(&b' ') {
                            end += 1;
                        }
                        return Some(end);
                    }
                }
                b'\\' => {
                    if starts_with_at(source, at + 1, b"bin") {
                        let digits: Vec<u8> = source[at + 4..]
                            .iter()
                            .take_while(|b| b.is_ascii_digit())
                            .copied()
                            .collect();
                        if !digits.is_empty() {
                            let count: usize = std::str::from_utf8(&digits).ok()?.parse().ok()?;
                            at += 4 + digits.len();
                            if source.get(at) == Some(&b' ') {
                                at += 1;
                            }
                            at += count;
                            continue;
                        }
                    }
                    at += 2;
                }
                _ if depth == 0 => return None,
                _ => at += 1,
            }
        }
    }

    fn word(&mut self, word: &str, arg: i64, at: &mut usize) -> Result<(), &'static str> {
        let source = self.source;
        if word == "bin" {
            if arg < 0 || arg as usize > source.len() - *at {
                return Err("Invalid rich text binary data.");
            }
            *at += arg as usize;
        }
        if self.fallback > 0 {
            self.fallback -= 1;
            return Ok(());
        }
        match word {
            "fonttbl" => {
                self.state.font_table = true;
                self.state.skip = true;
            }
            "deff" => {
                self.state.font = arg;
                self.default_font = arg;
            }
            "f" => self.state.font = arg,
            "fcharset" if self.state.font_table => {
                if let Some(encoding) = charset(arg, self.state.decoder) {
                    self.fonts.insert(self.state.font, encoding);
                }
            }
            "fontfile" => self.state.font_file = true,
            "upr" => {
                if let Some(body) = self.unicode_body(*at) {
                    self.enter_group()?;
                    *at = body;
                }
            }
            "cpg" if self.state.font_table && !self.state.font_file => {
                if let Some(encoding) = code_page(arg) {
                    self.fonts.insert(self.state.font, encoding);
                }
            }
            _ if SKIPPED.contains(&word) => self.state.skip = true,
            "mac" => self.state.decoder = encoding_rs::MACINTOSH,
            "ansicpg" => {
                self.state.decoder =
                    code_page(arg).ok_or("This rich text code page is not supported.")?;
            }
            "b" => self.state.marks.bold = arg != 0,
            "i" => self.state.marks.italic = arg != 0,
            _ if underline(word) => self.state.marks.underline = arg != 0,
            "ulnone" => self.state.marks.underline = false,
            "strike" | "striked" => self.state.marks.strike = arg != 0,
            "deleted" => self.state.deleted = arg != 0,
            "v" => self.state.hidden_text = arg != 0,
            "intbl" | "pard" => self.state.in_table = word == "intbl",
            "plain" => {
                self.state.deleted = false;
                self.state.hidden_text = false;
                self.state.marks = Marks::default();
                self.state.font = self.default_font;
            }
            "uc" => self.state.uc = arg.clamp(0, 10),
            "u" => {
                self.fallback = 0;
                let code = if arg < 0 { arg + 65536 } else { arg };
                // TextEdit writes a soft line break as U+2028, where Chromium does not break.
                if code != 0x2028 {
                    let c = char::from_u32(code as u32).unwrap_or('\u{fffd}');
                    let hidden = self.hidden();
                    self.emit(&c.to_string(), hidden)?;
                } else if !self.hidden() {
                    self.flush()?;
                    self.line_break();
                }
                self.fallback = self.state.uc;
            }
            "footnote" => {
                if self.hidden() || self.note_depth.is_some() {
                    self.state.skip = true;
                } else {
                    self.note_depth = Some(self.stack.len());
                    self.note_parent = std::mem::take(&mut self.html);
                }
            }
            "chftn" if !self.hidden() => {
                if self.note_depth.is_none() {
                    self.note_count += 1;
                }
                let marker = self.note_count.to_string();
                self.push(Inline::Text(marker, Marks { pre: true, ..Marks::default() }));
            }
            "page" if !self.hidden() => self.finish_page()?,
            "cell" | "nestcell" => {
                let skip = self.state.skip;
                self.emit("\t", skip)?;
            }
            "nestrow" if !self.state.skip || self.state.nested_table_properties => {
                self.push(Inline::Break);
                self.nested_row_end = Some(self.html.len());
            }
            "row" if !self.state.skip => {
                let tabs_only = self.nested_row_end.is_some_and(|end| {
                    self.html[end..]
                        .iter()
                        .all(|item| matches!(item, Inline::Text(t, _) if t.chars().all(|c| c == '\t')))
                });
                match self.nested_row_end {
                    Some(end) if tabs_only => self.html.truncate(end),
                    _ => self.push(Inline::Break),
                }
                self.nested_row_end = None;
            }
            "par" | "line" if !self.hidden() => self.line_break(),
            "sect" | "column" if !self.hidden() => {
                if !self.html.is_empty() && !self.ends_with_break() {
                    self.push(Inline::Break);
                }
            }
            other => {
                if let Some(text) = character(other) {
                    let hidden = self.hidden();
                    self.emit(text, hidden)?;
                }
            }
        }
        Ok(())
    }

    fn read(mut self) -> Result<Vec<Document>, &'static str> {
        let source = self.source;
        let mut at = 0;
        while at < source.len() {
            let byte = source[at];
            at += 1;
            match byte {
                b'{' => {
                    self.flush()?;
                    self.fallback = 0;
                    self.enter_group()?;
                    let mut next = skip_breaks(source, at);
                    let header = source.get(next) == Some(&b'\\') && source.get(next + 1) == Some(&b'*') && {
                        next = skip_breaks(source, next + 2);
                        control_at(source, next, b"nesttableprops").is_some()
                    };
                    self.state.nested_table_properties = !self.state.skip && header;
                }
                b'}' => {
                    self.flush()?;
                    self.fallback = 0;
                    if self.note_depth == Some(self.stack.len()) {
                        let note = std::mem::replace(&mut self.html, std::mem::take(&mut self.note_parent));
                        self.notes.push(note);
                        self.note_depth = None;
                    }
                    self.state = self.stack.pop().ok_or("This rich text document is damaged.")?;
                }
                b'\\' => {
                    let next = source.get(at).copied();
                    if next == Some(b'\'') {
                        let hex = source
                            .get(at + 1..at + 3)
                            .and_then(|h| std::str::from_utf8(h).ok())
                            .and_then(|h| u8::from_str_radix(h, 16).ok())
                            .ok_or("Invalid rich text byte escape.")?;
                        at += 3;
                        self.emit_byte(hex);
                        continue;
                    }
                    let unicode = source.get(at) == Some(&b'u')
                        && source
                            .get(at + 1)
                            .is_some_and(|b| b.is_ascii_digit() || *b == b'-' || *b == b'c');
                    if self.fallback == 0 && !unicode {
                        self.flush()?;
                    }
                    match next {
                        Some(b'\\' | b'{' | b'}') => {
                            at += 1;
                            let hidden = self.hidden();
                            self.emit(&char::from(next.unwrap_or(b'\\')).to_string(), hidden)?;
                            continue;
                        }
                        Some(b'*') => {
                            let after = skip_breaks(source, at + 1);
                            let kept = control_at(source, after, b"shpinst").is_some()
                                || control_at(source, after, b"footnote").is_some();
                            if !kept {
                                self.state.skip = true;
                            }
                            at += 1;
                            continue;
                        }
                        _ => {}
                    }
                    let letters = source[at..].iter().take_while(|b| b.is_ascii_alphabetic()).count();
                    if letters == 0 {
                        match next {
                            Some(b'\n' | b'\r') => {
                                if self.fallback > 0 {
                                    self.fallback -= 1;
                                } else if !self.hidden() {
                                    self.line_break();
                                }
                            }
                            Some(symbol) => {
                                if let Some(text) = character(&char::from(symbol).to_string()) {
                                    let hidden = self.hidden();
                                    self.emit(text, hidden)?;
                                }
                            }
                            None => {}
                        }
                        at += 1;
                        continue;
                    }
                    let word = std::str::from_utf8(&source[at..at + letters]).unwrap_or_default().to_owned();
                    at += letters;
                    let negative = source.get(at) == Some(&b'-')
                        && source.get(at + 1).is_some_and(u8::is_ascii_digit);
                    let digits_start = at + usize::from(negative);
                    let digits = source[digits_start..].iter().take_while(|b| b.is_ascii_digit()).count();
                    let arg = if digits > 0 {
                        let value: i64 = std::str::from_utf8(&source[digits_start..digits_start + digits])
                            .ok()
                            .and_then(|d| d.parse().ok())
                            .unwrap_or(i64::MAX);
                        at = digits_start + digits;
                        if negative { -value } else { value }
                    } else {
                        1
                    };
                    if source.get(at) == Some(&b' ') {
                        at += 1;
                    }
                    self.word(&word, arg, &mut at)?;
                }
                b'\r' | b'\n' => {}
                other => self.emit_byte(other),
            }
        }
        if !self.stack.is_empty() {
            return Err("This rich text document is damaged.");
        }
        self.flush()?;
        if !self.html.is_empty() || self.pages.is_empty() {
            self.finish_page()?;
        }
        Ok(self.pages)
    }
}

/// `openRtf`.
pub fn open(bytes: &[u8]) -> Result<Vec<Document>, &'static str> {
    if bytes.len() > MAX_BYTES {
        return Err("Rich text preview limited to files under 8 MB.");
    }
    if !bytes.starts_with(b"{\\rtf") {
        return Err("This is not a valid rich text document.");
    }
    let state = State {
        skip: false,
        nested_table_properties: false,
        deleted: false,
        hidden_text: false,
        in_table: false,
        marks: Marks::default(),
        uc: 1,
        font: 0,
        font_table: false,
        font_file: false,
        decoder: encoding_rs::WINDOWS_1252,
    };
    Reader {
        source: bytes,
        state,
        stack: Vec::new(),
        fonts: HashMap::new(),
        default_font: 0,
        html: Vec::new(),
        pages: Vec::new(),
        completed: 0,
        length: 0,
        notes: Vec::new(),
        note_count: 0,
        note_depth: None,
        note_parent: Vec::new(),
        nested_row_end: None,
        run: String::new(),
        run_marks: Marks::default(),
        fallback: 0,
        encoded: Vec::new(),
    }
    .read()
}

#[cfg(test)]
mod tests {
    use super::open;
    use crate::ui::right_panel::preview::pages::{Block, Inline};

    fn text(rtf: &str) -> Vec<String> {
        open(rtf.as_bytes()).unwrap().iter().map(|page| page.text()).collect()
    }

    #[test]
    fn styled_text_pages_and_footnotes_read_like_open_rtf() {
        let pages = open(
            br"{\rtf1\ansi\deff0{\fonttbl{\f0 Times;}}{\colortbl;\red0\green0\blue0;}\b Bold\b0  plain \i it\i0\par caf\'e9 \u8364?\page Two{\footnote\chftn  Note.}}",
        )
        .unwrap();
        assert_eq!(pages.len(), 2);
        assert_eq!(pages[0].text(), "Bold plain it\ncafé €\n");
        let Block::Text(_, items) = &pages[0].blocks[0] else { panic!() };
        assert!(matches!(&items[0], Inline::Text(t, m) if t == "Bold" && m.bold && m.pre));
        assert!(matches!(&pages[1].blocks[1], Block::Rule));
        assert!(pages[1].text().contains("Note."));
        assert_eq!(text(r"{\rtf1 a\tab b\~c\emdash d}"), ["a\tb\u{a0}c—d\n"]);
        assert_eq!(text(r"{\rtf1{\*\generator x;}kept{\info{\title t}}}"), ["kept\n"]);
    }

    #[test]
    fn broken_rich_text_says_why() {
        assert_eq!(open(b"plain").unwrap_err(), "This is not a valid rich text document.");
        assert_eq!(open(br"{\rtf1 {open").unwrap_err(), "This rich text document is damaged.");
        assert_eq!(open(br"{\rtf1 \'zz}").unwrap_err(), "Invalid rich text byte escape.");
        assert_eq!(
            open(br"{\rtf1\ansi\ansicpg1252\uc1 Gr\u252?n}").unwrap().len(),
            1
        );
    }
}
