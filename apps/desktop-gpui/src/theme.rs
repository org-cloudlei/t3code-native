//! The web's theme system (`apps/web/src/themePalette.ts`, `hooks/useTheme.ts`, `index.css`)
//! mapped onto gpui-component's theme: the device's selection resolves to a palette and an
//! appearance, `palette::tokens` derives the semantic colors `index.css` would, and `apply`
//! writes them into gpui-component's slots and `Extra`.

mod builtin;
pub mod color;
pub mod css;
pub mod custom;
pub mod fonts;
pub mod palette;

pub use builtin::StageArt;
pub use palette::{Appearance, Definition, Preview};

use crate::prefs::{Prefs, ThemePreference};
use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::*;
use palette::{Selection, Tokens};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Arc;

/// Colors the web app defines that gpui-component has no slot for.
#[derive(Clone, Copy)]
pub struct Extra {
    pub message_surface: Hsla,
    /// `--message-foreground`: text on a user message.
    pub message_foreground: Hsla,
    pub icon_muted: Hsla,
    /// `--sidebar-icon`: 85% sidebar muted foreground over the sidebar.
    pub sidebar_icon: Hsla,
    pub indigo: Hsla,
    /// `--secondary-label` at `:root` (menus, the timeline, the composer).
    pub secondary_label: Hsla,
    /// `--placeholder`: an empty editor's hint text (`text-placeholder`).
    pub placeholder: Hsla,
    /// `--secondary-label` inside the app sidebar.
    pub sidebar_secondary_label: Hsla,
    /// The app sidebar's rows (`--sidebar-row-hover`, `--sidebar-row-active` for the open thread).
    pub row_hover: Hsla,
    pub row_active: Hsla,
    /// `--sidebar-row-selected`: rows in the sidebar's multi-selection.
    pub row_selected: Hsla,
    pub sidebar_muted: Hsla,
    /// The app sidebar's edge.
    pub sidebar_edge: Hsla,
    /// `:root`'s sidebar hierarchy, which the settings navigation paints.
    pub nav_bg: Hsla,
    pub nav_foreground: Hsla,
    pub nav_muted: Hsla,
    pub nav_row_hover: Hsla,
    pub nav_row_selected: Hsla,
    /// `--card` (gpui-component's popover slot is `--popover`; palettes tell them apart).
    pub card: Hsla,
    pub composer: Hsla,
    pub composer_outline: Hsla,
    pub info_foreground: Hsla,
    pub success_foreground: Hsla,
    /// `--warning`: amber-500 in both modes unless a palette sets it.
    pub warning: Hsla,
    pub warning_foreground: Hsla,
    pub error_foreground: Hsla,
    /// `.chat-markdown-codeblock`'s surface, border and header text.
    pub code_block_bg: Hsla,
    pub code_block_border: Hsla,
    pub code_block_header: Hsla,
    /// `.chat-markdown :not(pre) > code`.
    pub inline_code_bg: Hsla,
    pub inline_code_fg: Hsla,
    /// `--sidebar-stage-fade`.
    pub stage_fade: Hsla,
    /// `--terminal-background`, `--terminal-foreground`, `--terminal-cursor` and
    /// `--terminal-selection-background`.
    pub terminal_background: Hsla,
    pub terminal_foreground: Hsla,
    pub terminal_cursor: Hsla,
    pub terminal_selection: Hsla,
    /// Find in thread's matches: background, text, then the selected match's.
    pub search_match: [Hsla; 4],
}

impl Global for Extra {}

/// What the selection resolved to, for the views that draw theme artwork and the pickers.
pub struct Applied {
    pub appearance: Appearance,
    /// The palette in use (`None` is T3 Code).
    pub palette: Option<Definition>,
    /// The sidebar and send-button artwork, unless the palette hides it.
    pub art: Option<StageArt>,
    /// The palettes the server publishes (`environmentThemes`), parsed.
    pub published: Vec<Definition>,
    published_source: Value,
    /// The device's own themes, which win an id over published ones (`getThemeDefinition`).
    pub custom: Vec<custom::CustomTheme>,
    custom_source: Vec<Value>,
    /// Appearance contrast, as the setting's percent.
    pub contrast: f64,
    /// The palette's custom CSS, as far as it was applied.
    css: Option<String>,
}

impl Global for Applied {}

