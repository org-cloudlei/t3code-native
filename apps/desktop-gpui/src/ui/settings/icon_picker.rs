//! `ProjectIconPickerDialog`: a Lucide icon, an emoji or a monogram for a project, with the
//! picked color; and `ProjectFavicon`'s drawing of the override it saves.

use crate::i18n::t;
use crate::ui::settings::kit::jsx;
use crate::ui::dialog::{self, Variant};
use crate::ui::settings::form;
use crate::ui::widgets::{Typography, monogram, project_badge};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use unicode_segmentation::UnicodeSegmentation;

include!(concat!(env!("OUT_DIR"), "/lucide_all.rs"));

const PREFIX: &str = "lucide-all/";

/// The SVG for `lucide-all/<file>.svg`, drawn as `sync-lucide.mjs` draws the referenced icons.
pub fn svg(path: &str) -> Option<String> {
    let file = path.strip_prefix(PREFIX)?.strip_suffix(".svg")?;
    let index = LUCIDE_ALL_FILES.binary_search_by(|(name, _)| name.cmp(&file)).ok()?;
    Some(format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.75\" stroke-linecap=\"round\" stroke-linejoin=\"round\">{}</svg>",
        LUCIDE_ALL_FILES[index].1
    ))
}

/// `lucideIconByName`: a saved name, deprecated aliases included, through its export name.
fn file_for(name: &str) -> Option<&'static str> {
    let pascal: String = name
        .split('-')
        .map(|part| {
            let mut chars = part.chars();
            chars
                .next()
                .map(|first| first.to_uppercase().chain(chars).collect::<String>())
                .unwrap_or_default()
        })
        .collect();
    let index = LUCIDE_ALL_ALIASES
        .binary_search_by(|(alias, _)| (*alias).cmp(pascal.as_str()))
        .ok()?;
    Some(LUCIDE_ALL_ALIASES[index].1)
}

/// A Lucide icon by its saved kebab name.
pub fn lucide_icon(name: &str) -> Option<Icon> {
    file_for(name).map(|file| Icon::empty().path(format!("{PREFIX}{file}.svg")))
}

const POPULAR: [&str; 24] = [
    "folder-code",
    "code-2",
    "terminal",
    "globe-2",
    "server",
    "database",
    "bot",
    "sparkles",
    "smartphone",
    "monitor",
    "cloud-cog",
    "package",
    "book-open",
    "flask-conical",
    "shield-check",
    "rocket",
    "gamepad-2",
    "music",
    "image",
    "shopping-bag",
    "git-branch",
    "workflow",
    "wrench",
    "layers-3",
];

/// `filterProjectIconNames`: the popular set, else the first 60 names containing the query.
pub fn filter_names(query: &str) -> Vec<&'static str> {
    let normalized = query
        .trim()
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("-");
    if normalized.is_empty() {
        return POPULAR.to_vec();
    }
    LUCIDE_ALL_NAMES
        .iter()
        .map(|(name, _)| *name)
        .filter(|name| name.contains(&normalized))
        .take(60)
        .collect()
}

/// `PROJECT_ICON_COLORS`: value, label, the `-500` swatch, and the `-600`/`-400` text.
pub const COLORS: [(&str, &str, u32, u32, u32); 18] = [
    ("gray", "Gray", 0x6a7282, 0x4a5565, 0x99a1af),
    ("red", "Red", 0xfb2c36, 0xe7000b, 0xff6467),
    ("orange", "Orange", 0xff6900, 0xf54900, 0xff8904),
    ("amber", "Amber", 0xfe9a00, 0xe17100, 0xffb900),
    ("yellow", "Yellow", 0xf0b100, 0xd08700, 0xfdc700),
    ("lime", "Lime", 0x7ccf00, 0x5ea500, 0x9ae600),
    ("green", "Green", 0x00c950, 0x00a63e, 0x05df72),
    ("emerald", "Emerald", 0x00bc7d, 0x009966, 0x00d492),
    ("teal", "Teal", 0x00bba7, 0x009689, 0x00d5be),
    ("cyan", "Cyan", 0x00b8db, 0x0092b8, 0x00d3f2),
    ("sky", "Sky", 0x00a6f4, 0x0084d1, 0x00bcff),
    ("blue", "Blue", 0x2b7fff, 0x155dfc, 0x51a2ff),
    ("indigo", "Indigo", 0x615fff, 0x4f39f6, 0x7c86ff),
    ("violet", "Violet", 0x8e51ff, 0x7f22fe, 0xa684ff),
    ("purple", "Purple", 0xad46ff, 0x9810fa, 0xc27aff),
    ("fuchsia", "Fuchsia", 0xe12afb, 0xc800de, 0xed6aff),
    ("pink", "Pink", 0xf6339a, 0xe60076, 0xfb64b6),
    ("rose", "Rose", 0xff2056, 0xec003f, 0xff637e),
];

