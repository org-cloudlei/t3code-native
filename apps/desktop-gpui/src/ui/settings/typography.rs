//! Typography (`TypographySettings.tsx`, `FontFamilyPicker.tsx`, `SettingsFontPreviews.tsx`):
//! the interface, prompt, code and terminal fonts with their sizes, word wrap, and the
//! separate-fonts switch. `theme::fonts` paints the choices.

use crate::i18n::{t, t_ctx, t_with};
use crate::ui::settings::kit::jsx;
use super::kit::{self, Row, choice};
use super::{SettingsView, client_default, set_client};
use crate::state::{Stores, Toast};
use crate::theme::fonts::{self, Fonts};
use crate::ui::popup;
use crate::ui::widgets::{Typography, lucide};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::json;
use std::rc::Rc;

struct Family {
    id: &'static str,
    title: &'static str,
    description: &'static str,
    family_key: &'static str,
    size_key: &'static str,
    sizes: (u32, u32),
    default_size: f32,
    default_family: String,
    monospace: bool,
}

const PROMPT_PREVIEW: &str = "Use $frontend-design to fix the flaky test in surface.test.ts and align the header with SettingsPanels.tsx before shipping.";

/// `TERMINAL_PREVIEW_TRANSCRIPT`.
const TERMINAL_PREVIEW: &str = concat!(
    "\x1b[1;32m→\x1b[0m \x1b[1;36mt3code\x1b[0m \x1b[1;34mgit:(\x1b[1;31mmain\x1b[1;34m)\x1b[0m \x1b[1;33m✗\x1b[0m vpr dev\r\n",
    "\r\n",
    "  \x1b[1;32mVITE\x1b[0m \x1b[32mv7.1.1\x1b[0m  \x1b[2mready in\x1b[0m \x1b[1m1.24s\x1b[0m\r\n",
    "\r\n",
    "  \x1b[32m→\x1b[0m  \x1b[2mLocal:\x1b[0m    \x1b[4;36mhttp://127.0.0.1:5173/\x1b[0m\r\n",
    "  \x1b[32m→\x1b[0m  \x1b[2mNetwork:\x1b[0m  \x1b[4;36mhttp://192.168.1.24:5173/\x1b[0m\r\n",
    "\r\n",
    "  \x1b[32m✓ 85 passed\x1b[0m   \x1b[33m△ 2 warnings\x1b[0m   \x1b[31m✗ 0 failed\x1b[0m\r\n",
    "\r\n",
    "  \x1b[42;30m READY \x1b[0m \x1b[2mwatching for changes, press\x1b[0m \x1b[1mq\x1b[0m \x1b[2mto quit\x1b[0m\r\n",
    "\r\n",
    "\x1b[1;32m→\x1b[0m \x1b[1;36mt3code\x1b[0m \x1b[1;34mgit:(\x1b[1;31mmain\x1b[1;34m)\x1b[0m \x1b[1;33m✗\x1b[0m ",
);

