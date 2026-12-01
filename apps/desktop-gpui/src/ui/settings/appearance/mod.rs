//! Appearance (`AppearanceSettingsPanel.tsx`): the theme library (`ThemeSettings.tsx`) with the
//! device's own themes, the Interface rows, and Typography (`typography.rs`).

mod dialogs;
pub mod slider;

use super::kit::{self, choice};
use super::theme_editor::{self, Session};
use super::{SettingsView, client_default, set_client};
use crate::i18n::t_jsx;
use crate::i18n::{t, t_ctx, t_with};
use crate::prefs::ThemePreference;
use crate::theme::custom::{self, CustomTheme};
use crate::theme::{self, Appearance};
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::rc::Rc;

/// What Appearance keeps between renders.
#[derive(Default)]
pub(in crate::ui::settings) struct AppearancePane {
    /// `CustomThemeCollectionCard`'s shown variant, by collection.
    variants: HashMap<String, usize>,
    /// The open radial picker: the collection and the appearance it fans out for.
    radial: Option<(String, Appearance)>,
    /// `PanelAnimationsPreview`: a click closes or reopens its panels at the chosen speed.
    preview_closed: bool,
    preview_motion: crate::ui::motion::Presence,
}

type Run = Rc<dyn Fn(&mut Window, &mut App)>;

/// What a card's actions do.
struct CardActions {
    duplicate: Option<Run>,
    edit: Option<Run>,
    export: Option<Run>,
    /// Remove, and whether it removes from a collection.
    remove: Option<(Run, bool)>,
}

/// `collectionVariantLabels`: the words every variant shares are dropped from each.
fn variant_labels(themes: &[CustomTheme]) -> Vec<String> {
    if themes.is_empty() {
        return Vec::new();
    }
    let words: Vec<Vec<&str>> = themes
        .iter()
        .map(|t| t.label().split_whitespace().collect())
        .collect();
    let first = &words[0];
    let shared = first.iter().enumerate().position(|(index, word)| {
        words
            .iter()
            .any(|w| w.get(index).map(|x| x.to_lowercase()) != Some(word.to_lowercase()))
    });
    let prefix = shared.unwrap_or(first.len().saturating_sub(1));
    themes
        .iter()
        .zip(&words)
        .map(|(theme, w)| {
            let short = w.get(prefix..).map(|rest| rest.join(" ")).unwrap_or_default();
            if short.trim().is_empty() {
                theme.label().to_owned()
            } else {
                short
            }
        })
        .collect()
}

/// `downloadThemeFile`: the native save dialog in place of a browser download.
fn export_theme(theme: CustomTheme, cx: &mut App) {
    let directory = dirs::download_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_default();
    let name = format!("{}.json", theme.id());
    let path = cx.prompt_for_new_path(&directory, Some(&name));
    let contents = custom::serialize_file(&theme);
    let stores = crate::state::Stores::get(cx);
    cx.spawn(async move |cx| {
        let Ok(Ok(Some(path))) = path.await else {
            return;
        };
        if let Err(error) = std::fs::write(&path, contents) {
            cx.update(|cx| {
                stores.show_toast(
                    crate::state::Toast::error("Couldn’t export theme").error_description(error.to_string()),
                    cx,
                )
            });
        }
    })
    .detach();
}

pub(super) fn open_editor(
    editing: Option<String>,
    seed: Option<String>,
    seed_name: Option<String>,
    window: &mut Window,
    cx: &mut App,
) {
    let initial = theme::picked(cx).appearance;
    theme_editor::open(
        Session {
            editing,
            seed,
            seed_name,
            initial,
        },
        window,
        cx,
    );
}

impl SettingsView {
    pub(super) fn render_appearance(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut sections = vec![self.render_theme_library(cx)];
        sections.push(self.render_interface(cx));
        sections.push(self.render_typography(cx));
        sections
    }