/// `projectIconColorClassName`: `text-*-600 dark:text-*-400`.
pub fn color_of(value: &str, dark: bool) -> Hsla {
    let (_, _, _, light, night) = COLORS
        .iter()
        .find(|(name, ..)| *name == value)
        .copied()
        .unwrap_or(COLORS[0]);
    rgb(if dark { night } else { light }).into()
}

/// `deriveProjectIdentity`'s color: the name hashed onto the palette.
pub fn automatic_color(name: &str) -> &'static str {
    let seed = name.trim().to_lowercase();
    let seed = if seed.is_empty() { "project".to_owned() } else { seed };
    let mut index: u64 = 0;
    for c in seed.chars() {
        index = (index * 31 + c as u64) % COLORS.len() as u64;
    }
    COLORS[index as usize].0
}

pub const EMOJIS: [(&str, &str); 30] = [
    ("💻", "Computer"),
    ("🛠️", "Tools"),
    ("🚀", "Rocket"),
    ("🤖", "Robot"),
    ("✨", "Sparkles"),
    ("⚡", "Lightning"),
    ("🌐", "Web"),
    ("📱", "Mobile"),
    ("🖥️", "Desktop"),
    ("⌨️", "Keyboard"),
    ("⚙️", "Gear"),
    ("🗄️", "Database"),
    ("☁️", "Cloud"),
    ("📦", "Package"),
    ("📚", "Books"),
    ("🧪", "Test tube"),
    ("🔒", "Lock"),
    ("🎮", "Game"),
    ("🎵", "Music"),
    ("🎬", "Movie"),
    ("🖼️", "Picture"),
    ("🛍️", "Shopping"),
    ("🔥", "Fire"),
    ("💡", "Idea"),
    ("🧩", "Puzzle"),
    ("📊", "Chart"),
    ("🧠", "Brain"),
    ("🦄", "Unicorn"),
    ("🐙", "Octopus"),
    ("🌱", "Seedling"),
];

fn pictographic(c: char) -> bool {
    matches!(c as u32,
        0x00A9 | 0x00AE | 0x203C | 0x2049 | 0x2122 | 0x2139 | 0x2194..=0x21AA | 0x231A..=0x23FF
        | 0x24C2 | 0x25AA..=0x25FE | 0x2600..=0x27BF | 0x2934 | 0x2935 | 0x2B05..=0x2B55
        | 0x3030 | 0x303D | 0x3297 | 0x3299 | 0x1F000..=0x1FAFF | 0x1FC00..=0x1FFFD)
}

/// `firstEmoji`: the pasted text's first grapheme, when it is an emoji, flag or keycap.
pub fn first_emoji(value: &str) -> Option<String> {
    let segment = value.trim().graphemes(true).next()?;
    let chars: Vec<char> = segment.chars().collect();
    let flag = chars.len() == 2 && chars.iter().all(|c| ('\u{1F1E6}'..='\u{1F1FF}').contains(c));
    let keycap = matches!(chars.first(), Some('#' | '*' | '0'..='9'))
        && chars.last() == Some(&'\u{20E3}')
        && chars.len() <= 3;
    (flag || keycap || chars.iter().any(|c| pictographic(*c))).then(|| segment.to_owned())
}

fn mark(c: char) -> bool {
    matches!(c as u32, 0x0300..=0x036F | 0x0483..=0x0489 | 0x0591..=0x05BD | 0x0610..=0x061A
        | 0x064B..=0x065F | 0x0900..=0x0903 | 0x093A..=0x094F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF
        | 0x20D0..=0x20FF | 0x3099 | 0x309A | 0xFE20..=0xFE2F)
}

/// `isValidProjectMonogram` for text already trimmed and upper-cased.
pub fn valid_monogram(text: &str) -> bool {
    let mut chars = text.chars();
    let starts = chars.next().is_some_and(char::is_alphanumeric);
    starts
        && text.encode_utf16().count() <= 32
        && chars.all(|c| c.is_alphanumeric() || mark(c) || c == '\u{200c}' || c == '\u{200d}')
        && text.graphemes(true).count() <= 2
}

