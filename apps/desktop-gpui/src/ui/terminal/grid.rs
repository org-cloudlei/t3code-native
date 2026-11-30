//! One terminal pane as the web's Ghostty surface draws it (`apps/web/src/terminal/ghostty/`):
//! cell metrics, palettes, a frame of fills and text runs from the vt100 screen, selection, and
//! the xterm key and mouse encodings.

use gpui_kit::*;
use vt100::{MouseProtocolEncoding, MouseProtocolMode, Parser, Screen};

/// `DEFAULT_CODE_FONT_SIZE`, which the terminal follows unless typography is split.
pub const FONT_SIZE: f32 = 13.;
/// `CONTENT_PADDING` around the grid.
pub const PADDING: f32 = 4.;
/// `--app-scrollbar-width`.
pub const SCROLLBAR_WIDTH: f32 = 6.;
const MIN_THUMB_HEIGHT: f32 = 18.;

/// `DEFAULT_TERMINAL_FONT_FAMILY`'s named faces, then its glyph fallbacks.
const FONT_STACK: [&str; 5] = [
    "SF Mono",
    "SFMono-Regular",
    "Menlo",
    "Consolas",
    "Liberation Mono",
];
const GLYPH_FALLBACKS: [&str; 9] = [
    "Symbols Nerd Font Mono",
    "Symbols Nerd Font",
    "JetBrainsMono Nerd Font",
    "JetBrainsMono NF",
    "FiraCode Nerd Font",
    "Hack Nerd Font",
    "MesloLGS NF",
    "CaskaydiaCove Nerd Font",
    "PowerlineSymbols",
];

/// The family Chromium would draw the stack with: the first one installed.
pub fn resolve_family(installed: &[String]) -> Option<&'static str> {
    FONT_STACK
        .into_iter()
        .find(|family| installed.iter().any(|name| name == family))
}

pub fn installed_fallbacks(installed: &[String]) -> Vec<String> {
    GLYPH_FALLBACKS
        .into_iter()
        .filter(|family| installed.iter().any(|name| name == family))
        .map(str::to_owned)
        .collect()
}

/// `measureGhosttyCell`: the advance of `M`, a 1.35 line, and the ink centered in it. Chromium
/// measures the ink of `Mg`; cap height and the font descent stand in for it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CellMetrics {
    pub width: f32,
    pub height: f32,
    pub baseline: f32,
}

impl CellMetrics {
    pub fn new(font_size: f32, advance: f32, cap_height: f32, descent: f32) -> Self {
        let glyph = cap_height + descent.abs();
        let height = (font_size * 1.35).round().max(glyph.ceil()).max(1.);
        Self {
            width: advance.max(1.),
            height,
            baseline: ((height - glyph) / 2. + cap_height).round(),
        }
    }

    /// `terminalGridSize`, as (rows, cols).
    pub fn grid(&self, width: f32, height: f32) -> (u16, u16) {
        let fit = |space: f32, cell: f32, max: f32| {
            ((space - PADDING * 2.) / cell).floor().clamp(1., max) as u16
        };
        (
            fit(height, self.height, 500.),
            fit(width, self.width, 1000.),
        )
    }
}

/// `TERMINAL_PALETTES` in `ThreadTerminalDrawer.tsx`.
const LIGHT: [u32; 16] = [
    0x000000, 0xcd3131, 0x107c10, 0x949800, 0x0451a5, 0xbc05bc, 0x0598bc, 0x555555, 0x666666,
    0xcd3131, 0x14ce14, 0xb5ba00, 0x0451a5, 0xbc05bc, 0x0598bc, 0xa5a5a5,
];
const DARK: [u32; 16] = [
    0x000000, 0xcd3131, 0x0dbc79, 0xe5e510, 0x2472c8, 0xbc3fbc, 0x11a8cd, 0xe5e5e5, 0x666666,
    0xf14c4c, 0x23d18b, 0xf5f543, 0x3b8eea, 0xd670d6, 0x29b8db, 0xe5e5e5,
];

/// The 16 theme colors, then Ghostty's 6×6×6 cube and gray ramp.
pub fn palette(index: u8, dark: bool) -> u32 {
    match index {
        0..=15 => (if dark { DARK } else { LIGHT })[index as usize],
        16..=231 => {
            let i = index - 16;
            let level = |v: u8| if v == 0 { 0 } else { 55 + v as u32 * 40 };
            (level(i / 36) << 16) | (level((i / 6) % 6) << 8) | level(i % 6)
        }
        _ => {
            let gray = 8 + (index as u32 - 232) * 10;
            (gray << 16) | (gray << 8) | gray
        }
    }
}

/// `terminalThemeFromApp` with the `--terminal-*` tokens of `apps/web/src/index.css`.
#[derive(Clone, Copy, Debug)]
pub struct Colors {
    pub foreground: Hsla,
    pub background: Hsla,
    pub cursor: Hsla,
    pub selection: Hsla,
    pub thumb: Hsla,
    pub thumb_hover: Hsla,
    pub dark: bool,
}