    fn render_theme_library(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let extra = theme::extra(cx);
        let picked = theme::picked(cx);
        let preference = picked.mode.clone();
        // `wireframeColors`: each appearance shows the card that owns it.
        let sketch = |mode: Appearance, cx: &App| {
            Some((mode, *theme::card(picked.owner(mode), cx).preview(mode)))
        };
        let (light, dark) = (sketch(Appearance::Light, cx), sketch(Appearance::Dark, cx));
        let schemes = [
            (ThemePreference::System, "System", [light, dark]),
            (ThemePreference::Light, "Light", [light, None]),
            (ThemePreference::Dark, "Dark", [dark, None]),
        ];
        let scheme_label = |label: &str| match label {
            "System" => t("System"),
            "Light" => t("Light"),
            _ => t("Dark"),
        };
        let tiles = schemes
            .into_iter()
            .map(|(value, label, panes)| {
                let selected = value == preference;
                let accent = theme.accent;
                v_flex()
                    .id(SharedString::from(format!("scheme-{label}")))
                    .flex_1()
                    .min_w_0()
                    .h(px(180.))
                    .p_2()
                    .gap(px(6.))
                    .rounded(px(12.))
                    .border_1()
                    .cursor_pointer()
                    .map(|d| {
                        if selected {
                            d.border_color(theme.ring)
                                .border_2()
                                .p(px(7.))
                                .bg(accent.opacity(0.3))
                        } else {
                            d.border_color(theme.border.opacity(0.7))
                                .bg(extra.card.opacity(0.6))
                                .hover(move |s| s.bg(accent.opacity(0.1)))
                        }
                    })
                    .child(wireframe(panes, cx))
                    .child(
                        div()
                            .text_center()
                            .tw_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if selected {
                                theme.foreground
                            } else {
                                theme.muted_foreground
                            })
                            .child(scheme_label(label)),
                    )
                    .on_click(move |_, _, cx| theme::set_mode(value.clone(), cx))
            })
            .collect::<Vec<_>>();
        let create_seed = picked.owner(picked.appearance).map(str::to_owned);
        let theme_buttons = h_flex()
            .gap_2()
            .child(
                kit::outline_button_xs(
                    "create-theme",
                    Some(Lucide::Paintbrush),
                    t_jsx("Create theme"),
                    true,
                    cx,
                )
                .on_click(move |_, window, cx| {
                    open_editor(None, create_seed.clone(), None, window, cx)
                }),
            )
            .child(
                kit::outline_button_xs("add-theme", Some(Lucide::Plus), t_jsx("Add theme"), true, cx)
                    .on_click(|_, window, cx| dialogs::open_import(window, cx)),
            );
        let cards = theme::cards(cx);
        let library = theme::applied(cx).custom.clone();
        let mut elements: Vec<AnyElement> = Vec::new();
        for (index, card) in cards.into_iter().filter(|c| !c.custom).enumerate() {
            let seed = card.id.clone();
            let seed_name = t_with("{label} copy", &[("label", &card.label)]);
            let actions = CardActions {
                duplicate: Some(Rc::new(move |window, cx| {
                    open_editor(None, seed.clone(), Some(seed_name.clone()), window, cx)
                })),
                edit: None,
                export: None,
                remove: None,
            };
            elements.push(theme_card(index, card, &picked, actions, cx).into_any_element());
        }
        // `customThemeCollections`: one card per collection, in first-seen order.
        let mut groups: Vec<(String, Vec<CustomTheme>)> = Vec::new();
        for custom_theme in &library {
            let key = match &custom_theme.collection {
                Some(collection) => format!("collection:{}", collection.id),
                None => format!("theme:{}", custom_theme.id()),
            };
            match groups.iter_mut().find(|(k, _)| *k == key) {
                Some((_, themes)) => themes.push(custom_theme.clone()),
                None => groups.push((key, vec![custom_theme.clone()])),
            }
        }
        for (key, themes) in groups {
            elements.push(self.collection_card(&key, themes, &picked, cx));
        }
        // `repeat(auto-fit, minmax(16rem, 1fr))` fits two columns in the settings page.
        let mut grid = v_flex().w_full().gap_2();
        let mut elements = elements.into_iter().peekable();
        while elements.peek().is_some() {
            let row: Vec<AnyElement> = elements.by_ref().take(2).collect();
            let missing = 2 - row.len();
            grid = grid.child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .items_start()
                    .children(row)
                    .children((0..missing).map(|_| div().flex_1())),
            );
        }
        v_flex()
            .gap(px(12.))
            .child(
                div()
                    .min_h(px(28.))
                    .flex()
                    .items_center()
                    .px_4()
                    .tw_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.foreground)
                    .child(t("Color scheme")),
            )
            .child(h_flex().gap_3().children(tiles))
            .child(
                h_flex()
                    .pt(px(21.))
                    .px_4()
                    .justify_between()
                    .child(
                        div()
                            .tw_base()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.foreground)
                            .child(t("Themes")),
                    )
                    .child(theme_buttons),
            )
            .child(grid)
            .into_any_element()
    }

    /// `CustomThemeCollectionCard`.
    fn collection_card(
        &mut self,
        key: &str,
        themes: Vec<CustomTheme>,
        picked: &theme::Picked,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active_index = themes
            .iter()
            .position(|t| !picked.modes_for(Some(t.id())).is_empty())
            .unwrap_or(0);
        let index = (*self
            .appearance
            .variants
            .entry(key.to_owned())
            .or_insert(active_index))
        .min(themes.len().saturating_sub(1));
        let shown = themes[index].clone();
        let card = theme::Card {
            custom: true,
            ..theme::Card::of(&shown.definition)
        };
        let collection_themes = themes.clone();
        let removal = shown.clone();
        let actions = CardActions {
            duplicate: Some({
                let (id, name) = (shown.id().to_owned(), t_with("{label} copy", &[("label", shown.label())]));
                Rc::new(move |window, cx| {
                    open_editor(None, Some(id.clone()), Some(name.clone()), window, cx)
                })
            }),
            edit: Some({
                let id = shown.id().to_owned();
                Rc::new(move |window, cx| open_editor(Some(id.clone()), None, None, window, cx))
            }),
            export: Some({
                let shown = shown.clone();
                Rc::new(move |_, cx| export_theme(shown.clone(), cx))
            }),
            remove: Some((
                Rc::new(move |window, cx| {
                    dialogs::open_remove(removal.clone(), collection_themes.clone(), window, cx)
                }),
                themes.len() > 1,
            )),
        };
        let element_index = 1000 + self.appearance.variants.len();
        if themes.len() <= 1 {
            return theme_card(element_index, card, picked, actions, cx).into_any_element();
        }
        let label = shown
            .collection
            .as_ref()
            .map(|c| c.label.clone())
            .unwrap_or_else(|| shown.label().to_owned());
        self.variant_card(key, element_index, label, themes, picked, actions, cx)
    }

    /// The collection card with `variantNavigation`: the shown light and dark variants, each
    /// fanning out the others while hovered.
    #[allow(clippy::too_many_arguments)]
    fn variant_card(
        &mut self,
        key: &str,
        index: usize,
        label: String,
        themes: Vec<CustomTheme>,
        picked: &theme::Picked,
        actions: CardActions,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let extra = theme::extra(cx);
        let short = variant_labels(&themes);
        let view = cx.entity().downgrade();
        let accent = theme.accent;
        let mut root = div().relative().h(px(80.)).w_full();
        for mode in [Appearance::Light, Appearance::Dark] {
            let options: Vec<(usize, String, theme::Preview)> = themes
                .iter()
                .enumerate()
                .filter_map(|(i, t)| {
                    t.definition
                        .colors_for(mode)
                        .map(|colors| (i, short[i].clone(), theme::palette::preview(colors)))
                })
                .collect();
            let Some(selected) = options
                .iter()
                .find(|(i, ..)| picked.modes_for(Some(themes[*i].id())).contains(&mode))
                .or(options.first())
                .cloned()
            else {
                continue;
            };
            let offset = if mode.is_dark() { 52. } else { -52. };
            let is_open = self.appearance.radial.as_ref() == Some(&(key.to_owned(), mode));
            let active = picked.modes_for(Some(themes[selected.0].id())).contains(&mode);
            let mode_label = if mode.is_dark() { "Dark" } else { "Light" };
            let pick = {
                let (view, key, themes) = (view.clone(), key.to_owned(), themes.clone());
                move |theme_index: usize, cx: &mut App| {
                    let _ = view.update(cx, |this, cx| {
                        this.appearance.variants.insert(key.clone(), theme_index);
                        cx.notify();
                    });
                    theme::assign_half(mode, Some(themes[theme_index].id().to_owned()), cx);
                }
            };
            let open = {
                let (view, key) = (view.clone(), key.to_owned());
                move |hovered: bool, cx: &mut App| {
                    let _ = view.update(cx, |this, cx| {
                        if hovered {
                            this.appearance.radial = Some((key.clone(), mode));
                        } else if this.appearance.radial.as_ref() == Some(&(key.clone(), mode)) {
                            this.appearance.radial = None;
                        }
                        cx.notify();
                    });
                }
            };
            let main_pick = pick.clone();
            let main_index = selected.0;
            let main_open = open.clone();
            root = root.child(
                div()
                    .id(SharedString::from(format!("variant-{index}-{mode_label}")))
                    .absolute()
                    .top(px(8.))
                    .left(relative(0.5))
                    .ml(px(offset - 28.))
                    .size(px(56.))
                    .rounded_full()
                    .cursor_pointer()
                    .child(super::super::theme_swatch::circle(&selected.2, mode, 56., false, cx))
                    .when(active, |d| {
                        d.child(
                            div()
                                .absolute()
                                .inset_0()
                                .rounded_full()
                                .border_2()
                                .border_color(theme.ring),
                        )
                        .child(
                            div()
                                .absolute()
                                .right(px(-2.))
                                .bottom(px(-2.))
                                .size(px(16.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded_full()
                                .border_1()
                                .border_color(theme.border.opacity(0.7))
                                .bg(theme.background)
                                .child(
                                    lucide(if mode.is_dark() { Lucide::Moon } else { Lucide::Sun })
                                        .size(px(10.))
                                        .text_color(theme.foreground),
                                ),
                        )
                    })
                    .tooltip(tip(format!("{}: {}", if mode.is_dark() { t("Dark") } else { t("Light") }, selected.1)))
                    .on_hover(move |hovered, _, cx| {
                        if *hovered {
                            main_open(true, cx)
                        }
                    })
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        main_pick(main_index, cx)
                    }),
            );
            root = root.child(
                h_flex()
                    .absolute()
                    .bottom_0()
                    .left(relative(0.5))
                    .ml(px(offset - 48.))
                    .w(px(96.))
                    .justify_center()
                    .gap_1()
                    .text_size(px(11.))
                    .line_height(px(16.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.foreground)
                    .child(div().truncate().child(selected.1.clone()))
                    .when(options.len() > 1, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .rounded_full()
                                .bg(theme.muted)
                                .px_1()
                                .text_size(px(10.))
                                .line_height(px(14.))
                                .text_color(theme.muted_foreground)
                                .child(format!("+{}", options.len() - 1)),
                        )
                    }),
            );
            if is_open && options.len() > 1 {
                let count = options.len();
                for (option_index, (theme_index, option_label, preview)) in
                    options.into_iter().enumerate()
                {
                    let progress = option_index as f32 / (count - 1) as f32 - 0.5;
                    let child_x = offset + progress * 68.;
                    let child_y = progress.abs() * 10.;
                    let option_active =
                        picked.modes_for(Some(themes[theme_index].id())).contains(&mode);
                    let option_pick = pick.clone();
                    root = root.child(
                        div()
                            .id(SharedString::from(format!(
                                "variant-{index}-{mode_label}-{option_index}"
                            )))
                            .absolute()
                            .top(px(4. + child_y))
                            .left(relative(0.5))
                            .ml(px(child_x - 14.))
                            .size(px(28.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .bg(theme.background)
                            .cursor_pointer()
                            .shadow(kit::shadow_xs())
                            .border_color(if option_active {
                                theme.ring
                            } else {
                                theme.border.opacity(0.7)
                            })
                            .map(|d| if option_active { d.border_2() } else { d.border_1() })
                            .child(super::super::theme_swatch::circle(&preview, mode, 24., false, cx))
                            .tooltip(tip(if mode.is_dark() {
                                t_with("Use {label} for dark mode", &[("label", &option_label)])
                            } else {
                                t_with("Use {label} for light mode", &[("label", &option_label)])
                            }))
                            .on_click(move |_, _, cx| {
                                cx.stop_propagation();
                                option_pick(theme_index, cx)
                            }),
                    );
                }
            }
        }
        let close_radial = {
            let view = view.clone();
            let key = key.to_owned();
            move |hovered: &bool, _: &mut Window, cx: &mut App| {
                if !*hovered {
                    let _ = view.update(cx, |this, cx| {
                        if this.appearance.radial.as_ref().is_some_and(|(k, _)| *k == key) {
                            this.appearance.radial = None;
                            cx.notify();
                        }
                    });
                }
            }
        };
        let defaults = {
            let (view, key, themes) = (view.clone(), key.to_owned(), themes.clone());
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                let light = themes.iter().find(|t| t.modes().contains(&Appearance::Light));
                let dark = themes.iter().find(|t| t.modes().contains(&Appearance::Dark));
                if let Some(light) = light {
                    theme::assign_half(Appearance::Light, Some(light.id().to_owned()), cx);
                }
                if let Some(dark) = dark {
                    theme::assign_half(Appearance::Dark, Some(dark.id().to_owned()), cx);
                }
                let _ = view.update(cx, |this, cx| {
                    this.appearance.variants.insert(key.clone(), 0);
                    cx.notify();
                });
            }
        };
        v_flex()
            .id(SharedString::from(format!("theme-card-{index}")))
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .rounded(px(12.))
            .border_1()
            .border_color(theme.border.opacity(0.7))
            .bg(extra.card.opacity(0.6))
            .cursor_pointer()
            .hover(move |s| s.bg(accent.opacity(0.1)))
            .tooltip(tip(t("Use the first variants for light and dark")))
            .child(
                div()
                    .id(SharedString::from(format!("theme-card-{index}-variants")))
                    .on_hover(close_radial)
                    .child(root),
            )
            .child(card_footer(index, label, actions, cx))
            .on_click(defaults)
            .into_any_element()
    }

    fn render_interface(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let number = |value: &Value, fallback: f32| value.as_f64().map_or(fallback, |v| v as f32);
        let slider_row = |this: &SettingsView,
                          id: &'static str,
                          title: String,
                          description: String,
                          key: &'static str,
                          range: slider::Range,
                          suffix: &'static str,
                          cx: &App| {
            let value = number(&this.client(key, cx), number(&client_default(key), range.min));
            let default = number(&client_default(key), range.min);
            let (reset, change) = (this.stores.clone(), this.stores.clone());
            kit::row(id, title)
                .desc(description)
                .reset(value != default, move |_, cx| {
                    set_client(&reset, key, client_default(key), cx)
                })
                .control(
                    h_flex()
                        .w(px(208.))
                        .gap_3()
                        .child(slider::output(format!("{value}{suffix}"), 48., cx))
                        .child(slider::slider(
                            id,
                            value,
                            range,
                            move |next, _, cx| {
                                set_client(&change, key, json!(next.round() as i64), cx)
                            },
                            cx,
                        )),
                )
        };
        let contrast = slider_row(
            self,
            "setting-appearance-contrast",
            t("Contrast"),
            t("Adjust the contrast of colors and borders across the interface."),
            "appearanceContrast",
            slider::Range {
                min: 50.,
                max: 200.,
                step: 5.,
            },
            "%",
            cx,
        );
        let glass = slider_row(
            self,
            "setting-glass-opacity",
            t("Glass opacity"),
            t("Higher values make menus, dialogs, and the composer more solid."),
            "glassOpacity",
            slider::Range {
                min: 40.,
                max: 100.,
                step: 5.,
            },
            "%",
            cx,
        );
        let chat_width = self.choice_row(
            "chat-width",
            t("Chat width"),
            t("Set how wide messages and the composer can grow on large screens."),
            "chatWidth",
            vec![
                choice("comfortable", t("Comfortable (default)")),
                choice("wide", t("Wide")),
                choice("full", t_ctx("Full", "chat width")),
            ],
            match self.client("chatWidth", cx).as_str() {
                Some("wide") => t("Wide"),
                Some("full") => t_ctx("Full", "chat width"),
                _ => t("Comfortable"),
            },
            cx,
        );
        let html_width = self.choice_row(
            "html-preview-width",
            t("HTML preview width"),
            t("Let HTML previews in a chat grow wider than its messages, which stay centered."),
            "htmlPreviewWidth",
            vec![
                choice("chat", t("Match chat (default)")),
                choice("wide", t("Wide")),
                choice("full", t_ctx("Full", "chat width")),
            ],
            match self.client("htmlPreviewWidth", cx).as_str() {
                Some("wide") => t("Wide"),
                Some("full") => t_ctx("Full", "chat width"),
                _ => t_ctx("Match chat", "HTML preview width"),
            },
            cx,
        );
        let effort = self.choice_row(
            "effort-display",
            t("Effort display"),
            t("Show reasoning effort in the composer as its name, such as High, or as bars."),
            "effortDisplay",
            vec![
                choice("label", t("Word (default)")),
                choice("bars", t_ctx("Bars", "show effort as bars")),
            ],
            if self.client("effortDisplay", cx) == json!("bars") {
                t_ctx("Bars", "show effort as bars")
            } else {
                t_ctx("Word", "show effort as a word")
            },
            cx,
        );
        let math = self.toggle_row(
            "math-rendering",
            t("Render math"),
            t("Typeset LaTeX math, such as $x^2$ or \\[x^2\\], in messages and Markdown previews. The composer keeps TeX source editable."),
            "mathRenderingEnabled",
            cx,
        );
        let animation = {
            let value = number(&self.client("panelAnimationDurationMs", cx), 0.);
            let (reset, change) = (self.stores.clone(), self.stores.clone());
            kit::row("panel-animations", t("Panel animations"))
                .desc(t("Set how fast panels open and close."))
                .reset(value != 0., move |_, cx| {
                    set_client(&reset, "panelAnimationDurationMs", json!(0), cx)
                })
                .control(
                    h_flex()
                        .gap_4()
                        .child(div().w(px(112.)).child(self.animation_preview(cx)))
                        .child(
                            h_flex()
                                .w(px(208.))
                                .gap_3()
                                .child(slider::output(format!("{value} ms"), 64., cx))
                                .child(slider::slider(
                                    "panel-animations",
                                    value,
                                    slider::Range {
                                        min: 0.,
                                        max: 400.,
                                        step: 25.,
                                    },
                                    move |next, _, cx| {
                                        set_client(
                                            &change,
                                            "panelAnimationDurationMs",
                                            json!(next.round() as i64),
                                            cx,
                                        )
                                    },
                                    cx,
                                )),
                        ),
                )
        };
        let advanced = vec![
            animation.into_any_element(),
            self.environment_identification_row(cx),
            self.toggle_row(
                "composer-context",
                t("Composer context"),
                t("Keep branch and worktree controls below the composer after a thread starts."),
                "persistComposerContextStrip",
                cx,
            )
            .into_any_element(),
        ];
        kit::section(t("Interface"))
            .child(contrast)
            .child(glass)
            .child(chat_width)
            .child(html_width)
            .child(self.thread_details_items_row(cx))
            .child(self.sidebar_row_layout_row(cx))
            .child(effort)
            .child(math)
            .child(self.fold("appearance-interface", advanced, cx))
            .into_any_element()
    }

    /// The environment identification row: the labels follow the running channel.
    fn environment_identification_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let config = &self.stores.config.read(cx).config;
        let version = config
            .raw
            .pointer("/environment/serverVersion")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let stage = crate::ui::stage::stage(version.as_deref());
        let mode = self.client("environmentIdentificationMode", cx);
        let mode_str = mode.as_str().unwrap_or("artwork").to_owned();
        let options: Vec<(&str, &str)> = match stage {
            Some(crate::ui::stage::Stage::Dev) => vec![
                ("artwork", "Dev artwork"),
                ("nightly-artwork", "Nightly artwork"),
                ("pill", "Version pill"),
                ("none", "None"),
            ],
            Some(crate::ui::stage::Stage::Nightly) => vec![
                ("artwork", "Nightly artwork"),
                ("dev-artwork", "Dev artwork"),
                ("pill", "Version pill"),
                ("none", "None"),
            ],
            None => vec![
                ("artwork", "None"),
                ("nightly-artwork", "Nightly artwork"),
                ("dev-artwork", "Dev artwork"),
            ],
        };
        let label = options
            .iter()
            .find(|(value, _)| *value == mode_str)
            .map(|(_, label)| *label)
            .unwrap_or(match mode_str.as_str() {
                "nightly-artwork" => "Nightly artwork",
                "dev-artwork" => "Dev artwork",
                "pill" => "Version pill",
                "none" => "None",
                _ => "Artwork",
            });
        // `themeHidesEnvironmentArtwork`: palettes without artwork show the pill instead.
        let effective_pill = mode_str == "pill"
            || (theme::applied(cx).art.is_none() && mode_str != "none");
        let hides = effective_pill
            && match mode_str.as_str() {
                "nightly-artwork" | "dev-artwork" => true,
                "artwork" => stage.is_some(),
                _ => false,
            };
        let description = if hides {
            if stage.is_some() {
                t("Only built-in themes show artwork, so this theme shows the version pill.")
            } else {
                t("Only built-in themes show artwork.")
            }
        } else if stage.is_some() {
            t("Choose how Dev and Nightly environments are identified.")
        } else {
            t("Show Dev or Nightly artwork in the sidebar header.")
        };
        let (reset, pick) = (self.stores.clone(), self.stores.clone());
        kit::row("environment-identification", t("Environment identification"))
            .desc(description)
            .reset(mode_str != "artwork", move |_, cx| {
                set_client(&reset, "environmentIdentificationMode", json!("artwork"), cx)
            })
            .select(
                kit::select(
                    "environment-identification",
                    options.iter().map(|(v, l)| choice(*v, identification_label(l))).collect(),
                    mode_str.clone(),
                    move |value, _, cx| {
                        set_client(&pick, "environmentIdentificationMode", json!(value.as_ref()), cx)
                    },
                )
                .label(identification_label(label)),
            )
            .into_any_element()
    }

    /// `client_choice` with translated copy and the trigger's shown label.
    #[allow(clippy::too_many_arguments)]
    fn choice_row(
        &self,
        id: &'static str,
        title: String,
        description: String,
        key: &'static str,
        choices: Vec<kit::Choice>,
        label: String,
        cx: &App,
    ) -> kit::Row {
        let current = self.client(key, cx);
        let (reset, pick) = (self.stores.clone(), self.stores.clone());
        kit::row(id, title)
            .desc(description)
            .reset(current != client_default(key), move |_, cx| {
                set_client(&reset, key, client_default(key), cx)
            })
            .select(
                kit::select(id, choices, super::value_key(&current), move |value, _, cx| {
                    set_client(&pick, key, super::choice_value(&value), cx)
                })
                .label(label),
            )
    }

    /// `client_toggle` with translated copy.
    fn toggle_row(&self, id: &'static str, title: String, description: String, key: &'static str, cx: &App) -> kit::Row {
        let checked = self.client(key, cx) == json!(true);
        let (reset, toggle) = (self.stores.clone(), self.stores.clone());
        kit::row(id, title)
            .desc(description)
            .reset(self.client(key, cx) != client_default(key), move |_, cx| {
                set_client(&reset, key, client_default(key), cx)
            })
            .control(kit::switch(
                id,
                checked,
                true,
                move |checked, _, cx| set_client(&toggle, key, json!(checked), cx),
                cx,
            ))
    }
}