/// `ProjectMonogram`: the letters on a tile of their color.
pub fn monogram_tile(text: &str, color: Hsla, size: f32, cx: &App) -> Div {
    div()
        .size(px(size))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(size * 0.25))
        .bg(color.opacity(0.14))
        .text_color(color)
        .font_family(cx.theme().mono_font_family.clone())
        .text_size(px(size * 0.52))
        .line_height(px(size))
        .font_weight(FontWeight::BOLD)
        .child(text.to_owned())
}

/// `ProjectFavicon` for a saved override; anything else draws the automatic monogram.
pub fn project_icon(name: &str, icon: Option<&Value>, size: f32, cx: &App) -> AnyElement {
    let dark = cx.theme().is_dark();
    let field = |key: &str| icon.and_then(|i| i.get(key)).and_then(Value::as_str);
    let color = color_of(field("color").unwrap_or_default(), dark);
    match field("kind") {
        Some("lucide") => match field("name").and_then(lucide_icon) {
            Some(glyph) => div()
                .size(px(size))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .child(glyph.size(px(size)).text_color(color))
                .into_any_element(),
            None => project_badge(name, size, cx).into_any_element(),
        },
        Some("emoji") => div()
            .size(px(size))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(size * 0.85))
            .line_height(px(size))
            .child(field("emoji").unwrap_or_default().to_owned())
            .into_any_element(),
        Some("monogram") => {
            monogram_tile(field("text").unwrap_or_default(), color, size, cx).into_any_element()
        }
        _ => project_badge(name, size, cx).into_any_element(),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Lucide,
    Emoji,
    Monogram,
}

pub enum PickerEvent {
    Select(Value),
    Close,
}

pub struct IconPicker {
    pub focus: FocusHandle,
    name: String,
    mode: Mode,
    icon: String,
    color: String,
    emoji: String,
    query: Entity<InputState>,
    letters: Entity<InputState>,
    custom: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PickerEvent> for IconPicker {}

impl IconPicker {
    pub fn new(current: Option<&Value>, name: &str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let field = |key: &str| current.and_then(|c| c.get(key)).and_then(Value::as_str);
        let kind = field("kind");
        let mode = match kind {
            Some("emoji") => Mode::Emoji,
            Some("monogram") => Mode::Monogram,
            _ => Mode::Lucide,
        };
        let letters_value = match kind {
            Some("monogram") => field("text").unwrap_or_default().to_owned(),
            _ => monogram(name),
        };
        let query = cx.new(|cx| InputState::new(window, cx).placeholder(t("Search all Lucide icons")));
        let letters = cx.new(|cx| InputState::new(window, cx).default_value(letters_value));
        let custom = cx.new(|cx| InputState::new(window, cx).placeholder(t("Paste an emoji")));
        let subscriptions = vec![
            cx.subscribe(&query, |_, _, event: &InputEvent, cx| {
                if let InputEvent::Change = event {
                    cx.notify();
                }
            }),
            cx.subscribe(&letters, |_, _, event: &InputEvent, cx| {
                if let InputEvent::Change = event {
                    cx.notify();
                }
            }),
            cx.subscribe(&custom, |this, state, event: &InputEvent, cx| {
                if let InputEvent::Change = event
                    && let Some(emoji) = first_emoji(&state.read(cx).value())
                {
                    this.emoji = emoji;
                    cx.notify();
                }
            }),
        ];
        Self {
            focus: cx.focus_handle(),
            name: name.to_owned(),
            mode,
            icon: match kind {
                Some("lucide") => field("name").unwrap_or("folder-code").to_owned(),
                _ => "folder-code".into(),
            },
            color: match kind {
                Some("lucide" | "monogram") => field("color").unwrap_or("gray").to_owned(),
                _ => automatic_color(name).to_owned(),
            },
            emoji: match kind {
                Some("emoji") => field("emoji").unwrap_or("💻").to_owned(),
                _ => "💻".into(),
            },
            query,
            letters,
            custom,
            _subscriptions: subscriptions,
        }
    }

    fn monogram(&self, cx: &App) -> String {
        crate::ui::text::nfkc(&self.letters.read(cx).value()).trim().to_uppercase()
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let monogram = self.monogram(cx);
        let icon = match self.mode {
            Mode::Monogram if !valid_monogram(&monogram) => return,
            Mode::Monogram => json!({"kind": "monogram", "text": monogram, "color": self.color}),
            Mode::Lucide => json!({"kind": "lucide", "name": self.icon, "color": self.color}),
            Mode::Emoji => json!({"kind": "emoji", "emoji": self.emoji}),
        };
        cx.emit(PickerEvent::Select(icon));
    }