impl SettingsView {
    pub(super) fn render_typography(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let fonts = Fonts::read(&self.stores.prefs.read(cx).prefs);
        let mono = fonts::default_mono().to_owned();
        let sans = fonts::DEFAULT_SANS.to_owned();
        let interface_family = if fonts.sans.is_empty() {
            sans.clone()
        } else {
            fonts.sans.clone()
        };
        let interface = Family {
            id: "interface-font",
            title: "Interface font",
            description: "Everything outside code blocks and the terminal.",
            family_key: "fontFamilySans",
            size_key: "fontSizeInterface",
            sizes: fonts::INTERFACE_SIZES,
            default_size: fonts::DEFAULT_INTERFACE_SIZE,
            default_family: sans,
            monospace: false,
        };
        let code = |title: &'static str, description: &'static str| Family {
            id: "code-font",
            title,
            description,
            family_key: "fontFamilyCode",
            size_key: "fontSizeCode",
            sizes: fonts::CODE_SIZES,
            default_size: fonts::DEFAULT_CODE_SIZE,
            default_family: mono.clone(),
            monospace: true,
        };
        let mut rows: Vec<AnyElement> = Vec::new();
        if fonts.separate {
            rows.push(self.font_row(interface, None, cx).into_any_element());
            rows.push(
                self.font_row(
                    Family {
                        id: "prompt-font",
                        title: "Prompt font",
                        description: "Only the box you write prompts in. Mono works well here.",
                        family_key: "fontFamilyComposer",
                        size_key: "fontSizePrompt",
                        sizes: fonts::PROMPT_SIZES,
                        default_size: fonts::DEFAULT_PROMPT_SIZE,
                        default_family: interface_family,
                        monospace: false,
                    },
                    Some(prompt_preview(&fonts, cx)),
                    cx,
                )
                .into_any_element(),
            );
            rows.push(
                self.font_row(
                    code("Code font", "Code blocks, diffs, and file previews."),
                    Some(code_preview(&fonts, cx)),
                    cx,
                )
                .into_any_element(),
            );
            rows.push(
                self.font_row(
                    Family {
                        id: "terminal-font",
                        title: "Terminal font",
                        description: "Terminal output, independent from code blocks and diffs.",
                        family_key: "fontFamilyTerminal",
                        size_key: "fontSizeTerminal",
                        sizes: fonts::TERMINAL_SIZES,
                        default_size: fonts::DEFAULT_TERMINAL_SIZE,
                        default_family: mono.clone(),
                        monospace: true,
                    },
                    Some(terminal_preview(&fonts, cx)),
                    cx,
                )
                .into_any_element(),
            );
        } else {
            rows.push(
                self.font_row(interface, Some(prompt_preview(&fonts, cx)), cx)
                    .into_any_element(),
            );
            let previews = v_flex()
                .child(code_preview(&fonts, cx))
                .child(terminal_preview(&fonts, cx))
                .into_any_element();
            rows.push(
                self.font_row(
                    code(
                        "Monospace font",
                        "Code blocks, diffs, file previews, and the terminal.",
                    ),
                    Some(previews),
                    cx,
                )
                .into_any_element(),
            );
        }
        rows.push(
            self.client_toggle(
                "word-wrap",
                "Word wrap",
                t("Wrap long lines in code blocks, diffs, and file previews by default."),
                "wordWrap",
                cx,
            )
            .into_any_element(),
        );
        let toggle = self.stores.clone();
        let mut advanced = vec![
            kit::row("separate-fonts", t("Separate fonts"))
                .desc(t("Set the prompt, code, and terminal fonts separately instead of one monospace font."))
                .control(kit::switch(
                    "separate-fonts",
                    fonts.separate,
                    true,
                    move |checked, _, cx| {
                        toggle.prefs.update(cx, |store, cx| {
                            store.update(
                                |prefs| {
                                    if checked {
                                        prefs.client.insert(fonts::ADVANCED_KEY.into(), json!(true));
                                    } else {
                                        prefs.client.remove(fonts::ADVANCED_KEY);
                                    }
                                },
                                cx,
                            )
                        })
                    },
                    cx,
                ))
                .into_any_element(),
        ];
        if cfg!(target_os = "macos") {
            advanced.push(
                self.client_toggle(
                    "font-smoothing",
                    "Font smoothing",
                    t("Use thinner grayscale text smoothing instead of the macOS default."),
                    "fontSmoothing",
                    cx,
                )
                .into_any_element(),
            );
        }
        rows.push(self.fold("typography", advanced, cx));
        kit::section(t("Typography")).children(rows).into_any_element()
    }

    /// `FontFamilySettingsRow`: the family picker and the size select, with the preview below.
    fn font_row(&self, family: Family, preview: Option<AnyElement>, cx: &mut Context<Self>) -> Row {
        let value = self
            .client(family.family_key, cx)
            .as_str()
            .unwrap_or_default()
            .trim()
            .to_owned();
        let size = self
            .client(family.size_key, cx)
            .as_f64()
            .map(|v| v as f32)
            .unwrap_or(family.default_size);
        let changed = !value.is_empty() || size != family.default_size;
        let (reset, pick_size) = (self.stores.clone(), self.stores.clone());
        let (family_key, size_key) = (family.family_key, family.size_key);
        let sizes: Vec<kit::Choice> = (family.sizes.0..=family.sizes.1)
            .map(|n| choice(n.to_string(), format!("{n} px")))
            .collect();
        let size_select = kit::select(
            SharedString::from(format!("{}-size", family.id)),
            sizes,
            (size as u32).to_string(),
            move |picked, _, cx| {
                if let Ok(n) = picked.parse::<u32>() {
                    set_client(&pick_size, size_key, json!(n), cx);
                }
            },
        )
        .width(88.);
        let picker = font_picker(&family, value, self.stores.clone(), cx);
        let row = kit::row(family.id, t(family.title))
            .desc(t(family.description))
            .reset(changed, move |_, cx| {
                reset.prefs.update(cx, |store, cx| {
                    store.update(
                        |prefs| {
                            prefs.client.remove(family_key);
                            prefs.client.remove(size_key);
                        },
                        cx,
                    )
                })
            })
            .control(h_flex().gap_2().child(div().w(px(176.)).child(picker)).child(size_select));
        match preview {
            Some(preview) => row.child(preview),
            None => row,
        }
    }
}