/// `ENVIRONMENT_IDENTIFICATION_LABELS` in the UI language.
fn identification_label(label: &str) -> String {
    match label {
        "Artwork" => t("Artwork"),
        "Nightly artwork" => t("Nightly artwork"),
        "Dev artwork" => t("Dev artwork"),
        "Version pill" => t("Version pill"),
        "None" => t("None"),
        _ => label.to_owned(),
    }
}

impl SettingsView {
    /// `PanelAnimationsPreview`: clicking it closes or reopens its panels over the chosen
    /// duration, as the real panels move.
    fn animation_preview(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let open = !self.appearance.preview_closed;
        let run = self.appearance.preview_motion.update(
            open,
            None,
            |this: &mut Self| &mut this.appearance.preview_motion,
            cx,
        );
        let theme = cx.theme().clone();
        let frame = match run {
            None => preview_frame(if open { 1. } else { 0. }, &theme).into_any_element(),
            Some(_) => crate::ui::motion::animate(div(), "preview-motion", run, move |d, open| {
                d.child(preview_frame(open, &theme))
            }),
        };
        div()
            .id("panel-animations-preview")
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| {
                this.appearance.preview_closed = !this.appearance.preview_closed;
                cx.notify();
            }))
            .child(frame)
            .into_any_element()
    }
}