    fn cell(id: SharedString, selected: bool, cx: &App) -> Stateful<Div> {
        let theme = cx.theme();
        let accent = theme.accent;
        div()
            .id(id)
            .h(px(42.))
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .border_1()
            .border_color(if selected { theme.border } else { transparent_black() })
            .when(selected, |d| d.bg(accent))
            .cursor_pointer()
            .hover(move |s| s.bg(accent))
    }

    /// `grid grid-cols-10 gap-1 p-0.5`.
    fn grid(cells: Vec<AnyElement>) -> Div {
        let mut rows = v_flex().gap_1().p_0p5();
        let mut cells = cells.into_iter().peekable();
        while cells.peek().is_some() {
            let mut row = h_flex().gap_1();
            for index in 0..10 {
                row = row.child(match cells.next() {
                    Some(cell) => cell,
                    None => div().h(px(42.)).flex_1().id(("blank", index as usize)).into_any_element(),
                });
            }
            rows = rows.child(row);
        }
        rows
    }
}

impl Render for IconPicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let dark = theme.is_dark();
        let monogram_text = self.monogram(cx);
        let valid = valid_monogram(&monogram_text);
        let segment = |id: &'static str, label: String, mode: Mode| {
            form::segment(id, label, self.mode == mode, true, cx)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.mode = mode;
                    cx.notify();
                }))
                .into_any_element()
        };
        let modes = form::segmented(
            vec![
                segment("icon-mode-lucide", jsx("Icons"), Mode::Lucide),
                segment("icon-mode-emoji", jsx("Emoji"), Mode::Emoji),
                segment("icon-mode-monogram", jsx("Monogram"), Mode::Monogram),
            ],
            cx,
        );
        let colors = (self.mode != Mode::Emoji).then(|| {
            v_flex()
                .child(
                    div()
                        .mb_2()
                        .tw_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.muted_foreground)
                        .child(jsx("Color")),
                )
                .child(h_flex().flex_wrap().gap_1p5().children(COLORS.iter().map(
                    |(value, _, swatch, _, _)| {
                        let selected = self.color == *value;
                        let value = (*value).to_owned();
                        div()
                            .id(SharedString::from(format!("icon-color-{value}")))
                            .size(px(24.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .border_1()
                            .border_color(if selected {
                                theme.foreground.opacity(0.64)
                            } else {
                                transparent_black()
                            })
                            .cursor_pointer()
                            .child(div().size(px(16.)).rounded_full().bg(rgb(*swatch)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.color = value.clone();
                                cx.notify();
                            }))
                    },
                )))
        });
        let color = color_of(&self.color, dark);
        let shown_monogram = if valid { monogram_text.clone() } else { self.letters_fallback() };
        let body: AnyElement = match self.mode {
            Mode::Lucide => {
                let names = filter_names(&self.query.read(cx).value());
                let results: AnyElement = if names.is_empty() {
                    div()
                        .py_8()
                        .text_center()
                        .tw_sm()
                        .text_color(theme.muted_foreground)
                        .child(jsx("No icons found."))
                        .into_any_element()
                } else {
                    Self::grid(
                        names
                            .into_iter()
                            .filter_map(|name| Some((name, lucide_icon(name)?)))
                            .map(|(name, glyph)| {
                                let selected = self.icon == name;
                                Self::cell(SharedString::from(format!("icon-{name}")), selected, cx)
                                    .child(glyph.size(px(20.)).text_color(color))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.icon = name.to_owned();
                                        cx.notify();
                                    }))
                                    .into_any_element()
                            })
                            .collect(),
                    )
                    .into_any_element()
                };
                let query = self.query.clone();
                v_flex()
                    .gap_4()
                    .child(div().capture_action(cx.listener(
                        move |_, _: &gpui_kit::component::input::Escape, window, cx| {
                            if !query.read(cx).value().is_empty() {
                                cx.stop_propagation();
                                query.update(cx, |state, cx| state.set_value("", window, cx));
                            }
                        },
                    ))
                    .child(form::input(&self.query, cx)))
                    .child(
                        div()
                            .id("icon-results")
                            .h(px(256.))
                            .overflow_y_scroll()
                            .child(results),
                    )
                    .into_any_element()
            }
            Mode::Monogram => h_flex()
                .gap_4()
                .py_2()
                .child(monogram_tile(
                    &shown_monogram,
                    color,
                    48.,
                    cx,
                ))
                .child(
                    v_flex()
                        .flex_1()
                        .gap_2()
                        .child(form::label(jsx("Letters"), None, cx))
                        .child(
                            form::input(&self.letters, cx)
                                .when(!valid, |d| d.border_color(theme.danger.opacity(0.36))),
                        )
                        .child(form::note(jsx("One or two letters or numbers."), cx)),
                )
                .into_any_element(),
            Mode::Emoji => v_flex()
                .gap_4()
                .child(
                    div().id("emoji-results").max_h(px(256.)).overflow_y_scroll().child(Self::grid(
                        EMOJIS
                            .iter()
                            .map(|(emoji, _)| {
                                let selected = self.emoji == *emoji;
                                Self::cell(SharedString::from(format!("emoji-{emoji}")), selected, cx)
                                    .text_size(px(20.))
                                    .child(*emoji)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.emoji = (*emoji).to_owned();
                                        cx.notify();
                                    }))
                                    .into_any_element()
                            })
                            .collect(),
                    )),
                )
                .child(
                    v_flex()
                        .child(
                            div()
                                .mb_2()
                                .tw_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.muted_foreground)
                                .child(jsx("Or paste any emoji")),
                        )
                        .child(form::input(&self.custom, cx)),
                )
                .into_any_element(),
        };
        let save_enabled = self.mode != Mode::Monogram || valid;
        dialog::overlay("project-icon-picker", cx)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|_, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.emit(PickerEvent::Close);
                }
                cx.stop_propagation();
            }))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(PickerEvent::Close)))
            .child(
                dialog::popup("project-icon-picker-popup", 512., cx)
                    .child(
                        dialog::header(
                            t("Choose project icon"),
                            Some(jsx("Choose an icon, emoji, or monogram.").into()),
                            cx,
                        )
                        .pb_3(),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_h_0()
                            .gap_4()
                            .px_6()
                            .pt_1()
                            .pb_6()
                            .child(h_flex().child(modes))
                            .children(colors)
                            .child(body),
                    )
                    .child(
                        dialog::footer(cx)
                            .child(
                                dialog::button("icon-cancel", None, t("Cancel"), Variant::Outline, cx)
                                    .on_click(cx.listener(|_, _, _, cx| cx.emit(PickerEvent::Close))),
                            )
                            .child(
                                dialog::button_with("icon-save", None, jsx("Save icon"), Variant::Primary, save_enabled, cx)
                                    .when(save_enabled, |b| {
                                        b.on_click(cx.listener(|this, _, _, cx| this.save(cx)))
                                    }),
                            ),
                    )
                    .child(
                        dialog::close_button("icon-picker-close", cx)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(PickerEvent::Close))),
                    ),
            )
    }
}