impl Colors {
    pub fn new(foreground: Hsla, background: Hsla, dark: bool) -> Self {
        let (cursor, selection, thumb, thumb_hover): (Hsla, Hsla, Hsla, Hsla) = if dark {
            (
                rgb(0xb4cbff).into(),
                Hsla::from(rgb(0xb4cbff)).opacity(0.25),
                white().opacity(0.36),
                white().opacity(0.45),
            )
        } else {
            (
                rgb(0x26384e).into(),
                Hsla::from(rgb(0x253f63)).opacity(0.2),
                rgb(0xd9d9d9).into(),
                rgb(0xbfbfbf).into(),
            )
        };
        Self {
            foreground,
            background,
            cursor,
            selection,
            thumb,
            thumb_hover,
            dark,
        }
    }

    fn resolve(&self, color: vt100::Color) -> Option<Hsla> {
        match color {
            vt100::Color::Default => None,
            vt100::Color::Idx(index) => Some(rgb(palette(index, self.dark)).into()),
            vt100::Color::Rgb(r, g, b) => {
                Some(rgb(((r as u32) << 16) | ((g as u32) << 8) | b as u32).into())
            }
        }
    }
}

/// A cell position counted from the oldest scrollback line, so it stays put as output scrolls.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Point {
    pub line: usize,
    pub col: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Granularity {
    Cell,
    Word,
    Line,
}

/// A drag selection: the range under the press, grown to the range under the pointer.
#[derive(Clone, Debug, PartialEq)]
pub struct Selection {
    pub anchor: (Point, Point),
    pub head: (Point, Point),
    pub granularity: Granularity,
    pub moved: bool,
}

impl Selection {
    pub fn bounds(&self) -> (Point, Point) {
        (
            self.anchor.0.min(self.head.0),
            self.anchor.1.max(self.head.1),
        )
    }