/// `PanelAnimationsPreview` with its panels `open` (0 to 1) of the way out: the sidebar
/// (`w-4`), the right panel (`w-5`) and the terminal strip (`h-2` with its top border).
fn preview_frame(open: f32, theme: &gpui_kit::component::Theme) -> Div {
    let line = |w: f32, alpha: f32| {
        div()
            .h(px(2.))
            .w(relative(w))
            .rounded_full()
            .bg(theme.muted_foreground.opacity(alpha))
    };
    h_flex()
        .h(px(40.))
        .w_full()
        .overflow_hidden()
        .rounded(px(8.))
        .border_1()
        .border_color(theme.border)
        .bg(theme.background)
        .shadow(kit::shadow_xs())
        .p_1()
        .child(
            div()
                .h_full()
                .w(px(16. * open))
                .flex_none()
                .overflow_hidden()
                .rounded(px(6.))
                .bg(theme.sidebar),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .px_1()
                .child(
                    v_flex()
                        .flex_1()
                        .min_h_0()
                        .gap_1()
                        .pt_1()
                        .child(line(1., 0.25))
                        .child(line(0.8, 0.2))
                        .child(line(0.6, 0.15)),
                )
                .child(
                    h_flex()
                        .flex_none()
                        .h(px(8. * open))
                        .overflow_hidden()
                        .px_2()
                        .border_t(px(open))
                        .border_color(theme.border.opacity(0.7))
                        .bg(theme.foreground.opacity(0.05))
                        .child(
                            div()
                                .h(px(1.))
                                .w(relative(0.66))
                                .rounded_full()
                                .bg(theme.muted_foreground.opacity(0.25)),
                        ),
                ),
        )
        .child(
            div()
                .h_full()
                .w(px(20. * open))
                .flex_none()
                .overflow_hidden()
                .rounded(px(6.))
                .bg(theme.muted),
        )
}