/// `FontFamilyPicker`: a select-styled trigger opening a searchable list of the installed
/// families, each drawn in itself.
fn font_picker(family: &Family, selected: String, stores: Stores, cx: &mut App) -> AnyElement {
    let theme = cx.theme().clone();
    let search = cx
        .try_global::<SearchGlobal>()
        .map(|g| g.0.clone());
    let label = if selected.is_empty() {
        family.default_family.clone()
    } else {
        selected.clone()
    };
    let trigger = h_flex()
        .id(SharedString::from(format!("{}-family", family.id)))
        .h(px(28.))
        .w_full()
        .pl(px(9.))
        .pr(px(5.))
        .gap(px(6.))
        .rounded(px(8.))
        .border_1()
        .border_color(theme.input)
        .bg(if theme.is_dark() {
            theme.background.blend(theme.input.opacity(0.32))
        } else {
            theme.background
        })
        .shadow(kit::shadow_xs())
        .tw_sm()
        .text_color(theme.foreground)
        .cursor_pointer()
        .hover({
            let accent = theme.accent;
            move |s| s.bg(accent.opacity(0.5))
        })
        .child(div().flex_1().min_w_0().truncate().child(label))
        .child(
            lucide(Lucide::ChevronDown)
                .size(px(14.))
                .flex_none()
                .text_color(theme.muted_foreground.opacity(0.7)),
        );
    let Some(search) = search else {
        return trigger.into_any_element();
    };
    let default_family = family.default_family.clone();
    let monospace = family.monospace;
    let key = family.family_key;
    let open_search = search.clone();
    Popover::new(SharedString::from(format!("{}-family-popover", family.id)))
        .anchor(Anchor::TopRight)
        .appearance(false)
        .trigger(popup::trigger(trigger))
        .on_open_change(move |open, window, cx| {
            if *open {
                open_search.update(cx, |state, cx| {
                    state.set_value("", window, cx);
                    state.focus(window, cx);
                });
            }
        })
        .content(move |_, _, cx| {
            let popover = cx.entity();
            let theme = cx.theme().clone();
            let query = search.read(cx).value().trim().to_lowercase();
            let mut items: Vec<Option<String>> = Vec::new();
            if query.is_empty() {
                items.push(None);
            }
            items.extend(
                fonts::installed(cx)
                    .into_iter()
                    .filter(|f| query.is_empty() || f.to_lowercase().contains(&query))
                    .map(Some),
            );
            let selected = selected.clone();
            let default_family = default_family.clone();
            let stores = stores.clone();
            let count = items.len();
            let items = Rc::new(items);
            let list = uniform_list("font-list", count, {
                let items = items.clone();
                move |range, _, cx| {
                    let theme = cx.theme().clone();
                    range
                        .map(|index| {
                            let item = items[index].clone();
                            let shown = item.clone().unwrap_or_else(|| default_family.clone());
                            let is_selected = match &item {
                                None => selected.is_empty(),
                                Some(family) => *family == selected,
                            };
                            let (popover, stores) = (popover.clone(), stores.clone());
                            let pick = item.clone();
                            popup::item(SharedString::from(format!("font-{index}")), cx)
                                .h(px(30.))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .font_family(SharedString::from(shown.clone()))
                                        .child(shown),
                                )
                                .when(item.is_none(), |d| {
                                    d.child(
                                        div()
                                            .flex_none()
                                            .text_size(px(10.))
                                            .text_color(theme.muted_foreground.opacity(0.6))
                                            .child(t_ctx("default", "marks the default font")),
                                    )
                                })
                                .when(is_selected, |d| {
                                    d.child(
                                        lucide(Lucide::Check)
                                            .size(px(14.))
                                            .flex_none()
                                            .text_color(theme.muted_foreground),
                                    )
                                })
                                .on_click(move |_, window, cx| {
                                    popover.update(cx, |state, cx| state.dismiss(window, cx));
                                    match &pick {
                                        Some(family) if monospace && !fonts::is_monospace(family, cx) => {
                                            stores.show_toast(
                                                Toast::error(t_with("\"{font}\" isn't monospace", &[("font", family)]))
                                                    .description(t(
                                                        "Code and terminal need a fixed-width font, so the current font was kept.",
                                                    )),
                                                cx,
                                            );
                                        }
                                        Some(family) => set_client(&stores, key, json!(family), cx),
                                        None => set_client(&stores, key, client_default(key), cx),
                                    }
                                })
                                .into_any_element()
                        })
                        .collect()
                }
            })
            .h(px((count as f32 * 30.).clamp(30., 288.)));
            popup::surface(cx)
                .w(px(288.))
                .child(
                    h_flex()
                        .h(px(36.))
                        .px_3()
                        .gap_2()
                        .border_b_1()
                        .border_color(theme.border.opacity(0.7))
                        .child(
                            lucide(Lucide::Search)
                                .size(px(16.))
                                .flex_none()
                                .text_color(theme.muted_foreground),
                        )
                        .child(
                            div().flex_1().min_w_0().child(
                                Input::new(&search)
                                    .appearance(false)
                                    .h(px(34.))
                                    .px_0()
                                    .py_0()
                                    .text_size(px(14.)),
                            ),
                        ),
                )
                .child(
                    v_flex()
                        .p_1()
                        .when(count == 0, |d| {
                            d.child(
                                div()
                                    .py_6()
                                    .text_center()
                                    .tw_sm()
                                    .text_color(theme.muted_foreground)
                                    .child(jsx("No fonts found.")),
                            )
                        })
                        .when(count > 0, |d| d.child(list)),
                )
        })
        .into_any_element()
}