impl Applied {
    /// What a selection can name besides the built-ins: device themes, then published ones
    /// that no device theme shadows.
    pub fn library(&self) -> Vec<Definition> {
        self.custom
            .iter()
            .map(|theme| theme.definition.clone())
            .chain(
                self.published
                    .iter()
                    .filter(|d| !self.custom.iter().any(|t| t.id() == d.id))
                    .cloned(),
            )
            .collect()
    }

    /// The raw published entry for `id`, for what only the file says (`css`, seeded-only).
    pub fn published_source(&self, id: &str) -> Option<&Value> {
        self.published_source
            .as_array()?
            .iter()
            .find(|theme| theme.get("id").and_then(Value::as_str) == Some(id))
    }

    /// A key that changes whenever the artwork does.
    pub fn art_key(&self) -> ArtKey {
        ArtKey {
            palette: self.palette.as_ref().map(|p| p.id.clone()),
            dark: self.appearance.is_dark(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ArtKey {
    pub palette: Option<String>,
    pub dark: bool,
}

#[allow(dead_code)]
fn standard_art_applied(appearance: Appearance) -> Applied {
    Applied {
        appearance,
        palette: None,
        art: palette::stage_art(None, appearance),
        published: Vec::new(),
        published_source: Value::Null,
        custom: Vec::new(),
        custom_source: Vec::new(),
        contrast: palette::Contrast::DEFAULT,
        css: None,
    }
}

/// Paints `tokens` into gpui-component's theme and `Extra`.
fn apply_tokens(tokens: &Tokens, cx: &mut App) {
    let dark = tokens.dark;
    Theme::change(
        if dark {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        },
        None,
        cx,
    );
    let h = |css: color::Css| css.hsla();
    let sidebar = tokens.app_sidebar;
    let extra = Theme::update(cx, |theme| {
        theme.font_family = "Inter".into();
        theme.mono_font_family = if cfg!(target_os = "macos") {
            "Menlo".into()
        } else {
            "Liberation Mono".into()
        };
        theme.font_size = px(16.);
        theme.radius = px(6.);
        theme.radius_lg = px(8.);
        let c = &mut theme.colors;
        c.background = h(tokens.background);
        c.foreground = h(tokens.foreground);
        c.popover = h(tokens.popover);
        c.popover_foreground = h(tokens.popover_foreground);
        c.primary = h(tokens.primary);
        c.primary_foreground = h(tokens.primary_foreground);
        c.secondary = h(tokens.secondary);
        c.secondary_foreground = h(tokens.secondary_foreground);
        c.muted = h(tokens.muted);
        c.muted_foreground = h(tokens.muted_foreground);
        c.accent = h(tokens.accent);
        c.accent_foreground = h(tokens.accent_foreground);
        c.border = h(tokens.border);
        c.input = h(tokens.input);
        c.danger = h(tokens.error);
        c.sidebar = h(sidebar.bg);
        c.sidebar_foreground = h(sidebar.foreground);
        c.sidebar_border = h(sidebar.border);
        c.sidebar_accent = h(sidebar.row_active);
        c.sidebar_accent_foreground = h(sidebar.foreground);
        // `--app-scrollbar-thumb`: palettes leave the scrollbar alone.
        (c.scrollbar_thumb, c.scrollbar_thumb_hover) = if dark {
            (white().opacity(0.36), white().opacity(0.45))
        } else {
            (rgb(0xd9d9d9).into(), rgb(0xbfbfbf).into())
        };
        c.ring = h(tokens.ring);
        c.caret = c.foreground;
        c.selection = c.primary.opacity(0.25);
        c.link = h(tokens.info_foreground);
        Extra {
            message_surface: h(tokens.message_surface),
            message_foreground: h(tokens.message_foreground),
            icon_muted: h(tokens.icon_muted),
            sidebar_icon: h(tokens.sidebar_icon),
            indigo: h(tokens.indigo),
            secondary_label: h(tokens.secondary_label),
            placeholder: h(tokens.placeholder),
            sidebar_secondary_label: h(tokens.sidebar_secondary_label),
            row_hover: h(sidebar.row_hover),
            row_active: h(sidebar.row_active),
            row_selected: h(sidebar.row_selected),
            sidebar_muted: h(sidebar.muted_foreground),
            sidebar_edge: h(tokens.sidebar_edge),
            nav_bg: h(tokens.nav.bg),
            nav_foreground: h(tokens.nav.foreground),
            nav_muted: h(tokens.nav.muted_foreground),
            nav_row_hover: h(tokens.nav.row_hover),
            nav_row_selected: h(tokens.nav.row_selected),
            card: h(tokens.card),
            composer: h(tokens.composer_glass).opacity(0.8),
            composer_outline: h(tokens.composer_outline),
            info_foreground: h(tokens.info_foreground),
            success_foreground: h(tokens.success_foreground),
            warning: h(tokens.warning),
            warning_foreground: h(tokens.warning_foreground),
            error_foreground: h(tokens.error_foreground),
            code_block_bg: h(tokens.code_block_bg),
            code_block_border: h(tokens.code_block_border),
            code_block_header: h(tokens.code_block_header),
            inline_code_bg: h(tokens.inline_code_bg),
            inline_code_fg: h(tokens.inline_code_fg),
            stage_fade: h(sidebar.stage_fade),
            terminal_background: h(tokens.terminal_background),
            terminal_foreground: h(tokens.terminal_foreground),
            terminal_cursor: h(tokens.terminal_cursor),
            terminal_selection: h(tokens.terminal_selection),
            search_match: tokens.search_match.map(h),
        }
    });
    cx.set_global(extra);
    fonts::paint(cx);
    // A caret that blinks forever repaints the window forever (AGENTS.md: no continuous
    // animations); it blinks while typing and holds steady after five idle seconds. Set on the
    // component theme: every `Theme::update` copies its policy over the base theme's.
    gpui_kit::component::Theme::update(cx, |theme| {
        theme.cursor_blink = gpui_kit::component::input::CursorBlink::blinking(
            std::time::Duration::from_millis(500),
        )
        .with_idle_timeout(std::time::Duration::from_secs(5));
    });
}

/// The stock T3 Code look in `mode`, without reading the device's selection (headless renders).
#[allow(dead_code)]
pub fn apply(mode: ThemeMode, cx: &mut App) {
    let appearance = Appearance::of(mode.is_dark());
    apply_tokens(&palette::tokens(None, appearance), cx);
    cx.set_global(standard_art_applied(appearance));
}

fn selection(prefs: &Prefs) -> Selection<'_> {
    Selection {
        mode: match prefs.theme {
            ThemePreference::System => None,
            ThemePreference::Light => Some(Appearance::Light),
            ThemePreference::Dark => Some(Appearance::Dark),
        },
        theme: prefs.theme_palette.as_deref(),
        light: prefs.theme_halves.light.as_deref(),
        dark: prefs.theme_halves.dark.as_deref(),
    }
}

/// The theme editor's draft (`applyThemeColorPreview`): one appearance's colors, painted over
/// the device's selection until the editor closes.
#[derive(Clone, Default)]
struct EditorPreview(Option<(palette::ThemeColors, Appearance)>);

impl Global for EditorPreview {}

/// The theme editor's custom CSS draft, painted with its colors.
#[derive(Clone, Default)]
struct EditorPreviewCss(Option<String>);

impl Global for EditorPreviewCss {}

/// Paints `preview` live in place of the selection, or restores the selection with `None`.
pub fn set_preview(preview: Option<(palette::ThemeColors, Appearance)>, cx: &mut App) {
    if preview.is_none() {
        cx.set_global(EditorPreviewCss(None));
    }
    cx.set_global(EditorPreview(preview));
    apply_preference(cx);
}

/// The editor's custom CSS draft, applied with its preview colors (`applyThemeColorPreview`).
pub fn set_preview_css(css: Option<String>, cx: &mut App) {
    cx.set_global(EditorPreviewCss(css));
    if cx.try_global::<EditorPreview>().is_some_and(|p| p.0.is_some()) {
        apply_preference(cx);
    }
}

/// The custom CSS a palette carries: a device theme's, else the published one's.
fn palette_css(id: &str, custom: &[custom::CustomTheme], published: &Value) -> Option<String> {
    custom
        .iter()
        .find(|theme| theme.id() == id)
        .map(|theme| theme.css.clone())
        .unwrap_or_else(|| {
            published
                .as_array()?
                .iter()
                .find(|theme| theme.get("id").and_then(Value::as_str) == Some(id))?
                .get("css")?
                .as_str()
                .filter(|css| !css.is_empty() && css.len() <= custom::CSS_MAX_LENGTH)
                .map(str::to_owned)
        })
}

/// Applies the theme the device picked, following the OS when its mode is "System". Repaints
/// only when the resolved palette or appearance changed.
pub fn apply_preference(cx: &mut App) {
    let stores = crate::state::Stores::get(cx);
    let source = stores
        .config
        .read(cx)
        .config
        .raw
        .get("environmentThemes")
        .cloned()
        .unwrap_or(Value::Null);
    let previous = cx.try_global::<Applied>();
    let published = match previous {
        Some(applied) if applied.published_source == source => applied.published.clone(),
        _ => palette::published_definitions(&source),
    };
    let system_dark = mode_for(cx.window_appearance()).is_dark();
    let prefs = &stores.prefs.read(cx).prefs;
    let custom_source = prefs.custom_themes.clone();
    let custom = match previous {
        Some(applied) if applied.custom_source == custom_source => applied.custom.clone(),
        _ => custom::parse_library(&custom_source),
    };
    let preview = cx.try_global::<EditorPreview>().and_then(|p| p.0);
    let (appearance, definition) = match preview {
        Some((colors, appearance)) => (
            appearance,
            Some(Definition {
                id: "__preview".into(),
                label: String::new(),
                appearance,
                colors,
                variant: None,
                sidebar_artwork: false,
            }),
        ),
        None => {
            let library: Vec<Definition> = custom
                .iter()
                .map(|t| t.definition.clone())
                .chain(
                    published
                        .iter()
                        .filter(|d| !custom.iter().any(|t| t.id() == d.id))
                        .cloned(),
                )
                .collect();
            let (appearance, definition) =
                palette::resolve(&selection(prefs), system_dark, &library);
            (appearance, definition.cloned())
        }
    };
    let contrast = prefs
        .client
        .get("appearanceContrast")
        .and_then(Value::as_f64)
        .unwrap_or(palette::Contrast::DEFAULT);
    let css = match preview {
        Some(_) => cx.try_global::<EditorPreviewCss>().and_then(|css| css.0.clone()),
        None => definition
            .as_ref()
            .and_then(|d| palette_css(&d.id, &custom, &source)),
    };
    let unchanged = cx.try_global::<Applied>().is_some_and(|applied| {
        applied.appearance == appearance
            && applied.palette == definition
            && applied.published == published
            && applied.custom == custom
            && applied.contrast == contrast
            && applied.css == css
    });
    if unchanged {
        return;
    }
    let sheet = css
        .as_deref()
        .map(|css| css::Sheet::parse(css, appearance.is_dark()))
        .unwrap_or_default();
    // `--app-theme-*` roles feed the tokens, so they apply first and the tokens follow.
    let painted = definition.clone().map(|mut definition| {
        if definition.appearance == appearance {
            css::apply_roles(&sheet, &mut definition.colors);
        } else if let Some(variant) = definition.variant.as_mut() {
            css::apply_roles(&sheet, variant);
        }
        definition
    });
    let mut tokens = palette::tokens(painted.as_ref(), appearance);
    css::apply_tokens(&sheet, definition.is_some(), &mut tokens);
    let id = definition.as_ref().map(|d| d.id.as_str());
    apply_tokens(
        &palette::contrasted(tokens, id, palette::Contrast::new(contrast)),
        cx,
    );
    let art = palette::stage_art(definition.as_ref(), appearance);
    cx.set_global(Applied {
        appearance,
        palette: definition,
        art,
        published,
        published_source: source,
        custom,
        custom_source,
        contrast,
        css,
    });
    cx.refresh_windows();
}

/// Applies the device's theme and repaints it when the server publishes palettes.
pub fn init(cx: &mut App) {
    apply_preference(cx);
    fonts::refresh(cx);
    refresh_interface(cx);
    let stores = crate::state::Stores::get(cx);
    cx.observe(&stores.config, |_, cx| apply_preference(cx))
        .detach();
    // Typography and device themes live in the preferences.
    cx.observe(&stores.prefs, |_, cx| {
        apply_preference(cx);
        fonts::refresh(cx);
        refresh_interface(cx);
    })
    .detach();
}

/// The Appearance settings that views read while they draw, beyond the theme and fonts.
const INTERFACE_KEYS: [&str; 7] = [
    "glassOpacity",
    "chatWidth",
    "htmlPreviewWidth",
    "effortDisplay",
    "mathRenderingEnabled",
    "persistComposerContextStrip",
    "panelAnimationDurationMs",
];

#[derive(Default, PartialEq)]
struct Interface(Vec<Option<Value>>);

impl Global for Interface {}

/// Redraws every view, cached ones too, when an Appearance setting they read changed.
fn refresh_interface(cx: &mut App) {
    let stores = crate::state::Stores::get(cx);
    let prefs = &stores.prefs.read(cx).prefs;
    crate::ui::markdown::math::set_enabled(
        crate::ui::settings::client_value(prefs, "mathRenderingEnabled") == Value::Bool(true),
    );
    let now = Interface(
        INTERFACE_KEYS
            .iter()
            .map(|key| prefs.client.get(*key).cloned())
            .collect(),
    );
    if cx.try_global::<Interface>() == Some(&now) {
        return;
    }
    let first = !cx.has_global::<Interface>();
    cx.set_global(now);
    if !first {
        cx.refresh_windows();
    }
}

pub fn mode_for(appearance: WindowAppearance) -> ThemeMode {
    match appearance {
        WindowAppearance::Dark | WindowAppearance::VibrantDark => ThemeMode::Dark,
        _ => ThemeMode::Light,
    }
}

pub fn extra(cx: &App) -> Extra {
    *cx.global::<Extra>()
}

pub fn applied(cx: &App) -> &Applied {
    cx.global::<Applied>()
}

/// `text-foreground/[calc(90%+var(--appearance-contrast-boost)/10)]`: the alpha chat markdown
/// draws its foreground at.
pub fn markdown_alpha(cx: &App) -> f32 {
    let contrast = cx
        .try_global::<Applied>()
        .map_or(palette::Contrast::DEFAULT, |applied| applied.contrast);
    (0.9 + palette::Contrast::new(contrast).boost() / 10.) as f32
}

// --- The pickers (`ThemeSettings.tsx`, `CommandPaletteThemeItems.tsx`) ---

/// `ThemeCardDefinition`: `id` is `None` for the stock T3 Code card.
#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    pub id: Option<String>,
    pub label: String,
    pub previews: Vec<(Appearance, Preview)>,
    /// A device theme, which Appearance shows with its edit, export and remove actions.
    pub custom: bool,
}

impl Card {
    fn standard() -> Self {
        Self {
            id: None,
            label: "T3 Code".into(),
            previews: [Appearance::Light, Appearance::Dark]
                .into_iter()
                .map(|mode| (mode, palette::standard_preview(mode)))
                .collect(),
            custom: false,
        }
    }

    pub fn of(definition: &Definition) -> Self {
        Self {
            id: Some(definition.id.clone()),
            label: definition.label.clone(),
            previews: definition
                .modes()
                .into_iter()
                .map(|mode| {
                    let colors = definition.colors_for(mode).unwrap_or(&definition.colors);
                    (mode, palette::preview(colors))
                })
                .collect(),
            custom: false,
        }
    }

    /// `previewColorsOf`, falling back to the card's first preview.
    pub fn preview(&self, mode: Appearance) -> &Preview {
        self.previews
            .iter()
            .find(|(m, _)| *m == mode)
            .or(self.previews.first())
            .map(|(_, p)| p)
            .expect("a card has a preview")
    }
}

fn library(cx: &App) -> Vec<Definition> {
    cx.try_global::<Applied>()
        .map(Applied::library)
        .unwrap_or_default()
}

/// The cards in the web's order: T3 Code, the built-ins, the server's palettes no device theme
/// shadows, then the device's themes.
pub fn cards(cx: &App) -> Vec<Card> {
    let Some(applied) = cx.try_global::<Applied>() else {
        return std::iter::once(Card::standard())
            .chain(palette::builtin_definitions().iter().map(Card::of))
            .collect();
    };
    let shadowed = |d: &&Definition| !applied.custom.iter().any(|t| t.id() == d.id);
    std::iter::once(Card::standard())
        .chain(
            palette::builtin_definitions()
                .iter()
                .chain(applied.published.iter().filter(shadowed))
                .map(Card::of),
        )
        .chain(applied.custom.iter().map(|theme| Card {
            custom: true,
            ..Card::of(&theme.definition)
        }))
        .collect()
}

/// The card `id` names (`cardDefById`), or T3 Code.
pub fn card(id: Option<&str>, cx: &App) -> Card {
    let library = library(cx);
    id.and_then(|id| palette::find(&library, id))
        .map(Card::of)
        .unwrap_or_else(Card::standard)
}

/// The device's choice as the pickers read it.
pub struct Picked {
    pub mode: ThemePreference,
    /// `getThemeDefinition(theme)?.id`: the whole-theme palette when it resolves.
    pub base: Option<String>,
    /// Which card owns each appearance (`themeHalves[mode] ?? base`).
    pub light: Option<String>,
    pub dark: Option<String>,
    /// The appearance painted now.
    pub appearance: Appearance,
}

impl Picked {
    pub fn owner(&self, mode: Appearance) -> Option<&str> {
        match mode {
            Appearance::Light => self.light.as_deref(),
            Appearance::Dark => self.dark.as_deref(),
        }
    }

    /// `pickedModesFor`.
    pub fn modes_for(&self, id: Option<&str>) -> Vec<Appearance> {
        [Appearance::Light, Appearance::Dark]
            .into_iter()
            .filter(|mode| self.owner(*mode) == id)
            .collect()
    }
}

pub fn picked(cx: &App) -> Picked {
    let prefs = &crate::state::Stores::get(cx).prefs.read(cx).prefs;
    let library = library(cx);
    let published = library.as_slice();
    let resolves = |id: Option<&str>| {
        id.and_then(|id| palette::find(published, id))
            .map(|definition| definition.id.clone())
    };
    let base = resolves(prefs.theme_palette.as_deref());
    // `parseThemeHalves` keeps a half only when its palette paints that appearance.
    let half = |id: Option<&str>, mode: Appearance| {
        id.and_then(|id| palette::find(published, id))
            .filter(|definition| definition.colors_for(mode).is_some())
            .map(|definition| definition.id.clone())
    };
    let light = half(prefs.theme_halves.light.as_deref(), Appearance::Light);
    let dark = half(prefs.theme_halves.dark.as_deref(), Appearance::Dark);
    Picked {
        mode: prefs.theme.clone(),
        light: light.or_else(|| base.clone()),
        dark: dark.or_else(|| base.clone()),
        base,
        appearance: cx
            .try_global::<Applied>()
            .map_or(Appearance::Light, |a| a.appearance),
    }
}

fn update_prefs(cx: &mut App, f: impl FnOnce(&mut Prefs)) {
    let stores = crate::state::Stores::get(cx);
    stores.prefs.update(cx, |store, cx| store.update(f, cx));
    apply_preference(cx);
}

/// `setTheme`: one palette (`None` is T3 Code) for both appearances; it replaces any mix.
pub fn set_theme(id: Option<String>, cx: &mut App) {
    update_prefs(cx, |prefs| {
        prefs.theme_palette = id;
        prefs.theme_halves = Default::default();
    });
}

/// `setAppearanceMode`.
pub fn set_mode(mode: ThemePreference, cx: &mut App) {
    update_prefs(cx, |prefs| prefs.theme = mode);
}

/// `setThemeHalf`: the palette for one appearance only (`None` removes it).
pub fn set_half(mode: Appearance, id: Option<String>, cx: &mut App) {
    update_prefs(cx, |prefs| *prefs.theme_halves.slot(mode.is_dark()) = id);
}

/// `ThemeLibrary.assignHalf`: a card's circle picks it for that appearance. Picking T3 Code's
/// half while a palette is the whole theme keeps the palette on the other appearance.
pub fn assign_half(mode: Appearance, card: Option<String>, cx: &mut App) {
    let picked = picked(cx);
    if card.is_none()
        && let Some(base) = picked.base.clone()
    {
        let raw_other = crate::state::Stores::get(cx)
            .prefs
            .read(cx)
            .prefs
            .theme_halves
            .clone();
        let other = mode.other();
        let other_owner = match other {
            Appearance::Light => raw_other.light,
            Appearance::Dark => raw_other.dark,
        }
        .unwrap_or(base);
        update_prefs(cx, |prefs| {
            prefs.theme_palette = None;
            prefs.theme_halves = Default::default();
            *prefs.theme_halves.slot(other.is_dark()) = Some(other_owner);
        });
        return;
    }
    set_half(mode, card, cx);
}

/// A card's "use" (clicking the card or a palette row): the whole theme, or the one
/// appearance a single-appearance palette has.
pub fn use_card(card: &Card, cx: &mut App) {
    match (&card.id, card.previews.as_slice()) {
        (Some(id), [(mode, _)]) => assign_half(*mode, Some(id.clone()), cx),
        (id, _) => set_theme(id.clone(), cx),
    }
}

// --- `ThemePreviewCircle` ---

/// `THEME_PREVIEW_RENDER_SPECS`: where the accent and action glows sit and how they fade.
struct PreviewSpec {
    accent_center: (f32, f32),
    accent_middle: (f32, f32),
    accent_end: f32,
    action_center: (f32, f32),
    action_start: f32,
    action_end: f32,
}

fn preview_spec(mode: Appearance) -> PreviewSpec {
    match mode {
        Appearance::Light => PreviewSpec {
            accent_center: (0.72, 0.22),
            accent_middle: (0.28, 0.72),
            accent_end: 0.58,
            action_center: (0.18, 0.82),
            action_start: 0.45,
            action_end: 0.55,
        },
        Appearance::Dark => PreviewSpec {
            accent_center: (0.28, 0.78),
            accent_middle: (0.28, 0.62),
            accent_end: 0.58,
            action_center: (0.82, 0.18),
            action_start: 0.45,
            action_end: 0.55,
        },
    }
}

/// The circle's padding box: the base mix under two radial glows (`circle at x y`, sized to
/// the farthest corner), blurred 3px and scaled 1.1, over the 1px inset edge. The caller clips it
/// round.
fn preview_svg(preview: &Preview, mode: Appearance, size: f32) -> String {
    let spec = preview_spec(mode);
    let half = size / 2.;
    let radius = |(x, y): (f32, f32)| {
        let (cx, cy) = (x * size, y * size);
        [(0., 0.), (size, 0.), (0., size), (size, size)]
            .iter()
            .map(|(corner_x, corner_y): &(f32, f32)| (corner_x - cx).hypot(corner_y - cy))
            .fold(0f32, f32::max)
    };
    let gradient = |id: &str, center: (f32, f32), color: &str, stops: &[(f32, f32)]| {
        let mut out = format!(
            r#"<radialGradient id="{id}" gradientUnits="userSpaceOnUse" cx="{}" cy="{}" r="{}">"#,
            center.0 * size,
            center.1 * size,
            radius(center)
        );
        for (offset, opacity) in stops {
            out.push_str(&format!(
                r#"<stop offset="{offset}" stop-color="{color}" stop-opacity="{opacity}"/>"#
            ));
        }
        out.push_str("</radialGradient>");
        out
    };
    let accent = preview.accent.hex();
    let action = preview.message_action.hex();
    let base = palette::preview_base(preview, mode).hex();
    let edge = if mode.is_dark() {
        r##"stroke="#ffffff" stroke-opacity="0.14""##
    } else {
        r##"stroke="#000000" stroke-opacity="0.1""##
    };
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{w}" viewBox="0 0 {size} {size}"><defs>{a}{m}<clipPath id="c"><circle cx="{half}" cy="{half}" r="{half}"/></clipPath><filter id="b" x="-50%" y="-50%" width="200%" height="200%"><feGaussianBlur stdDeviation="3"/></filter></defs><circle cx="{half}" cy="{half}" r="{r}" fill="none" stroke-width="1" {edge}/><g transform="translate({half} {half}) scale(1.1) translate(-{half} -{half})"><g filter="url(#b)"><g clip-path="url(#c)"><rect width="{size}" height="{size}" fill="{base}"/><rect width="{size}" height="{size}" fill="url(#m)"/><rect width="{size}" height="{size}" fill="url(#a)"/></g></g></g></svg>"#,
        w = size,
        r = half - 0.5,
        a = gradient(
            "a",
            spec.accent_center,
            &accent,
            &[
                (0., 1.),
                (spec.accent_middle.0, spec.accent_middle.1),
                (spec.accent_end, 0.)
            ]
        ),
        m = gradient(
            "m",
            spec.action_center,
            &action,
            &[(0., spec.action_start), (spec.action_end, 0.)]
        ),
    )
}

#[derive(Default)]
struct PreviewImages(HashMap<String, Arc<Image>>);

impl Global for PreviewImages {}

/// The rendered circle for a preview, built once per distinct preview, mode and size.
pub fn preview_image(preview: &Preview, mode: Appearance, size: f32, cx: &mut App) -> Arc<Image> {
    let svg = preview_svg(preview, mode, size);
    let images = cx.default_global::<PreviewImages>();
    images
        .0
        .entry(svg)
        .or_insert_with_key(|svg| {
            Arc::new(Image::from_bytes(
                ImageFormat::Svg,
                svg.clone().into_bytes(),
            ))
        })
        .clone()
}

#[cfg(test)]
mod tests;