/// The card's name and its Duplicate, Edit, Export and Remove buttons.
fn card_footer(index: usize, label: String, actions: CardActions, cx: &App) -> Div {
    let theme = cx.theme().clone();
    let (accent, foreground) = (theme.accent, theme.foreground);
    let button = |id: &str, icon: Icon, tooltip: String, action: Run, danger: bool| {
        div()
            .id(SharedString::from(format!("{id}-theme-{index}")))
            .size(px(24.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(8.))
            .cursor_pointer()
            .text_color(if danger { theme.danger } else { theme.muted_foreground })
            .hover(move |s| {
                let s = s.bg(accent);
                if danger { s } else { s.text_color(foreground) }
            })
            .child(icon.size(px(14.)))
        .tooltip(tip(tooltip))
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            action(window, cx)
        })
    };
    h_flex()
        .px_3()
        .pt_2()
        .pb_3()
        .gap_2()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .tw_sm()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.foreground)
                .child(label),
        )
        .child(
            h_flex()
                .flex_none()
                .gap_1()
                .children(
                    actions
                        .duplicate
                        .map(|a| button("duplicate", lucide(Lucide::Copy), t_jsx("Duplicate theme"), a, false)),
                )
                .children(
                    actions
                        .edit
                        .map(|a| button("edit", lucide(Lucide::PenLine), t_jsx("Edit theme"), a, false)),
                )
                .children(
                    actions
                        .export
                        .map(|a| button("export", Icon::empty().path("icons/upload.svg"), t_jsx("Export theme file"), a, false)),
                )
                .children(actions.remove.map(|(a, collection)| {
                    button(
                        "remove",
                        Icon::empty().path("icons/trash-2.svg"),
                        if collection {
                            t("Remove themes")
                        } else {
                            t("Remove theme")
                        },
                        a,
                        true,
                    )
                })),
        )
}