/// The font list's search field, shared by the four pickers (one opens at a time).
pub(super) struct SearchGlobal(pub Entity<InputState>);

impl Global for SearchGlobal {}

pub(super) fn init(window: &mut Window, cx: &mut App) {
    if cx.has_global::<SearchGlobal>() {
        return;
    }
    let input = cx.new(|cx| InputState::new(window, cx).placeholder("Search fonts…"));
    cx.set_global(SearchGlobal(input));
}

/// The font search's placeholder in the active locale.
pub(super) fn localize(window: &mut Window, cx: &mut App) {
    let input = cx.global::<SearchGlobal>().0.clone();
    kit::placeholder(&input, t("Search fonts…"), window, cx);
}

/// `PromptFontPreview`: the composer's text in the prompt font, with its skill and file chips.
fn prompt_preview(fonts: &Fonts, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let chip = |label: &str, icon: Lucide| {
        h_flex()
            .flex_none()
            .px_1()
            .gap_1()
            .rounded(px(4.))
            .bg(theme.accent)
            .child(lucide(icon).size(px(12.)).text_color(theme.muted_foreground))
            .child(label.to_owned())
    };
    let mut words = h_flex().flex_wrap().gap_x(px(4.)).gap_y(px(2.));
    for word in PROMPT_PREVIEW.split(' ') {
        words = match word {
            "$frontend-design" => words.child(chip("frontend-design", Lucide::Zap)),
            "surface.test.ts" | "SettingsPanels.tsx" => words.child(chip(word, Lucide::File)),
            _ => words.child(word.to_owned()),
        };
    }
    div()
        .mt_1()
        .mb_2()
        .rounded(px(8.))
        .border_1()
        .border_color(theme.border)
        .bg(theme.background)
        .px_3()
        .py_2()
        .font_family(fonts.composer_family())
        .text_size(px(fonts.prompt_size()))
        .line_height(relative(1.625))
        .text_color(theme.foreground)
        .child(words)
        .into_any_element()
}