impl IconPicker {
    /// The automatic monogram, shown while the letters are not a valid one.
    fn letters_fallback(&self) -> String {
        monogram(&self.name)
    }
}

#[cfg(test)]
mod tests {
    use super::{LUCIDE_ALL_NAMES, POPULAR, PREFIX, file_for, filter_names, first_emoji, svg, valid_monogram};

    #[test]
    fn every_lucide_icon_resolves_by_its_saved_name() {
        assert!(LUCIDE_ALL_NAMES.len() > 1500);
        for name in POPULAR {
            assert!(file_for(name).is_some(), "{name}");
            assert!(svg(&format!("{PREFIX}{}.svg", file_for(name).unwrap())).is_some());
        }
        assert_eq!(file_for("code-2"), Some("code-xml"));
        assert!(file_for("not-an-icon").is_none());
    }

    #[test]
    fn icon_search_lists_popular_icons_until_a_query() {
        assert_eq!(filter_names("").len(), 24);
        assert_eq!(filter_names("  ")[0], "folder-code");
        let results = filter_names("arrow down");
        assert!(results.iter().all(|n| n.contains("arrow-down")));
        assert!(results.len() <= 60);
        assert!(filter_names("zzzz-nothing").is_empty());
    }

    #[test]
    fn monograms_take_one_or_two_letters_or_numbers() {
        assert!(valid_monogram("T3"));
        assert!(valid_monogram("A"));
        assert!(!valid_monogram("ABC"));
        assert!(!valid_monogram(""));
        assert!(!valid_monogram("-A"));
    }

    #[test]
    fn pasted_emoji_keep_their_first_grapheme() {
        assert_eq!(first_emoji(" 🚀 rocket").as_deref(), Some("🚀"));
        assert_eq!(first_emoji("🇩🇪").as_deref(), Some("🇩🇪"));
        assert_eq!(first_emoji("1️⃣").as_deref(), Some("1️⃣"));
        assert_eq!(first_emoji("abc"), None);
    }
}