/// `ThemeLibraryCard` in `ThemeSettings.tsx`: the card's preview circles (picking one sets that
/// appearance's palette), its name and actions.
fn theme_card(
    index: usize,
    card: theme::Card,
    picked: &theme::Picked,
    actions: CardActions,
    cx: &mut App,
) -> Stateful<Div> {
    let theme = cx.theme().clone();
    let extra = theme::extra(cx);
    let active = picked.modes_for(card.id.as_deref());
    let accent = theme.accent;
    let circles: Vec<AnyElement> = card
        .previews
        .iter()
        .map(|(mode, preview)| {
            let mode = *mode;
            let is_picked = active.contains(&mode);
            let id = card.id.clone();
            let dark = mode.is_dark();
            div()
                .id(SharedString::from(format!(
                    "theme-{index}-{}",
                    if dark { "dark" } else { "light" }
                )))
                .relative()
                .size(px(68.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .cursor_pointer()
                .when(is_picked, |d| d.border_2().border_color(theme.ring))
                .child(super::super::theme_swatch::circle(
                    preview, mode, 56., true, cx,
                ))
                .when(is_picked, |d| {
                    d.child(
                        div()
                            .absolute()
                            .right(px(2.))
                            .bottom(px(2.))
                            .size(px(20.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .border_1()
                            .border_color(theme.border.opacity(0.7))
                            .bg(theme.background)
                            .shadow(kit::shadow_xs())
                            .child(
                                lucide(if dark { Lucide::Moon } else { Lucide::Sun })
                                    .size(px(12.))
                                    .text_color(theme.foreground),
                            ),
                    )
                })
                .tooltip(tip(if dark {
                    t("Use for dark mode only")
                } else {
                    t("Use for light mode only")
                }))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    theme::assign_half(mode, id.clone(), cx);
                })
                .into_any_element()
        })
        .collect();
    let tooltip = match card.previews.as_slice() {
        [_, _, ..] => t("Use for both light and dark"),
        [(mode, _)] if mode.is_dark() => t("Use for dark mode only"),
        _ => t("Use for light mode only"),
    };
    let label = card.label.clone();
    v_flex()
        .id(SharedString::from(format!("theme-card-{index}")))
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .rounded(px(12.))
        .border_1()
        .border_color(theme.border.opacity(0.7))
        .bg(extra.card.opacity(0.6))
        .cursor_pointer()
        .hover(move |s| s.bg(accent.opacity(0.1)))
        .tooltip(tip(tooltip))
        .child(
            h_flex()
                .min_h(px(64.))
                .px_3()
                .pt_3()
                .justify_center()
                .gap(px(10.))
                .children(circles),
        )
        .child(card_footer(index, label, actions, cx))
        .on_click(move |_, _, cx| theme::use_card(&card, cx))
}

/// `ThemeWireframe`: a sketch of the app in each pane's colors; two panes split the preview
/// down the middle, as the System tile does.
fn wireframe(panes: [Option<(Appearance, theme::Preview)>; 2], cx: &App) -> Div {
    let theme = cx.theme();
    let split = panes[1].is_some();
    div()
        .relative()
        .w_full()
        .h(px(140.))
        .overflow_hidden()
        .rounded(px(8.))
        .border_1()
        .border_color(theme.border.opacity(0.6))
        .children(panes.into_iter().enumerate().filter_map(|(index, pane)| {
            let (_, colors) = pane?;
            Some(if split {
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .w(relative(0.5))
                    .overflow_hidden()
                    .map(|d| if index == 0 { d.left_0() } else { d.right_0() })
                    .child(
                        wireframe_pane(&colors)
                            .w(relative(2.))
                            .map(|d| if index == 0 { d.left_0() } else { d.right_0() }),
                    )
            } else {
                div()
                    .absolute()
                    .inset_0()
                    .child(wireframe_pane(&colors).w_full().left_0())
            })
        }))
}

fn wireframe_pane(colors: &theme::Preview) -> Div {
    let c = |css: theme::color::Css| css.hsla();
    let (canvas, sidebar, surface, accent_surface, message, action) = (
        c(colors.canvas),
        c(colors.sidebar),
        c(colors.surface),
        c(colors.accent_surface),
        c(colors.message_surface),
        c(colors.message_action),
    );
    let line = hsla(0., 0., 0.5, 0.25);
    let block = |left: f32, top: f32, w: f32, h: f32| {
        div()
            .absolute()
            .left(relative(left))
            .top(relative(top))
            .w(relative(w))
            .h(relative(h))
    };
    let mut dots = Vec::new();
    for (row, color) in [
        (0, Hsla::from(rgb(0x34d399))),
        (1, action),
        (2, Hsla::from(rgb(0xfbbf24))),
    ] {
        dots.push(
            h_flex()
                .absolute()
                .left(relative(0.11))
                .right(relative(0.11))
                .top(relative(0.1 + row as f32 * 0.3))
                .h(relative(0.2))
                .gap_1()
                .child(div().size(px(4.)).rounded_full().bg(color).opacity(0.55))
                .child(div().h(px(3.)).w(relative(0.52)).rounded(px(2.)).bg(line)),
        );
    }
    div()
        .absolute()
        .top_0()
        .bottom_0()
        .bg(canvas)
        .child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left_0()
                .w(relative(0.22))
                .bg(sidebar)
                .border_r_1()
                .border_color(line),
        )
        .child(
            block(0.03, 0.08, 0.16, 0.08)
                .rounded(px(6.))
                .bg(surface)
                .border_1()
                .border_color(line),
        )
        .child(
            block(0.03, 0.22, 0.16, 0.07)
                .rounded(px(6.))
                .bg(accent_surface),
        )
        .child(
            block(0.03, 0.32, 0.16, 0.07)
                .rounded(px(6.))
                .bg(message)
                .opacity(0.7),
        )
        .child(
            block(0.03, 0.42, 0.16, 0.07)
                .rounded(px(6.))
                .bg(message)
                .opacity(0.5),
        )
        .child(
            div()
                .absolute()
                .right(relative(0.28))
                .top(relative(0.11))
                .w(relative(0.24))
                .h(relative(0.09))
                .rounded(px(8.))
                .bg(message),
        )
        .child(block(0.27, 0.28, 0.34, 0.05).rounded(px(2.)).bg(line))
        .child(block(0.27, 0.38, 0.26, 0.05).rounded(px(2.)).bg(line))
        .child(
            h_flex()
                .absolute()
                .bottom(relative(0.08))
                .left(relative(0.26))
                .right(relative(0.06))
                .h(relative(0.15))
                .px_1()
                .justify_between()
                .rounded(px(6.))
                .bg(surface)
                .border_1()
                .border_color(line)
                .child(
                    div()
                        .h(px(5.))
                        .w(relative(0.34))
                        .rounded_full()
                        .bg(line)
                        .opacity(0.7),
                )
                .child(div().size(px(12.)).rounded_full().bg(action)),
        )
        .child(
            div()
                .absolute()
                .right(relative(0.05))
                .top(relative(0.08))
                .w(relative(0.2))
                .h(relative(0.46))
                .rounded(px(8.))
                .bg(surface)
                .border_1()
                .border_color(line)
                .shadow(kit::shadow_xs())
                .children(dots),
        )
}

#[cfg(test)]
mod tests {
    use super::variant_labels;
    use crate::theme::custom::parse_file;
    use serde_json::json;

    #[test]
    fn collection_variants_drop_their_shared_words() {
        let theme = |name: &str| {
            parse_file(&json!({"version": 1, "name": name, "appearance": "dark", "colors": {"canvas": "#000"}}))
                .unwrap()
        };
        let themes = [theme("Catppuccin Mocha"), theme("Catppuccin Latte")];
        assert_eq!(variant_labels(&themes), vec!["Mocha", "Latte"]);
        let same = [theme("Nord"), theme("Nord")];
        assert_eq!(variant_labels(&same), vec!["Nord", "Nord"]);
    }
}