/// `CodeFontPreview`: a small unified diff in the code font and size.
fn code_preview(fonts: &Fonts, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let extra = crate::theme::extra(cx);
    let (deletion, addition) = (rgb(0xfb2c36), rgb(0x00c950));
    let line = |sign: &str, text: &str, color: Option<Rgba>| {
        h_flex()
            .px_3()
            .gap_3()
            .when_some(color, |d, c| d.bg(Hsla::from(c).opacity(0.12)))
            .child(
                div()
                    .w(px(10.))
                    .flex_none()
                    .text_color(color.map(Hsla::from).unwrap_or(theme.muted_foreground))
                    .child(sign.to_owned()),
            )
            .child(div().child(text.to_owned()))
    };
    v_flex()
        .mt_1()
        .mb_2()
        .overflow_hidden()
        .rounded(px(8.))
        .border_1()
        .border_color(extra.code_block_border)
        .bg(extra.code_block_bg)
        .font_family(fonts.code_family())
        .text_size(px(fonts.code_size()))
        .line_height(px((fonts.size_code * 1.6).round() / fonts.zoom()))
        .text_color(theme.foreground)
        .child(
            h_flex()
                .px_3()
                .py_1p5()
                .gap_2()
                .border_b_1()
                .border_color(extra.code_block_border)
                .text_color(extra.code_block_header)
                .child("src/formatUser.ts")
                .child(div().text_color(Hsla::from(deletion)).child("-1"))
                .child(div().text_color(Hsla::from(addition)).child("+1")),
        )
        .child(
            v_flex()
                .py_1()
                .child(line(" ", "export function formatUser(user: User) {", None))
                .child(line("-", "  return user.name.toUpperCase();", Some(deletion)))
                .child(line(
                    "+",
                    "  return `${user.name} <${user.email}>`; // 0O 1lI",
                    Some(addition),
                ))
                .child(line(" ", "}", None)),
        )
        .into_any_element()
}

/// `TerminalFontPreview`: the transcript as the terminal draws it, in its font and size.
fn terminal_preview(fonts: &Fonts, cx: &App) -> AnyElement {
    use crate::ui::terminal::grid;
    let theme = cx.theme();
    let extra = crate::theme::extra(cx);
    let colors = grid::Colors {
        foreground: extra.terminal_foreground,
        background: extra.terminal_background,
        ..grid::Colors::new(theme.foreground, theme.background, theme.is_dark())
    };
    let rows = TERMINAL_PREVIEW.split("\r\n").count() as u16;
    let mut parser = vt100::Parser::new(rows, 120, 0);
    parser.process(TERMINAL_PREVIEW.as_bytes());
    let frame = grid::frame(parser.screen(), &colors, 0, None, grid::CursorState::Hidden);
    let family: SharedString = fonts
        .terminal_family()
        .unwrap_or_else(|| fonts::default_mono().to_owned())
        .into();
    let size = fonts.terminal_size();
    let line_height = (size * fonts.zoom() * 1.35).round() / fonts.zoom();
    let mut lines: Vec<Vec<AnyElement>> = (0..rows).map(|_| Vec::new()).collect();
    let mut cursor = vec![0u16; rows as usize];
    for run in &frame.runs {
        let row = run.row as usize;
        if row >= lines.len() {
            continue;
        }
        if run.col > cursor[row] {
            lines[row].push(div().child(" ".repeat((run.col - cursor[row]) as usize)).into_any_element());
        }
        let fill = frame.fills.iter().find(|f| {
            f.row == run.row && f.col <= run.col && run.col < f.col + f.cols
        });
        lines[row].push(
            div()
                .text_color(run.color)
                .when(run.bold, |d| d.font_weight(FontWeight::BOLD))
                .when(run.underline, |d| d.underline())
                .when_some(fill, |d, f| d.bg(f.color))
                .child(run.text.clone())
                .into_any_element(),
        );
        cursor[row] = run.col + run.cols;
    }
    v_flex()
        .mt_1()
        .mb_2()
        .overflow_hidden()
        .rounded(px(8.))
        .border_1()
        .border_color(theme.border)
        .bg(extra.terminal_background)
        .p_1()
        .font_family(family)
        .text_size(px(size))
        .line_height(px(line_height))
        .text_color(extra.terminal_foreground)
        .children(lines.into_iter().map(|runs| {
            h_flex()
                .h(px(line_height))
                .whitespace_nowrap()
                .overflow_hidden()
                .children(runs)
        }))
        .into_any_element()
}