    pub fn cells(&self, cols: u16) -> usize {
        let (start, end) = self.bounds();
        (end.line - start.line + 1) * cols as usize
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub row: u16,
    pub col: u16,
    pub cols: u16,
    pub text: String,
    pub color: Hsla,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    /// A double-width glyph, centered in its two cells.
    pub wide: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Fill {
    pub row: u16,
    pub col: u16,
    pub cols: u16,
    pub color: Hsla,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Cursor {
    pub row: u16,
    pub col: u16,
    pub wide: bool,
    pub block: bool,
    /// The glyph under a block cursor, redrawn in the background color.
    pub glyph: Option<Run>,
}

#[derive(Debug, Default)]
pub struct Frame {
    pub fills: Vec<Fill>,
    pub runs: Vec<Run>,
    pub cursor: Option<Cursor>,
}

pub enum CursorState {
    Hidden,
    Hollow,
    Block,
}

fn push_fill(fills: &mut Vec<Fill>, row: u16, col: u16, cols: u16, color: Hsla) {
    if let Some(last) = fills.last_mut()
        && last.row == row
        && last.col + last.cols == col
        && last.color == color
    {
        last.cols += cols;
        return;
    }
    fills.push(Fill {
        row,
        col,
        cols,
        color,
    });
}

/// `renderGhosttySnapshot`'s backgrounds and style runs for the visible rows. `top` is the
/// absolute line of row 0, for placing the selection.
pub fn frame(
    screen: &Screen,
    colors: &Colors,
    top: usize,
    selection: Option<(Point, Point)>,
    cursor: CursorState,
) -> Frame {
    let (rows, cols) = screen.size();
    let mut out = Frame::default();
    let mut selected = Vec::new();
    for row in 0..rows {
        let mut col = 0;
        while col < cols {
            let Some(cell) = screen.cell(row, col) else {
                break;
            };
            let width = if cell.is_wide() { 2 } else { 1 };
            let mut fg = colors.resolve(cell.fgcolor()).unwrap_or(colors.foreground);
            let mut bg = colors.resolve(cell.bgcolor());
            if cell.inverse() {
                let back = bg.unwrap_or(colors.background);
                bg = Some(fg);
                fg = back;
            }
            if let Some(bg) = bg {
                push_fill(&mut out.fills, row, col, width, bg);
            }
            if cell.has_contents() {
                let contents = cell.contents();
                let same_style = |run: &Run| {
                    !run.wide
                        && run.row == row
                        && run.col + run.cols == col
                        && run.color == fg
                        && run.bold == cell.bold()
                        && run.italic == cell.italic()
                        && run.underline == cell.underline()
                };
                match out.runs.last_mut() {
                    Some(run) if width == 1 && same_style(run) => {
                        run.text.push_str(&contents);
                        run.cols += 1;
                    }
                    _ => out.runs.push(Run {
                        row,
                        col,
                        cols: width,
                        text: contents,
                        color: fg,
                        bold: cell.bold(),
                        italic: cell.italic(),
                        underline: cell.underline(),
                        wide: width == 2,
                    }),
                }
            }
            col += width;
        }
        let line = top + row as usize;
        if let Some((start, end)) = selection
            && (start.line..=end.line).contains(&line)
        {
            let from = if line == start.line { start.col } else { 0 };
            let to = if line == end.line {
                (end.col + 1).min(cols)
            } else {
                cols
            };
            if to > from {
                selected.push(Fill {
                    row,
                    col: from,
                    cols: to - from,
                    color: colors.selection,
                });
            }
        }
    }
    out.fills.extend(selected);
    let (row, col) = screen.cursor_position();
    let block = match cursor {
        CursorState::Hidden => return out,
        _ if screen.hide_cursor() || row >= rows || col >= cols => return out,
        CursorState::Hollow => false,
        CursorState::Block => true,
    };
    let cell = screen.cell(row, col);
    let glyph = cell.filter(|c| block && c.has_contents()).map(|c| Run {
        row,
        col,
        cols: if c.is_wide() { 2 } else { 1 },
        text: c.contents(),
        color: colors.background,
        bold: c.bold(),
        italic: c.italic(),
        underline: c.underline(),
        wide: c.is_wide(),
    });
    out.cursor = Some(Cursor {
        row,
        col,
        wide: cell.is_some_and(|c| c.is_wide()),
        block,
        glyph,
    });
    out
}

/// Rows above the screen; vt100 clamps a scroll offset to it.
pub fn scrollback_len(parser: &mut Parser) -> usize {
    let offset = parser.screen().scrollback();
    parser.set_scrollback(usize::MAX);
    let len = parser.screen().scrollback();
    parser.set_scrollback(offset);
    len
}

/// Reads absolute line `line` by scrolling it into view and back.
fn with_line<R>(
    parser: &mut Parser,
    line: usize,
    read: impl FnOnce(&Screen, u16) -> R,
) -> Option<R> {
    let offset = parser.screen().scrollback();
    let total = scrollback_len(parser);
    if line >= total + parser.screen().size().0 as usize {
        return None;
    }
    let view = total.saturating_sub(line);
    parser.set_scrollback(view);
    let result = read(parser.screen(), (line - (total - view)) as u16);
    parser.set_scrollback(offset);
    Some(result)
}

fn row_chars(screen: &Screen, row: u16) -> Vec<char> {
    let (_, cols) = screen.size();
    (0..cols)
        .map(|col| {
            screen
                .cell(row, col)
                .filter(|cell| cell.has_contents())
                .and_then(|cell| cell.contents().chars().next())
                .unwrap_or(' ')
        })
        .collect()
}

/// Ghostty's default `selection-word-chars`.
const WORD_BOUNDARIES: &str = " \t'\"│`|:;,()[]{}<>$";

/// The word under `point` for a double click, within its row.
pub fn word_at(parser: &mut Parser, point: Point) -> (Point, Point) {
    let chars = with_line(parser, point.line, row_chars).unwrap_or_default();
    let col = point.col as usize;
    let is_word = |c: &char| !WORD_BOUNDARIES.contains(*c);
    if !chars.get(col).is_some_and(is_word) {
        return (point, point);
    }
    let start = chars[..col]
        .iter()
        .rposition(|c| !is_word(c))
        .map_or(0, |i| i + 1);
    let end = chars[col..]
        .iter()
        .position(|c| !is_word(c))
        .map_or(chars.len(), |i| col + i)
        - 1;
    (
        Point {
            line: point.line,
            col: start as u16,
        },
        Point {
            line: point.line,
            col: end as u16,
        },
    )
}

/// The soft-wrapped line under `point` for a triple click.
pub fn line_at(parser: &mut Parser, point: Point) -> (Point, Point) {
    const MAX_WRAPPED_ROWS: usize = 200;
    let wrapped = |parser: &mut Parser, line: usize| {
        with_line(parser, line, |screen, row| screen.row_wrapped(row)).unwrap_or(false)
    };
    let mut first = point.line;
    while first > 0 && point.line - first < MAX_WRAPPED_ROWS && wrapped(parser, first - 1) {
        first -= 1;
    }
    let mut last = point.line;
    while last - point.line < MAX_WRAPPED_ROWS && wrapped(parser, last) {
        last += 1;
    }
    let cols = parser.screen().size().1;
    (
        Point {
            line: first,
            col: 0,
        },
        Point {
            line: last,
            col: cols.saturating_sub(1),
        },
    )
}

/// The selected text: soft-wrapped rows join, hard rows end in a newline without trailing blanks.
pub fn selection_text(parser: &mut Parser, start: Point, end: Point) -> String {
    let mut out = String::new();
    for line in start.line..=end.line {
        let piece = with_line(parser, line, |screen, row| {
            let (_, cols) = screen.size();
            let from = if line == start.line { start.col } else { 0 };
            let to = if line == end.line {
                (end.col + 1).min(cols)
            } else {
                cols
            };
            let mut text = String::new();
            for col in from..to {
                match screen.cell(row, col) {
                    Some(cell) if cell.is_wide_continuation() => {}
                    Some(cell) if cell.has_contents() => text.push_str(&cell.contents()),
                    _ => text.push(' '),
                }
            }
            (text, screen.row_wrapped(row))
        });
        let Some((text, wrapped)) = piece else { break };
        if wrapped && line != end.line {
            out.push_str(&text);
        } else {
            out.push_str(text.trim_end());
            if line != end.line {
                out.push('\n');
            }
        }
    }
    out
}

/// `terminalWheelDeltaRows`: whole rows, carrying the fraction to the next event.
pub fn wheel_rows(pixels: f32, cell_height: f32, remainder: f32) -> (i32, f32) {
    let total = remainder + pixels / cell_height;
    let rows = total.trunc();
    (rows as i32, total - rows)
}

/// `terminalScrollbarGeometry`, with the offset counted from the top of the scrollback.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Thumb {
    pub top: f32,
    pub height: f32,
}

pub fn thumb(track: f32, scrollback: usize, rows: usize, offset: usize) -> Option<Thumb> {
    if track <= 0. || rows == 0 || scrollback == 0 {
        return None;
    }
    let total = (scrollback + rows) as f32;
    let height = track.min(MIN_THUMB_HEIGHT.max(track * rows as f32 / total));
    let travel = (track - height).max(0.);
    Some(Thumb {
        top: travel * (offset.min(scrollback) as f32 / scrollback as f32),
        height,
    })
}

/// `terminalScrollbarOffsetAtPointer`: the top offset that puts the grabbed thumb under `y`.
pub fn offset_at(track: f32, scrollback: usize, rows: usize, y: f32, grab: f32) -> usize {
    let Some(geometry) = thumb(track, scrollback, rows, 0) else {
        return 0;
    };
    let travel = track - geometry.height;
    if travel <= 0. {
        return 0;
    }
    let top = (y - grab).clamp(0., travel);
    ((top / travel) * scrollback as f32).round() as usize
}

/// Bytes a key sends with legacy xterm encoding (Ghostty without the Kitty protocol).
pub fn key_bytes(keystroke: &Keystroke, application_cursor: bool) -> Option<String> {
    let m = &keystroke.modifiers;
    let modifier = 1 + m.shift as u8 + 2 * m.alt as u8 + 4 * m.control as u8;
    let csi = |code: &str, final_byte: char| {
        Some(if modifier > 1 {
            format!("\x1b[{code};{modifier}{final_byte}")
        } else {
            format!("\x1b[{code}{final_byte}")
        })
    };
    let ss3 = |final_byte: char| {
        if modifier > 1 {
            Some(format!("\x1b[1;{modifier}{final_byte}"))
        } else if application_cursor {
            Some(format!("\x1bO{final_byte}"))
        } else {
            Some(format!("\x1b[{final_byte}"))
        }
    };
    let function = |final_byte: char| {
        Some(if modifier > 1 {
            format!("\x1b[1;{modifier}{final_byte}")
        } else {
            format!("\x1bO{final_byte}")
        })
    };
    let alt_prefixed = |bytes: &str| {
        Some(if m.alt {
            format!("\x1b{bytes}")
        } else {
            bytes.to_owned()
        })
    };
    match keystroke.key.as_str() {
        "enter" => return alt_prefixed("\r"),
        "backspace" if m.control => return alt_prefixed("\x08"),
        "backspace" => return alt_prefixed("\x7f"),
        "tab" if m.shift => return Some("\x1b[Z".into()),
        "tab" => return alt_prefixed("\t"),
        "escape" => return alt_prefixed("\x1b"),
        "up" => return ss3('A'),
        "down" => return ss3('B'),
        "right" => return ss3('C'),
        "left" => return ss3('D'),
        "home" => return ss3('H'),
        "end" => return ss3('F'),
        "insert" => return csi("2", '~'),
        "delete" => return csi("3", '~'),
        "pageup" => return csi("5", '~'),
        "pagedown" => return csi("6", '~'),
        "f1" => return function('P'),
        "f2" => return function('Q'),
        "f3" => return function('R'),
        "f4" => return function('S'),
        key => {
            let code = match key {
                "f5" => Some("15"),
                "f6" => Some("17"),
                "f7" => Some("18"),
                "f8" => Some("19"),
                "f9" => Some("20"),
                "f10" => Some("21"),
                "f11" => Some("23"),
                "f12" => Some("24"),
                _ => None,
            };
            if let Some(code) = code {
                return csi(code, '~');
            }
        }
    }
    if m.control {
        let key = match keystroke.key.as_str() {
            "space" => '@',
            key => {
                let mut chars = key.chars();
                let first = chars.next()?;
                if chars.next().is_some() {
                    return None;
                }
                first
            }
        };
        let byte = match key.to_ascii_lowercase() {
            c @ 'a'..='z' => c as u8 - b'a' + 1,
            '@' | '2' => 0,
            '[' | '3' => 0x1b,
            '\\' | '4' => 0x1c,
            ']' | '5' => 0x1d,
            '^' | '6' => 0x1e,
            '_' | '-' | '/' | '7' => 0x1f,
            '8' => 0x7f,
            _ => return None,
        };
        return alt_prefixed(&(byte as char).to_string());
    }
    if keystroke.key == "space" && keystroke.key_char.is_none() {
        return alt_prefixed(" ");
    }
    let text = match &keystroke.key_char {
        Some(text) => text.clone(),
        None if keystroke.key.chars().count() == 1 && m.shift => keystroke.key.to_uppercase(),
        None if keystroke.key.chars().count() == 1 => keystroke.key.clone(),
        None => return None,
    };
    // macOS Option composes characters (`macos-option-as-alt` is off by default).
    if cfg!(target_os = "macos") {
        return Some(text);
    }
    alt_prefixed(&text)
}

/// `terminalNavigationShortcutData` and `terminalDeleteShortcutData`: shell motions for the
/// platform's word and line chords, outside full-screen apps.
pub fn prompt_shortcut(keystroke: &Keystroke, mac: bool) -> Option<&'static str> {
    let m = &keystroke.modifiers;
    let only = |alt: bool, platform: bool| {
        m.alt == alt && m.platform == platform && !m.control && !m.shift
    };
    match keystroke.key.as_str() {
        "left" | "right" => {
            let left = keystroke.key == "left";
            if only(true, false) {
                Some(if left { "\x1bb" } else { "\x1bf" })
            } else if mac && only(false, true) {
                Some(if left { "\x01" } else { "\x05" })
            } else {
                None
            }
        }
        "backspace" if mac && only(false, true) => Some("\x15"),
        "k" if mac && only(false, true) => Some("\x0c"),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MouseAction {
    Press(MouseButton),
    Release(MouseButton),
    /// Pointer motion, with the held button if any.
    Motion(Option<MouseButton>),
    Wheel {
        up: bool,
    },
}

/// An xterm mouse report for a pointer event over cell (`col`, `row`), when the running app
/// asked for one (X10, VT200, button-event or any-event tracking).
pub fn mouse_report(
    mode: MouseProtocolMode,
    encoding: MouseProtocolEncoding,
    action: MouseAction,
    col: u16,
    row: u16,
    modifiers: Modifiers,
) -> Option<Vec<u8>> {
    let button = |button: MouseButton| match button {
        MouseButton::Left => Some(0u32),
        MouseButton::Middle => Some(1),
        MouseButton::Right => Some(2),
        _ => None,
    };
    let (mut code, release) = match (mode, action) {
        (MouseProtocolMode::None, _) => return None,
        (_, MouseAction::Wheel { up }) => (if up { 64 } else { 65 }, false),
        (_, MouseAction::Press(pressed)) => (button(pressed)?, false),
        (MouseProtocolMode::Press, _) => return None,
        (_, MouseAction::Release(released)) => (button(released)?, true),
        (MouseProtocolMode::AnyMotion, MouseAction::Motion(held)) => {
            (32 + held.and_then(button).unwrap_or(3), false)
        }
        (MouseProtocolMode::ButtonMotion, MouseAction::Motion(Some(held))) => {
            (32 + button(held)?, false)
        }
        _ => return None,
    };
    if mode != MouseProtocolMode::Press {
        code +=
            4 * modifiers.shift as u32 + 8 * modifiers.alt as u32 + 16 * modifiers.control as u32;
    }
    let (x, y) = (col as u32 + 1, row as u32 + 1);
    if encoding == MouseProtocolEncoding::Sgr {
        let suffix = if release { 'm' } else { 'M' };
        return Some(format!("\x1b[<{code};{x};{y}{suffix}").into_bytes());
    }
    if release {
        code = (code & !3) | 3;
    }
    let mut out = b"\x1b[M".to_vec();
    for value in [code + 32, x + 32, y + 32] {
        match encoding {
            MouseProtocolEncoding::Utf8 => {
                let c = char::from_u32(value.min(2047))?;
                let mut buf = [0; 4];
                out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            }
            _ => out.push(value.min(255) as u8),
        }
    }
    Some(out)
}

/// `encodePaste`: bracketed when the app asked for it, else newlines become carriage returns.
pub fn paste_bytes(text: &str, bracketed: bool) -> String {
    if bracketed {
        format!("\x1b[200~{}\x1b[201~", text.replace("\x1b[201~", ""))
    } else {
        text.replace("\r\n", "\r").replace('\n', "\r")
    }
}

/// The regular, bold, italic and bold italic faces of the resolved family.
#[derive(Clone)]
pub struct Fonts {
    faces: [Font; 4],
    /// The terminal font size (`resolveTerminalFontSizePreference`).
    pub size: f32,
}

impl Fonts {
    pub fn new(family: SharedString, fallbacks: Vec<String>) -> Self {
        let mut regular = font(family);
        if !fallbacks.is_empty() {
            regular.fallbacks = Some(FontFallbacks::from_fonts(fallbacks));
        }
        Self {
            faces: [
                regular.clone(),
                regular.clone().bold(),
                regular.clone().italic(),
                regular.bold().italic(),
            ],
            size: FONT_SIZE,
        }
    }

    pub fn regular(&self) -> &Font {
        &self.faces[0]
    }

    fn get(&self, bold: bool, italic: bool) -> &Font {
        &self.faces[bold as usize + 2 * italic as usize]
    }
}

/// A frame laid out in window coordinates: shaped once in prepaint, painted as is.
#[derive(Default)]
pub struct Painted {
    quads: Vec<PaintQuad>,
    text: Vec<(gpui_kit::Point<Pixels>, ShapedLine)>,
    cursor: Vec<PaintQuad>,
    cursor_text: Option<(gpui_kit::Point<Pixels>, ShapedLine)>,
    thumb: Option<PaintQuad>,
    line_height: Pixels,
}

pub struct Layout<'a> {
    pub fonts: &'a Fonts,
    pub metrics: CellMetrics,
    /// Moves GPUI's line baseline onto the metrics' baseline.
    pub baseline_shift: f32,
    pub colors: &'a Colors,
    /// The grid's top-left corner.
    pub origin: gpui_kit::Point<Pixels>,
}

impl Layout<'_> {
    fn cell(&self, row: u16, col: u16, cols: u16) -> Bounds<Pixels> {
        let m = self.metrics;
        Bounds::new(
            point(
                self.origin.x + px(col as f32 * m.width),
                self.origin.y + px(row as f32 * m.height),
            ),
            size(px(cols as f32 * m.width), px(m.height)),
        )
    }

    fn shape(&self, run: &Run, window: &mut Window) -> (gpui_kit::Point<Pixels>, ShapedLine) {
        let text: SharedString = run.text.clone().into();
        let style = TextRun {
            len: text.len(),
            font: self.fonts.get(run.bold, run.italic).clone(),
            color: run.color,
            background_color: None,
            underline: run.underline.then_some(UnderlineStyle {
                thickness: px(1.),
                color: Some(run.color),
                wavy: false,
            }),
            strikethrough: None,
        };
        let line = window
            .text_system()
            .shape_line(text, px(self.fonts.size), &[style], None);
        let cell = self.cell(run.row, run.col, run.cols);
        let x = if run.wide {
            cell.origin.x + (cell.size.width - line.width()) / 2.
        } else {
            cell.origin.x
        };
        (point(x, cell.origin.y + px(self.baseline_shift)), line)
    }

    pub fn lay_out(
        &self,
        frame: &Frame,
        thumb: Option<(Bounds<Pixels>, Hsla)>,
        window: &mut Window,
    ) -> Painted {
        let quads = frame
            .fills
            .iter()
            .map(|f| gpui_kit::fill(self.cell(f.row, f.col, f.cols), f.color))
            .collect();
        let text = frame
            .runs
            .iter()
            .map(|run| self.shape(run, window))
            .collect();
        let mut cursor = Vec::new();
        let mut cursor_text = None;
        if let Some(c) = &frame.cursor {
            let bounds = self.cell(c.row, c.col, if c.wide { 2 } else { 1 });
            if c.block {
                cursor.push(gpui_kit::fill(bounds, self.colors.cursor));
                cursor_text = c.glyph.as_ref().map(|glyph| self.shape(glyph, window));
            } else {
                cursor.push(outline(bounds, self.colors.cursor, BorderStyle::Solid));
            }
        }
        Painted {
            quads,
            text,
            cursor,
            cursor_text,
            thumb: thumb.map(|(bounds, color)| gpui_kit::fill(bounds, color).corner_radii(px(3.))),
            line_height: px(self.metrics.height),
        }
    }
}

impl Painted {
    pub fn paint(self, window: &mut Window, cx: &mut App) {
        for quad in self.quads {
            window.paint_quad(quad);
        }
        for (origin, line) in &self.text {
            let _ = line.paint(*origin, self.line_height, TextAlign::Left, None, window, cx);
        }
        for quad in self.cursor {
            window.paint_quad(quad);
        }
        if let Some((origin, line)) = &self.cursor_text {
            let _ = line.paint(*origin, self.line_height, TextAlign::Left, None, window, cx);
        }
        if let Some(thumb) = self.thumb {
            window.paint_quad(thumb);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CellMetrics, Colors, CursorState, MouseAction, Point, Thumb, frame, installed_fallbacks,
        key_bytes, line_at, mouse_report, offset_at, palette, paste_bytes, prompt_shortcut,
        resolve_family, scrollback_len, selection_text, thumb, wheel_rows, word_at,
    };
    use gpui_kit::{Hsla, Keystroke, Modifiers, MouseButton, rgb};
    use vt100::{MouseProtocolEncoding, MouseProtocolMode, Parser};

    fn colors(dark: bool) -> Colors {
        Colors::new(rgb(0x18181b).into(), rgb(0xfcfcfc).into(), dark)
    }

    fn parser(bytes: &str) -> Parser {
        let mut parser = Parser::new(4, 20, 100);
        parser.process(bytes.as_bytes());
        parser
    }

    #[test]
    fn metrics_match_chromium_for_liberation_mono_13px() {
        // Liberation Mono: advance 1229, cap height 1409, descent 615 per 2048 units.
        let unit = 13. / 2048.;
        let metrics = CellMetrics::new(13., 1229. * unit, 1409. * unit, -615. * unit);
        assert_eq!(metrics.height, 18.);
        assert_eq!(metrics.baseline, 12.);
        assert!((metrics.width - 7.801).abs() < 0.001);
        // The reference drawer: 844px wide, 279px under its border.
        assert_eq!(metrics.grid(844., 279.), (15, 107));
        assert_eq!(metrics.grid(4., 4.), (1, 1));
    }

    #[test]
    fn family_resolves_to_the_first_installed_face() {
        let installed = vec!["DejaVu Sans".to_owned(), "Liberation Mono".to_owned()];
        assert_eq!(resolve_family(&installed), Some("Liberation Mono"));
        let mac = vec!["Menlo".to_owned(), "SF Mono".to_owned()];
        assert_eq!(resolve_family(&mac), Some("SF Mono"));
        assert_eq!(resolve_family(&[]), None);
        assert!(installed_fallbacks(&installed).is_empty());
    }

    #[test]
    fn palette_uses_the_web_themes_and_the_xterm_cube() {
        assert_eq!(palette(2, false), 0x107c10);
        assert_eq!(palette(2, true), 0x0dbc79);
        assert_eq!(palette(15, true), 0xe5e5e5);
        assert_eq!(palette(16, true), 0x000000);
        assert_eq!(palette(196, false), 0xff0000);
        assert_eq!(palette(231, false), 0xffffff);
        assert_eq!(palette(232, false), 0x080808);
        assert_eq!(palette(255, false), 0xeeeeee);
    }

    #[test]
    fn frame_groups_cells_into_style_runs() {
        let colors = colors(false);
        let parser = parser("\x1b[1;32mdev@host\x1b[0m:\x1b[34m~/x\x1b[0m$ ");
        let frame = frame(parser.screen(), &colors, 0, None, CursorState::Hidden);
        let texts: Vec<(&str, bool)> = frame
            .runs
            .iter()
            .map(|r| (r.text.as_str(), r.bold))
            .collect();
        assert_eq!(
            texts,
            [
                ("dev@host", true),
                (":", false),
                ("~/x", false),
                ("$ ", false)
            ]
        );
        assert_eq!(frame.runs[0].color, Hsla::from(rgb(0x107c10)));
        assert_eq!(frame.runs[2].col, 9);
        assert!(frame.fills.is_empty());
        assert!(frame.cursor.is_none());
    }

    #[test]
    fn inverse_and_backgrounds_become_fills() {
        let colors = colors(true);
        let parser = parser("\x1b[41mab\x1b[0m \x1b[7mc\x1b[0m");
        let frame = frame(parser.screen(), &colors, 0, None, CursorState::Block);
        assert_eq!(frame.fills.len(), 2);
        assert_eq!((frame.fills[0].col, frame.fills[0].cols), (0, 2));
        assert_eq!(frame.fills[0].color, Hsla::from(rgb(0xcd3131)));
        assert_eq!(frame.fills[1].color, colors.foreground);
        assert_eq!(frame.runs.last().unwrap().color, colors.background);
        let cursor = frame.cursor.unwrap();
        assert_eq!((cursor.row, cursor.col, cursor.block), (0, 4, true));
        assert!(cursor.glyph.is_none());
    }

    #[test]
    fn selection_reads_across_wrapped_and_hard_rows() {
        let mut parser = parser("abcdefghijklmnopqrstuvwxyz\r\nnext line   \r\n");
        let text = selection_text(
            &mut parser,
            Point { line: 0, col: 2 },
            Point { line: 2, col: 3 },
        );
        assert_eq!(text, "cdefghijklmnopqrstuvwxyz\nnext");
        let word = word_at(&mut parser, Point { line: 2, col: 1 });
        assert_eq!((word.0.col, word.1.col), (0, 3));
        let line = line_at(&mut parser, Point { line: 1, col: 0 });
        assert_eq!((line.0.line, line.1.line, line.1.col), (0, 1, 19));
    }

    #[test]
    fn selection_fills_follow_absolute_lines() {
        let colors = colors(false);
        let parser = parser("one\r\ntwo\r\nthree");
        let range = (Point { line: 5, col: 1 }, Point { line: 6, col: 2 });
        let frame = frame(
            parser.screen(),
            &colors,
            5,
            Some(range),
            CursorState::Hidden,
        );
        let fills: Vec<(u16, u16, u16)> =
            frame.fills.iter().map(|f| (f.row, f.col, f.cols)).collect();
        assert_eq!(fills, [(0, 1, 19), (1, 0, 3)]);
    }

    #[test]
    fn scrollback_length_survives_the_probe() {
        let mut parser = Parser::new(2, 10, 100);
        parser.process(b"1\r\n2\r\n3\r\n4\r\n5");
        parser.set_scrollback(1);
        assert_eq!(scrollback_len(&mut parser), 3);
        assert_eq!(parser.screen().scrollback(), 1);
    }

    #[test]
    fn wheel_and_thumb_geometry() {
        let (rows, rest) = wheel_rows(40., 18., 0.);
        assert_eq!(rows, 2);
        assert!((rest - 4. / 18.).abs() < 1e-6);
        let (rows, rest) = wheel_rows(-10., 18., -10. / 18.);
        assert_eq!(rows, -1);
        assert!((rest + 2. / 18.).abs() < 1e-6);
        assert_eq!(thumb(100., 0, 10, 0), None);
        let geometry = thumb(100., 90, 10, 90).unwrap();
        assert_eq!(
            geometry,
            Thumb {
                top: 82.,
                height: 18.
            }
        );
        assert_eq!(offset_at(100., 90, 10, 82., 0.), 90);
        assert_eq!(offset_at(100., 90, 10, 41., 0.), 45);
    }

    fn keystroke(key: &str, modifiers: Modifiers, key_char: Option<&str>) -> Keystroke {
        Keystroke {
            modifiers,
            key: key.into(),
            key_char: key_char.map(str::to_owned),
        }
    }

    #[test]
    fn keys_map_to_xterm_bytes() {
        let none = Modifiers::default();
        let ctrl = Modifiers {
            control: true,
            ..Default::default()
        };
        let bytes = |key: &str, modifiers: Modifiers, key_char: Option<&str>, app: bool| {
            key_bytes(&keystroke(key, modifiers, key_char), app)
        };
        assert_eq!(bytes("enter", none, None, false).as_deref(), Some("\r"));
        assert_eq!(bytes("up", none, None, false).as_deref(), Some("\x1b[A"));
        assert_eq!(bytes("up", none, None, true).as_deref(), Some("\x1bOA"));
        assert_eq!(
            bytes("left", ctrl, None, true).as_deref(),
            Some("\x1b[1;5D")
        );
        assert_eq!(
            bytes("delete", none, None, false).as_deref(),
            Some("\x1b[3~")
        );
        assert_eq!(bytes("f1", none, None, false).as_deref(), Some("\x1bOP"));
        assert_eq!(bytes("f5", none, None, false).as_deref(), Some("\x1b[15~"));
        assert_eq!(bytes("c", ctrl, None, false).as_deref(), Some("\x03"));
        assert_eq!(bytes("space", ctrl, None, false).as_deref(), Some("\0"));
        assert_eq!(bytes("a", none, Some("a"), false).as_deref(), Some("a"));
        assert_eq!(bytes("shift", none, None, false), None);
        let alt_left = keystroke(
            "left",
            Modifiers {
                alt: true,
                ..Default::default()
            },
            None,
        );
        assert_eq!(prompt_shortcut(&alt_left, false), Some("\x1bb"));
    }

    #[test]
    fn mouse_reports_follow_the_requested_protocol() {
        let none = Modifiers::default();
        let sgr = |mode, action| {
            mouse_report(mode, MouseProtocolEncoding::Sgr, action, 4, 2, none)
                .map(|b| String::from_utf8(b).unwrap())
        };
        assert_eq!(
            sgr(
                MouseProtocolMode::PressRelease,
                MouseAction::Press(MouseButton::Left)
            )
            .as_deref(),
            Some("\x1b[<0;5;3M")
        );
        assert_eq!(
            sgr(
                MouseProtocolMode::PressRelease,
                MouseAction::Release(MouseButton::Left)
            )
            .as_deref(),
            Some("\x1b[<0;5;3m")
        );
        assert_eq!(
            sgr(
                MouseProtocolMode::PressRelease,
                MouseAction::Wheel { up: true }
            )
            .as_deref(),
            Some("\x1b[<64;5;3M")
        );
        assert_eq!(
            sgr(MouseProtocolMode::PressRelease, MouseAction::Motion(None)),
            None
        );
        assert_eq!(
            sgr(MouseProtocolMode::AnyMotion, MouseAction::Motion(None)).as_deref(),
            Some("\x1b[<35;5;3M")
        );
        assert_eq!(
            sgr(
                MouseProtocolMode::None,
                MouseAction::Press(MouseButton::Left)
            ),
            None
        );
        let x10 = mouse_report(
            MouseProtocolMode::PressRelease,
            MouseProtocolEncoding::Default,
            MouseAction::Release(MouseButton::Left),
            0,
            0,
            none,
        );
        assert_eq!(x10.as_deref(), Some(&b"\x1b[M#!!"[..]));
    }

    #[test]
    fn paste_respects_bracketed_mode() {
        assert_eq!(paste_bytes("a\nb", false), "a\rb");
        assert_eq!(paste_bytes("a\r\nb", false), "a\rb");
        assert_eq!(paste_bytes("x\x1b[201~y", true), "\x1b[200~xy\x1b[201~");
    }
}
