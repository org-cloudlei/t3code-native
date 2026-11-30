//! The palette engine (`apps/web/src/themePalette.ts`): theme definitions, the published-theme
//! generator, how a selection resolves to one palette and appearance, and the semantic tokens
//! `index.css` paints from it, for the stock T3 Code look and for `html[data-theme-id]`.

use super::builtin::{self, BUILT_IN, Palette};
use super::color::{
    self, Color, Css, Oklch, Rgb, is_dark, mix_oklab, mix_rgb, mix_srgb, oklch_color, oklch_to_rgb,
    readable_foreground, readable_text, rgb_color, rgb_to_oklch, solve_lightness,
    standard_muted_text,
};
use serde_json::Value;

macro_rules! roles {
    ($($field:ident => $name:literal,)*) => {
        pub const ROLE_COUNT: usize = [$($name),*].len();
        /// `THEME_COLOR_ROLES`, in order.
        pub const ROLE_NAMES: [&str; ROLE_COUNT] = [$($name),*];

        /// `ThemeColors`: one color per `THEME_COLOR_ROLES` role.
        #[derive(Clone, Copy, Debug, PartialEq)]
        pub struct ThemeColors {
            $(pub $field: Color,)*
        }

        impl ThemeColors {
            fn from_array(colors: [Color; ROLE_COUNT]) -> Self {
                let [$($field),*] = colors;
                Self { $($field),* }
            }

            /// Every role in `THEME_COLOR_ROLES` order.
            #[cfg(test)]
            pub fn roles(&self) -> [Color; ROLE_COUNT] {
                [$(self.$field),*]
            }

            pub fn role_mut(&mut self, name: &str) -> Option<&mut Color> {
                match name {
                    $($name => Some(&mut self.$field),)*
                    _ => None,
                }
            }

            pub fn role(&self, name: &str) -> Option<Color> {
                match name {
                    $($name => Some(self.$field),)*
                    _ => None,
                }
            }
        }
    };
}

roles! {
    canvas => "canvas",
    chrome => "chrome",
    toolbar => "toolbar",
    toolbar_foreground => "toolbarForeground",
    toolbar_border => "toolbarBorder",
    toolbar_control => "toolbarControl",
    toolbar_control_foreground => "toolbarControlForeground",
    toolbar_control_hover => "toolbarControlHover",
    surface => "surface",
    surface_raised => "surfaceRaised",
    surface_overlay => "surfaceOverlay",
    text => "text",
    text_muted => "textMuted",
    border => "border",
    input => "input",
    focus => "focus",
    accent => "accent",
    accent_foreground => "accentForeground",
    secondary => "secondary",
    secondary_foreground => "secondaryForeground",
    muted => "muted",
    muted_foreground => "mutedForeground",
    placeholder => "placeholder",
    secondary_label => "secondaryLabel",
    icon_muted => "iconMuted",
    error => "error",
    error_foreground => "errorForeground",
    error_surface => "errorSurface",
    warning => "warning",
    warning_foreground => "warningForeground",
    warning_surface => "warningSurface",
    update => "update",
    update_foreground => "updateForeground",
    update_surface => "updateSurface",
    accent_surface => "accentSurface",
    accent_surface_foreground => "accentSurfaceForeground",
    message_surface => "messageSurface",
    message_foreground => "messageForeground",
    message_action => "messageAction",
    message_action_foreground => "messageActionForeground",
    message_action_hover => "messageActionHover",
    code_background => "codeBackground",
    code_foreground => "codeForeground",
    search_match_background => "searchMatchBackground",
    search_match_foreground => "searchMatchForeground",
    search_match_active_background => "searchMatchActiveBackground",
    search_match_active_foreground => "searchMatchActiveForeground",
    sidebar => "sidebar",
    sidebar_foreground => "sidebarForeground",
    sidebar_muted_foreground => "sidebarMutedForeground",
    sidebar_control_surface => "sidebarControlSurface",
    sidebar_row_hover => "sidebarRowHover",
    sidebar_row_active => "sidebarRowActive",
    sidebar_row_selected => "sidebarRowSelected",
    sidebar_border => "sidebarBorder",
    terminal_background => "terminalBackground",
    terminal_foreground => "terminalForeground",
    terminal_cursor => "terminalCursor",
    terminal_selection => "terminalSelection",
    terminal_scrollbar => "terminalScrollbar",
    terminal_scrollbar_hover => "terminalScrollbarHover",
}

fn decode(palette: &Palette) -> ThemeColors {
    ThemeColors::from_array(palette.map(|value| {
        let mut parts = value
            .split_whitespace()
            .map(|v| v.parse::<f64>().unwrap_or(0.));
        let mut next = || parts.next().unwrap_or(0.);
        Color::opaque(Oklch::new(next(), next(), next()))
    }))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Appearance {
    Light,
    Dark,
}

impl Appearance {
    pub fn is_dark(self) -> bool {
        self == Appearance::Dark
    }

    pub fn of(dark: bool) -> Self {
        if dark { Self::Dark } else { Self::Light }
    }

    pub fn other(self) -> Self {
        Self::of(!self.is_dark())
    }

    fn parse(value: &str) -> Option<Self> {
        match value {
            "light" => Some(Self::Light),
            "dark" => Some(Self::Dark),
            _ => None,
        }
    }
}

/// `ThemeDefinition`: a base appearance's colors and, optionally, the other appearance's.
#[derive(Clone, Debug, PartialEq)]
pub struct Definition {
    pub id: String,
    pub label: String,
    pub appearance: Appearance,
    pub colors: ThemeColors,
    pub variant: Option<ThemeColors>,
    pub sidebar_artwork: bool,
}

impl Definition {
    /// `getThemeColorsForMode`.
    pub fn colors_for(&self, mode: Appearance) -> Option<&ThemeColors> {
        if mode == self.appearance {
            Some(&self.colors)
        } else {
            self.variant.as_ref()
        }
    }

    /// `getThemeModes`: light first.
    pub fn modes(&self) -> Vec<Appearance> {
        [Appearance::Light, Appearance::Dark]
            .into_iter()
            .filter(|mode| self.colors_for(*mode).is_some())
            .collect()
    }

    /// `singleAppearanceOf`.
    #[cfg(test)]
    pub fn single_appearance(&self) -> Option<Appearance> {
        let modes = self.modes();
        (modes.len() == 1).then(|| modes[0])
    }
}

fn builtins() -> &'static [Definition] {
    static BUILTINS: std::sync::OnceLock<Vec<Definition>> = std::sync::OnceLock::new();
    BUILTINS.get_or_init(|| {
        BUILT_IN
            .iter()
            .map(|(id, label, light, dark)| Definition {
                id: (*id).to_owned(),
                label: (*label).to_owned(),
                appearance: Appearance::Light,
                colors: decode(light),
                variant: Some(decode(dark)),
                sidebar_artwork: true,
            })
            .collect()
    })
}

/// `BUILT_IN_THEMES`.
pub fn builtin_definitions() -> &'static [Definition] {
    builtins()
}

/// `RESERVED_THEME_IDS`: appearance keywords, built-ins and legacy aliases.
pub fn is_reserved(id: &str) -> bool {
    matches!(
        id,
        "system"
            | "light"
            | "dark"
            | "t3-chat-dark"
            | "t3-grove"
            | "t3-ocean"
            | "t3-ember"
            | "t3-iris"
    ) || BUILT_IN.iter().any(|(builtin, ..)| *builtin == id)
}

/// `normalizeThemeId`: legacy ids of the built-ins.
pub fn normalize_id(id: &str) -> &str {
    match id {
        "t3-chat-dark" => "t3-chat",
        "t3-grove" => "grove",
        "t3-ocean" => "ocean",
        "t3-ember" => "ember",
        "t3-iris" => "iris",
        other => other,
    }
}

/// `getDefaultThemeColors`: the T3 Chat palette fills roles a theme file leaves out.
pub fn default_colors(appearance: Appearance) -> ThemeColors {
    let t3_chat = &builtins()[0];
    match appearance {
        Appearance::Light => t3_chat.colors,
        Appearance::Dark => t3_chat.variant.expect("T3 Chat has a dark variant"),
    }
}

/// `parseThemeRgbColor`.
fn parse_rgb(value: &str, fallback: Rgb) -> Rgb {
    color::parse(value).map_or(fallback, |c| oklch_to_rgb(c.oklch, true))
}

/// `standardStatusColors`: error and warning on a palette's canvas.
fn status_colors(canvas: Rgb) -> [(&'static str, Color); 6] {
    let dark = is_dark(canvas);
    let (error, error_foreground, warning, warning_foreground) = if dark {
        ("#fb414a", "#ff6467", "#fe9a00", "#ffb900")
    } else {
        ("#fb2c36", "#c10007", "#fe9a00", "#bb4d00")
    };
    let surface_of = |value: &str| {
        mix_rgb(
            canvas,
            parse_rgb(value, canvas),
            if dark { 0.16 } else { 0.08 },
        )
    };
    let readable_on = |foreground: &str, surface: Rgb| {
        let base = rgb_to_oklch(parse_rgb(foreground, canvas));
        oklch_color(solve_lightness(base, &[surface], 4.6, dark))
    };
    let error_surface = surface_of(error);
    let warning_surface = surface_of(warning);
    let canonical = |v: &str| color::canonical(v).expect("standard status colors parse");
    [
        ("error", canonical(error)),
        (
            "errorForeground",
            readable_on(error_foreground, error_surface),
        ),
        ("errorSurface", rgb_color(error_surface)),
        ("warning", canonical(warning)),
        (
            "warningForeground",
            readable_on(warning_foreground, warning_surface),
        ),
        ("warningSurface", rgb_color(warning_surface)),
    ]
}

/// `createVividThemeColors`: a whole palette from a canvas and an accent.
pub fn vivid_colors(appearance: Appearance, canvas_value: &str, accent_value: &str) -> ThemeColors {
    let mut colors = default_colors(appearance);
    let canvas_rgb = parse_rgb(
        canvas_value,
        if appearance.is_dark() {
            Rgb {
                r: 24.,
                g: 15.,
                b: 27.,
            }
        } else {
            Rgb {
                r: 250.,
                g: 245.,
                b: 250.,
            }
        },
    );
    let accent_rgb = parse_rgb(
        accent_value,
        Rgb {
            r: 168.,
            g: 67.,
            b: 112.,
        },
    );
    let canvas = rgb_to_oklch(canvas_rgb);
    let accent = rgb_to_oklch(accent_rgb);
    let dark = is_dark(canvas_rgb);
    let hue = if accent.c < 0.02 { canvas.h } else { accent.h };
    let tint = (accent.c * 0.22).clamp(0.008, 0.045);
    let step = if dark { 1. } else { -1. };
    let pick = |dark_value: f64, light_value: f64| if dark { dark_value } else { light_value };
    let surface_at = |delta: f64, chroma: f64| Oklch {
        l: (canvas.l + step * delta).clamp(0.05, 0.98),
        c: chroma,
        h: hue,
    };
    let text_base = Oklch {
        l: pick(0.95, 0.2),
        c: (accent.c * 0.25).min(0.035),
        h: hue,
    };
    let text = solve_lightness(text_base, &[canvas_rgb], 7., dark);
    let text_rgb = oklch_to_rgb(text, true);
    let text_muted_rgb = standard_muted_text(canvas_rgb, text_rgb);
    let action = Oklch {
        l: (accent.l + pick(0.06, -0.02)).clamp(0.35, 0.85),
        c: (accent.c * 0.9).max(0.06),
        h: (hue + 50.) % 360.,
    };
    let action_rgb = oklch_to_rgb(action, true);
    let action_foreground = readable_foreground(action_rgb);
    let accent_foreground = readable_foreground(accent_rgb);

    let sidebar = surface_at(0.045, tint * 1.4);
    let sidebar_rgb = oklch_to_rgb(sidebar, true);
    let surface_raised = surface_at(0.05, tint);
    let secondary = surface_at(pick(0.1, 0.06), (accent.c * 0.5).min(0.09));
    let muted = surface_at(pick(0.06, 0.04), (accent.c * 0.35).min(0.06));
    let accent_surface = surface_at(pick(0.13, 0.08), (accent.c * 0.55).min(0.11));
    let message_surface = surface_at(pick(0.16, 0.1), (accent.c * 0.6).min(0.13));
    let update_surface = surface_at(pick(0.14, 0.09), (accent.c * 0.55).min(0.12));
    let foreground_on =
        |surface: Rgb| oklch_color(solve_lightness(text_base, &[surface], 4.6, dark));
    let search_match = oklch_to_rgb(surface_at(0.22, accent.c.min(0.12)), true);
    let search_match_active = oklch_to_rgb(surface_at(0.4, accent.c.min(0.18)), true);
    let action_hover = Oklch {
        l: action.l + pick(0.06, -0.06),
        ..action
    };
    let c = oklch_color;
    let rgb = rgb_color;
    let derived = [
        ("canvas", rgb(canvas_rgb)),
        ("chrome", rgb(canvas_rgb)),
        ("toolbar", rgb(canvas_rgb)),
        ("toolbarForeground", rgb(text_rgb)),
        (
            "toolbarBorder",
            c(surface_at(pick(0.14, 0.1), (accent.c * 0.4).min(0.08))),
        ),
        (
            "toolbarControl",
            c(surface_at(pick(0.09, 0.05), tint * 1.3)),
        ),
        ("toolbarControlForeground", rgb(text_rgb)),
        (
            "toolbarControlHover",
            c(surface_at(pick(0.14, 0.09), tint * 1.6)),
        ),
        ("surface", c(surface_at(0.015, tint))),
        ("surfaceRaised", c(surface_raised)),
        ("surfaceOverlay", c(surface_at(0.075, tint))),
        ("text", rgb(text_rgb)),
        ("textMuted", rgb(text_muted_rgb)),
        (
            "border",
            c(surface_at(pick(0.16, 0.12), (accent.c * 0.35).min(0.07))),
        ),
        (
            "input",
            c(surface_at(pick(0.21, 0.16), (accent.c * 0.4).min(0.08))),
        ),
        ("focus", rgb(accent_rgb)),
        ("accent", rgb(accent_rgb)),
        ("accentForeground", rgb(accent_foreground)),
        ("secondary", c(secondary)),
        (
            "secondaryForeground",
            foreground_on(oklch_to_rgb(secondary, true)),
        ),
        ("muted", c(muted)),
        (
            "mutedForeground",
            rgb(readable_text(oklch_to_rgb(muted, true), text_rgb, 1., 4.6)),
        ),
        (
            "placeholder",
            rgb(readable_text(
                oklch_to_rgb(surface_raised, true),
                text_rgb,
                1.,
                4.6,
            )),
        ),
        ("secondaryLabel", rgb(text_muted_rgb)),
        ("iconMuted", rgb(text_muted_rgb)),
        ("update", rgb(accent_rgb)),
        (
            "updateForeground",
            foreground_on(oklch_to_rgb(update_surface, true)),
        ),
        ("updateSurface", c(update_surface)),
        ("accentSurface", c(accent_surface)),
        (
            "accentSurfaceForeground",
            foreground_on(oklch_to_rgb(accent_surface, true)),
        ),
        ("messageSurface", c(message_surface)),
        (
            "messageForeground",
            foreground_on(oklch_to_rgb(message_surface, true)),
        ),
        ("messageAction", rgb(action_rgb)),
        ("messageActionForeground", rgb(action_foreground)),
        ("messageActionHover", c(action_hover)),
        ("codeBackground", c(surface_at(0.035, tint * 0.8))),
        ("codeForeground", rgb(text_rgb)),
        ("searchMatchBackground", rgb(search_match)),
        (
            "searchMatchForeground",
            rgb(readable_foreground(search_match)),
        ),
        ("searchMatchActiveBackground", rgb(search_match_active)),
        (
            "searchMatchActiveForeground",
            rgb(readable_foreground(search_match_active)),
        ),
        ("sidebar", c(sidebar)),
        ("sidebarForeground", foreground_on(sidebar_rgb)),
        (
            "sidebarMutedForeground",
            rgb(standard_muted_text(sidebar_rgb, text_rgb)),
        ),
        (
            "sidebarControlSurface",
            c(surface_at(pick(0.1, 0.07), tint * 1.5)),
        ),
        (
            "sidebarRowHover",
            c(surface_at(pick(0.08, 0.06), (accent.c * 0.45).min(0.08))),
        ),
        (
            "sidebarRowActive",
            c(surface_at(pick(0.12, 0.09), (accent.c * 0.55).min(0.1))),
        ),
        (
            "sidebarRowSelected",
            c(surface_at(pick(0.14, 0.1), (accent.c * 0.6).min(0.11))),
        ),
        (
            "sidebarBorder",
            c(surface_at(pick(0.17, 0.12), (accent.c * 0.4).min(0.08))),
        ),
        ("terminalBackground", rgb(canvas_rgb)),
        ("terminalForeground", rgb(text_rgb)),
        ("terminalCursor", rgb(accent_rgb)),
        (
            "terminalSelection",
            c(surface_at(pick(0.18, 0.12), (accent.c * 0.55).min(0.12))),
        ),
        ("terminalScrollbar", c(surface_at(pick(0.22, 0.16), tint))),
        (
            "terminalScrollbarHover",
            c(surface_at(pick(0.3, 0.22), tint)),
        ),
    ];
    for (name, value) in status_colors(canvas_rgb).into_iter().chain(derived) {
        if let Some(slot) = colors.role_mut(name) {
            *slot = value;
        }
    }
    colors
}

/// `lenientThemeColorOverrides` applied over `base`.
fn with_overrides(mut base: ThemeColors, overrides: Option<&Value>) -> (ThemeColors, usize) {
    let mut applied = 0;
    if let Some(map) = overrides.and_then(Value::as_object) {
        for (role, value) in map {
            let parsed = value.as_str().and_then(color::canonical);
            if let (Some(slot), Some(color)) = (base.role_mut(role), parsed) {
                *slot = color;
                applied += 1;
            }
        }
    }
    (base, applied)
}

/// `publishedThemeDefinitions`: the palettes a server publishes (`environmentThemes`) that this
/// client can render. Reserved ids are dropped so a published file cannot capture a built-in.
pub fn published_definitions(themes: &Value) -> Vec<Definition> {
    let Some(themes) = themes.as_array() else {
        return Vec::new();
    };
    let mut out: Vec<Definition> = Vec::new();
    for theme in themes {
        let text = |key: &str| theme.get(key).and_then(Value::as_str);
        let (Some(id), Some(name), Some(appearance)) = (
            text("id"),
            text("name"),
            text("appearance").and_then(Appearance::parse),
        ) else {
            continue;
        };
        if is_reserved(id) || out.iter().any(|d| d.id == id) {
            continue;
        }
        let seeds = text("canvas").zip(text("accent"));
        let colors_of = |mode: Appearance, overrides: Option<&Value>| {
            // A variant builds on that appearance's stock defaults: the generator follows the
            // seed canvas's luminance, so a dark seed would give a light variant unreadable text.
            let base = match seeds {
                Some((canvas, accent)) if mode == appearance => vivid_colors(mode, canvas, accent),
                _ => default_colors(mode),
            };
            with_overrides(base, overrides)
        };
        let other = appearance.other();
        let other_key = if other.is_dark() { "dark" } else { "light" };
        let variant_value = theme.pointer(&format!("/variants/{other_key}"));
        let (colors, base_overrides) = colors_of(appearance, theme.get("colors"));
        let variant = variant_value.map(|value| colors_of(other, Some(value)));
        let has_colors = seeds.is_some()
            || base_overrides > 0
            || variant.as_ref().is_some_and(|(_, applied)| *applied > 0);
        if !has_colors {
            continue;
        }
        out.push(Definition {
            id: id.to_owned(),
            label: name.trim().to_owned(),
            appearance,
            colors,
            variant: variant.map(|(colors, _)| colors),
            sidebar_artwork: false,
        });
    }
    out
}

/// What the device chose: `t3code:theme-appearance-mode`, `t3code:theme` when it names a
/// palette, and `t3code:theme-halves:v1`.
#[derive(Clone, Copy, Debug)]
pub struct Selection<'a> {
    /// `None` follows the system.
    pub mode: Option<Appearance>,
    pub theme: Option<&'a str>,
    pub light: Option<&'a str>,
    pub dark: Option<&'a str>,
}

impl<'a> Selection<'a> {
    pub fn half(&self, appearance: Appearance) -> Option<&'a str> {
        match appearance {
            Appearance::Light => self.light,
            Appearance::Dark => self.dark,
        }
    }
}

/// The definitions a selection can name: built-ins first, then published ones.
pub fn find<'a>(published: &'a [Definition], id: &str) -> Option<&'a Definition> {
    let id = normalize_id(id);
    builtins()
        .iter()
        .chain(published)
        .find(|definition| definition.id == id)
}

/// `resolveThemeAppearance` + `resolveThemeHalf`: the appearance to paint and the palette that
/// paints it (`None` is the stock T3 Code look).
pub fn resolve<'a>(
    selection: &Selection,
    system_dark: bool,
    published: &'a [Definition],
) -> (Appearance, Option<&'a Definition>) {
    let base = selection.theme.and_then(|id| find(published, id));
    let half_of = |mode: Appearance| selection.half(mode).and_then(|id| find(published, id));
    let wanted = selection.mode.unwrap_or(Appearance::of(system_dark));
    let appearance = if half_of(wanted)
        .is_some_and(|definition| definition.colors_for(wanted).is_some())
    {
        wanted
    } else {
        match base {
            Some(definition) if definition.colors_for(wanted).is_none() => definition.appearance,
            _ => wanted,
        }
    };
    let palette = half_of(appearance)
        .filter(|definition| definition.colors_for(appearance).is_some())
        .or(base);
    (appearance, palette)
}

/// `--app-theme-*`-derived values for one sidebar hierarchy.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SidebarTokens {
    pub bg: Css,
    pub foreground: Css,
    pub muted_foreground: Css,
    pub control: Css,
    pub row_hover: Css,
    pub row_active: Css,
    pub row_selected: Css,
    pub border: Css,
    pub stage_fade: Css,
}

/// The semantic colors `index.css` resolves for a palette and appearance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tokens {
    pub dark: bool,
    pub background: Css,
    pub foreground: Css,
    pub card: Css,
    pub popover: Css,
    /// `--popover-foreground`: the foreground, until contrast mixes it against the popover.
    pub popover_foreground: Css,
    pub surface_raised: Css,
    pub primary: Css,
    pub primary_foreground: Css,
    pub secondary: Css,
    pub secondary_foreground: Css,
    pub muted: Css,
    pub muted_foreground: Css,
    pub placeholder: Css,
    pub secondary_label: Css,
    pub icon_muted: Css,
    pub accent: Css,
    pub accent_foreground: Css,
    pub message_surface: Css,
    pub message_foreground: Css,
    pub error: Css,
    pub error_foreground: Css,
    pub warning: Css,
    pub warning_foreground: Css,
    pub info_foreground: Css,
    pub success_foreground: Css,
    pub indigo: Css,
    pub border: Css,
    pub input: Css,
    pub ring: Css,
    pub code_background: Css,
    pub code_foreground: Css,
    /// `--terminal-*`, which `terminalThemeFromApp` reads.
    pub terminal_background: Css,
    pub terminal_foreground: Css,
    pub terminal_cursor: Css,
    pub terminal_selection: Css,
    /// `:root`'s sidebar hierarchy (settings navigation and other sidebar primitives outside
    /// the app sidebar).
    pub nav: SidebarTokens,
    /// `--sidebar-icon-color`, resolved at `:root`.
    pub sidebar_icon: Css,
    /// `[data-app-sidebar]`'s hierarchy.
    pub app_sidebar: SidebarTokens,
    /// `--foreground`, `--muted-foreground`, `--secondary-label` and `--accent` inside the app
    /// sidebar.
    pub sidebar_text: Css,
    pub sidebar_muted_text: Css,
    pub sidebar_secondary_label: Css,
    pub sidebar_accent: Css,
    /// The app sidebar's edge.
    pub sidebar_edge: Css,
    /// `.chat-markdown-codeblock`: surface, border and header text.
    pub code_block_bg: Css,
    pub code_block_border: Css,
    pub code_block_header: Css,
    /// `.chat-markdown :not(pre) > code`.
    pub inline_code_bg: Css,
    pub inline_code_fg: Css,
    /// `--chat-composer-glass-surface`, `--chat-composer-outline`, `--chat-composer-highlight`.
    pub composer_glass: Css,
    pub composer_outline: Css,
    pub composer_highlight: Css,
    /// `::highlight(t3-thread-find)` and `-active`: background then text.
    pub search_match: [Css; 4],
}

struct Tw;

/// The Tailwind v4 palette `index.css` builds the stock look from.
impl Tw {
    const fn c(l: f64, c: f64, h: f64) -> Color {
        Color::opaque(Oklch::new(l, c, h))
    }
    const ZINC_25: Color = Tw::c(0.992, 0., 0.);
    const ZINC_50: Color = Tw::c(0.985, 0., 0.);
    const ZINC_100: Color = Tw::c(0.967, 0.001, 286.375);
    const ZINC_200: Color = Tw::c(0.92, 0.004, 286.32);
    const ZINC_300: Color = Tw::c(0.871, 0.006, 286.286);
    const ZINC_500: Color = Tw::c(0.552, 0.016, 285.938);
    const ZINC_800: Color = Tw::c(0.274, 0.006, 286.033);
    const ZINC_900: Color = Tw::c(0.21, 0.006, 285.885);
    const NEUTRAL_100: Color = Tw::c(0.97, 0., 0.);
    const NEUTRAL_400: Color = Tw::c(0.708, 0., 0.);
    const NEUTRAL_950: Color = Tw::c(0.145, 0., 0.);
    const RED_400: Color = Tw::c(0.704, 0.191, 22.216);
    const RED_500: Color = Tw::c(0.637, 0.237, 25.331);
    const RED_700: Color = Tw::c(0.505, 0.213, 27.518);
    const BLUE_400: Color = Tw::c(0.707, 0.165, 254.624);
    const BLUE_700: Color = Tw::c(0.488, 0.243, 264.376);
    const EMERALD_400: Color = Tw::c(0.765, 0.177, 163.223);
    const EMERALD_700: Color = Tw::c(0.508, 0.118, 165.612);
    const AMBER_400: Color = Tw::c(0.828, 0.189, 84.429);
    const AMBER_500: Color = Tw::c(0.769, 0.188, 70.08);
    const AMBER_700: Color = Tw::c(0.555, 0.163, 48.998);
    const INDIGO_300: Color = Tw::c(0.785, 0.115, 274.713);
    const INDIGO_600: Color = Tw::c(0.511, 0.262, 276.966);
}

fn p(color: Color) -> Css {
    color.painted()
}

/// `color-mix(in srgb, a p, transparent)`: the color at `p` alpha.
fn faded(color: Css, amount: f64) -> Css {
    mix_srgb(color, amount, Css::TRANSPARENT)
}

/// A translucent sidebar fill flattened onto its sidebar, as the row paints.
fn flat(fill: Css, on: Css) -> Css {
    if fill.a >= 1. { fill } else { fill.over(on) }
}

/// Values `index.css` keeps out of the theme roles: info, success, indigo.
fn fixed(dark: bool) -> (Css, Css, Css) {
    if dark {
        (p(Tw::BLUE_400), p(Tw::EMERALD_400), p(Tw::INDIGO_300))
    } else {
        (p(Tw::BLUE_700), p(Tw::EMERALD_700), p(Tw::INDIGO_600))
    }
}

/// `:root` and `[data-app-sidebar]` without a palette.
fn standard_tokens(dark: bool) -> Tokens {
    let white = Css::white(1.);
    let (info, success, indigo) = fixed(dark);
    if !dark {
        let background = p(Tw::ZINC_25);
        let foreground = p(Tw::ZINC_900);
        let card = white;
        let primary_color = Color::opaque(Oklch::new(0.488, 0.217, 264.));
        let primary = p(primary_color);
        let muted_foreground = p(Tw::ZINC_500);
        let border = p(Tw::ZINC_200);
        let sidebar = SidebarTokens {
            bg: p(Tw::ZINC_50),
            foreground,
            muted_foreground,
            control: p(Tw::ZINC_100),
            row_hover: p(Tw::ZINC_25),
            row_active: white,
            row_selected: white,
            border,
            stage_fade: p(Tw::ZINC_50),
        };
        let sidebar_icon = mix_srgb(muted_foreground, 0.85, sidebar.bg);
        return Tokens {
            dark,
            background,
            foreground,
            card,
            popover: white,
            popover_foreground: foreground,
            surface_raised: faded(card, 0.2),
            primary,
            primary_foreground: white,
            secondary: p(Tw::ZINC_50),
            secondary_foreground: p(Tw::ZINC_800),
            muted: p(Tw::ZINC_50),
            muted_foreground,
            placeholder: muted_foreground,
            secondary_label: muted_foreground,
            icon_muted: muted_foreground,
            accent: p(Tw::ZINC_100),
            accent_foreground: foreground,
            message_surface: mix_srgb(Tw::ZINC_200.css(), 0.55, Tw::ZINC_100.css()),
            message_foreground: foreground,
            error: p(Tw::RED_500),
            error_foreground: p(Tw::RED_700),
            warning: p(Tw::AMBER_500),
            warning_foreground: p(Tw::AMBER_700),
            info_foreground: info,
            success_foreground: success,
            indigo,
            border,
            input: p(Tw::ZINC_300),
            ring: primary,
            code_background: mix_srgb(card, 0.9, background),
            code_foreground: foreground,
            terminal_background: background,
            terminal_foreground: foreground,
            terminal_cursor: Css::from_hex(0x26384e),
            terminal_selection: Css::from_hex(0x253f63).with_alpha(0.2),
            nav: sidebar,
            sidebar_icon,
            app_sidebar: sidebar,
            sidebar_text: foreground,
            sidebar_muted_text: muted_foreground,
            sidebar_secondary_label: muted_foreground,
            sidebar_accent: p(Tw::ZINC_100),
            sidebar_edge: border,
            code_block_bg: p(Tw::ZINC_50),
            code_block_border: faded(border, 0.7),
            code_block_header: faded(foreground, 0.72),
            inline_code_bg: faded(foreground, 0.1),
            inline_code_fg: foreground,
            composer_glass: card,
            composer_outline: Css::black(0.08),
            composer_highlight: Css::TRANSPARENT,
            search_match: standard_search_match(false),
        };
    }
    let background = Css::from_hex(0);
    let foreground = p(Tw::NEUTRAL_100);
    let card = mix_srgb(Tw::NEUTRAL_950.css(), 0.97, white);
    let primary_color = Color::opaque(Oklch::new(0.571, 0.21, 264.));
    let primary = p(primary_color);
    let muted = Css::white(0.03);
    let muted_foreground = p(Tw::NEUTRAL_400);
    let accent = Css::white(0.04);
    let border = Css::white(0.08);
    let input = Css::white(0.11);
    let nav = SidebarTokens {
        bg: card,
        foreground,
        muted_foreground,
        control: muted,
        row_hover: flat(accent, card),
        row_active: flat(accent, card),
        row_selected: flat(muted, card),
        border,
        stage_fade: card,
    };
    let sidebar_icon = mix_srgb(muted_foreground, 0.85, card);
    let sidebar_foreground = Css::from_hex(0xf1f3f7);
    let sidebar_bg = Css::from_hex(0);
    let app_sidebar = SidebarTokens {
        bg: sidebar_bg,
        foreground: sidebar_foreground,
        muted_foreground: Css::from_hex(0xa3a3a3),
        control: Css::from_hex(0x0a0a0a),
        row_hover: flat(faded(sidebar_foreground, 0.08), sidebar_bg),
        row_active: flat(faded(sidebar_foreground, 0.11), sidebar_bg),
        row_selected: flat(faded(sidebar_foreground, 0.07), sidebar_bg),
        border,
        stage_fade: sidebar_bg,
    };
    Tokens {
        dark,
        background,
        foreground,
        card,
        popover: card,
        popover_foreground: foreground,
        surface_raised: card,
        primary,
        primary_foreground: white,
        secondary: Css::white(0.03),
        secondary_foreground: foreground,
        muted,
        muted_foreground,
        placeholder: muted_foreground,
        secondary_label: muted_foreground,
        icon_muted: muted_foreground,
        accent,
        accent_foreground: foreground,
        message_surface: mix_srgb(Tw::NEUTRAL_950.css(), 0.92, white),
        message_foreground: foreground,
        error: mix_srgb(Tw::RED_500.css(), 0.9, white),
        error_foreground: p(Tw::RED_400),
        warning: p(Tw::AMBER_500),
        warning_foreground: p(Tw::AMBER_400),
        info_foreground: info,
        success_foreground: success,
        indigo,
        border,
        input,
        ring: primary,
        code_background: mix_srgb(card, 0.9, background),
        code_foreground: foreground,
        terminal_background: background,
        terminal_foreground: foreground,
        terminal_cursor: Css::from_hex(0xb4cbff),
        terminal_selection: Css::from_hex(0xb4cbff).with_alpha(0.25),
        nav,
        sidebar_icon,
        app_sidebar,
        sidebar_text: sidebar_foreground,
        sidebar_muted_text: Css::from_hex(0xa3a3a3),
        sidebar_secondary_label: Css::from_hex(0x8f8f8f),
        sidebar_accent: Css::from_hex(0x191a1d),
        sidebar_edge: border,
        code_block_bg: faded(input, 0.32),
        code_block_border: Css::TRANSPARENT,
        code_block_header: faded(foreground, 0.72),
        inline_code_bg: faded(foreground, 0.1),
        inline_code_fg: foreground,
        composer_glass: card,
        composer_outline: faded(white, 0.05),
        composer_highlight: Css::white(0.03),
        search_match: standard_search_match(true),
    }
}

/// `index.css`'s fallbacks for the `--app-theme-search-match-*` colors.
fn standard_search_match(dark: bool) -> [Css; 4] {
    let c = |l, ch, h| p(Color::opaque(Oklch::new(l, ch, h)));
    let ink = c(0.216164, 0.028283, 77.423);
    let (background, foreground) = if dark {
        (c(0.55, 0.1, 85.), c(0.970151, 0., 0.))
    } else {
        (c(0.915, 0.11, 85.), ink)
    };
    [background, foreground, c(0.774202, 0.151946, 74.331), ink]
}

/// `html[data-theme-id]` and `html[data-theme-id] [data-app-sidebar]` for a palette.
fn themed_tokens(id: &str, colors: &ThemeColors, dark: bool) -> Tokens {
    let (info, success, indigo) = fixed(dark);
    let c = |color: Color| color.painted();
    let foreground = c(colors.text);
    let border = c(colors.border);
    let sidebar_bg = c(colors.sidebar);
    let sidebar = SidebarTokens {
        bg: sidebar_bg,
        foreground: c(colors.sidebar_foreground),
        muted_foreground: c(colors.sidebar_muted_foreground),
        control: c(colors.sidebar_control_surface),
        row_hover: c(colors.sidebar_row_hover),
        row_active: c(colors.sidebar_row_active),
        row_selected: c(colors.sidebar_row_selected),
        border: c(colors.sidebar_border),
        stage_fade: sidebar_bg,
    };
    let sidebar_edge = if dark && id == "t3-chat" {
        sidebar.border
    } else {
        faded(sidebar.foreground, if dark { 0.08 } else { 0.1 })
    };
    let background = c(colors.canvas);
    let (inline_code_bg, inline_code_fg) = if id == "t3-chat" && !dark {
        // T3 Chat flattens its translucent inline-code surface over the light canvas.
        (c(colors.message_surface), c(colors.message_foreground))
    } else {
        (faded(foreground, 0.1), foreground)
    };
    let input = c(colors.input);
    let composer_outline = match (dark, id) {
        (false, _) => c(colors.toolbar_border),
        (true, "t3-chat") => Css::from_hex(0x241e28),
        (true, _) => mix_srgb(input, 0.3, background),
    };
    let composer_highlight = match (dark, id) {
        (false, _) => Css::TRANSPARENT,
        (true, "t3-chat") => faded(Css::from_hex(0x432d48), 0.12),
        (true, _) => faded(input, 0.12),
    };
    let code_foreground = c(colors.code_foreground);
    Tokens {
        dark,
        background,
        foreground,
        card: c(colors.surface),
        popover: c(colors.surface_overlay),
        popover_foreground: foreground,
        surface_raised: c(colors.surface_raised),
        primary: c(colors.message_action),
        primary_foreground: c(colors.message_action_foreground),
        secondary: c(colors.secondary),
        secondary_foreground: c(colors.secondary_foreground),
        muted: c(colors.muted),
        muted_foreground: c(colors.muted_foreground),
        placeholder: c(colors.placeholder),
        secondary_label: c(colors.secondary_label),
        icon_muted: c(colors.icon_muted),
        accent: c(colors.accent_surface),
        accent_foreground: c(colors.accent_surface_foreground),
        message_surface: c(colors.message_surface),
        message_foreground: c(colors.message_foreground),
        error: c(colors.error),
        error_foreground: c(colors.error_foreground),
        warning: c(colors.warning),
        warning_foreground: c(colors.warning_foreground),
        info_foreground: info,
        success_foreground: success,
        indigo,
        border,
        input,
        ring: c(colors.focus),
        code_background: c(colors.code_background),
        code_foreground,
        terminal_background: c(colors.terminal_background),
        terminal_foreground: c(colors.terminal_foreground),
        terminal_cursor: c(colors.terminal_cursor),
        terminal_selection: c(colors.terminal_selection),
        nav: sidebar,
        sidebar_icon: mix_srgb(sidebar.muted_foreground, 0.85, sidebar.bg),
        app_sidebar: sidebar,
        sidebar_text: foreground,
        sidebar_muted_text: c(colors.muted_foreground),
        sidebar_secondary_label: c(colors.secondary_label),
        sidebar_accent: c(colors.accent_surface),
        sidebar_edge,
        code_block_bg: c(colors.code_background),
        code_block_border: border,
        code_block_header: faded(code_foreground, 0.72),
        inline_code_bg,
        inline_code_fg,
        composer_glass: c(colors.surface_raised),
        composer_outline,
        composer_highlight,
        search_match: [
            c(colors.search_match_background),
            c(colors.search_match_foreground),
            c(colors.search_match_active_background),
            c(colors.search_match_active_foreground),
        ],
    }
}

/// Appearance contrast (`applyAppearanceContrast`): `--appearance-contrast-base`, `-boost` and
/// `-border-boost` as fractions.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Contrast {
    base: f64,
    boost: f64,
    border_boost: f64,
}

impl Contrast {
    pub const DEFAULT: f64 = 100.;

    /// From the setting's percent (50 to 200).
    pub fn new(percent: f64) -> Self {
        let percent = if percent.is_finite() {
            percent.clamp(50., 200.)
        } else {
            Self::DEFAULT
        };
        Self {
            base: percent.min(100.) / 100.,
            boost: (percent - 100.).max(0.) / 100.,
            border_boost: (percent - 100.).max(0.) / 400.,
        }
    }

    pub fn is_default(self) -> bool {
        self.base == 1. && self.boost == 0.
    }

    /// `--appearance-contrast-boost`, which chat markdown's `text-foreground` alpha adds a
    /// tenth of.
    pub fn boost(self) -> f64 {
        self.boost
    }

    /// `--contrast-<text>`: `color-mix(in oklab, color-mix(in oklab, text base, surface),
    /// target boost)`, the target black in light mode and white in dark.
    fn text(self, text: Css, surface: Css, dark: bool) -> Css {
        let target = if dark { Css::white(1.) } else { Css::black(1.) };
        mix_oklab(mix_oklab(text, self.base, surface), 1. - self.boost, target)
    }

    /// `--contrast-<border>`: `color-mix(in srgb, color-mix(in srgb, border base,
    /// transparent), foreground border-boost)`.
    fn border(self, border: Css, foreground: Css) -> Css {
        mix_srgb(
            mix_srgb(border, self.base, Css::TRANSPARENT),
            1. - self.border_boost,
            foreground,
        )
    }
}

/// The `--contrast-*` colors `index.css` derives at `:root` and `[data-app-sidebar]`, and the
/// rules that read them, applied to a selection's tokens. `palette` is the theme's id.
pub fn contrasted(raw: Tokens, palette: Option<&str>, contrast: Contrast) -> Tokens {
    if contrast.is_default() {
        return raw;
    }
    let dark = raw.dark;
    let text = |color: Css, surface: Css| contrast.text(color, surface, dark);
    let mut t = raw;
    t.foreground = text(raw.foreground, raw.background);
    t.muted_foreground = text(raw.muted_foreground, raw.background);
    t.placeholder = text(raw.placeholder, raw.background);
    t.secondary_label = text(raw.secondary_label, raw.background);
    t.icon_muted = text(raw.icon_muted, raw.background);
    t.accent_foreground = text(raw.accent_foreground, raw.accent);
    t.secondary_foreground = text(raw.secondary_foreground, raw.secondary);
    t.message_foreground = text(raw.message_foreground, raw.message_surface);
    t.popover_foreground = text(raw.popover_foreground, raw.popover);
    t.border = contrast.border(raw.border, raw.foreground);
    t.input = contrast.border(raw.input, raw.foreground);
    let sidebar = |s: SidebarTokens| SidebarTokens {
        foreground: text(s.foreground, s.bg),
        muted_foreground: text(s.muted_foreground, s.bg),
        border: contrast.border(s.border, s.foreground),
        ..s
    };
    t.nav = sidebar(raw.nav);
    t.app_sidebar = sidebar(raw.app_sidebar);
    // Inside `[data-app-sidebar]`, `--contrast-foreground` and its kin mix the sidebar's own
    // `--foreground` against its `--background`, which is the canvas.
    t.sidebar_text = text(raw.sidebar_text, raw.background);
    t.sidebar_muted_text = text(raw.sidebar_muted_text, raw.background);
    t.sidebar_secondary_label = text(raw.sidebar_secondary_label, raw.background);
    t.sidebar_icon = mix_srgb(t.nav.muted_foreground, 0.85, t.nav.bg);
    t.sidebar_edge = match palette {
        None => t.app_sidebar.border,
        Some("t3-chat") if dark => t.app_sidebar.border,
        Some(_) => faded(t.app_sidebar.foreground, if dark { 0.08 } else { 0.1 }),
    };
    if palette.is_none() && dark {
        // `--sidebar-row-*` mix the sidebar's `--contrast-foreground` over the sidebar.
        let bg = t.app_sidebar.bg;
        t.app_sidebar.row_hover = flat(faded(t.sidebar_text, 0.08), bg);
        t.app_sidebar.row_active = flat(faded(t.sidebar_text, 0.11), bg);
        t.app_sidebar.row_selected = flat(faded(t.sidebar_text, 0.07), bg);
    }
    // `.chat-markdown :not(pre) > code`, `pre` and `.chat-markdown-codeblock-header`.
    if raw.inline_code_fg == raw.foreground {
        t.inline_code_fg = t.foreground;
        t.inline_code_bg = faded(t.foreground, 0.1);
    } else {
        t.inline_code_fg = text(raw.inline_code_fg, raw.inline_code_bg);
    }
    t.code_block_header = match palette {
        None => faded(t.foreground, 0.72),
        Some(_) => faded(text(raw.code_foreground, raw.code_block_bg), 0.72),
    };
    if raw.code_block_border == raw.border {
        t.code_block_border = t.border;
    } else if palette.is_none() && !dark {
        t.code_block_border = faded(t.border, 0.7);
    }
    t
}

/// The tokens a resolved selection paints.
pub fn tokens(palette: Option<&Definition>, appearance: Appearance) -> Tokens {
    let dark = appearance.is_dark();
    match palette {
        Some(definition) => {
            let colors = definition
                .colors_for(appearance)
                .unwrap_or(&definition.colors);
            themed_tokens(&definition.id, colors, dark)
        }
        None => standard_tokens(dark),
    }
}

/// The stage art a palette paints, or `None` when it hides the artwork (published palettes).
pub fn stage_art(
    palette: Option<&Definition>,
    appearance: Appearance,
) -> Option<builtin::StageArt> {
    let dark = appearance.is_dark();
    match palette {
        None => Some(builtin::standard_art(dark)),
        Some(definition) if definition.sidebar_artwork => {
            builtin::builtin_art(&definition.id, dark)
        }
        Some(_) => None,
    }
}

/// `ThemeCardPreviewColors`: what a card's preview circle and the color-scheme sketch show.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Preview {
    pub sidebar: Css,
    pub canvas: Css,
    pub surface: Css,
    pub accent_surface: Css,
    pub accent: Css,
    pub message_surface: Css,
    pub message_action: Css,
}

/// `STANDARD_THEME_PREVIEW_COLORS` (`ThemePreviewCircles.tsx` and `@t3tools/shared/themePreview`).
pub fn standard_preview(appearance: Appearance) -> Preview {
    let h = Css::from_hex;
    match appearance {
        Appearance::Light => Preview {
            sidebar: h(0xfafafa),
            canvas: h(0xfcfcfc),
            surface: h(0xffffff),
            accent_surface: h(0xf4f4f5),
            accent: h(0xf4f4f5),
            message_surface: h(0xe4e4e7),
            message_action: h(0x4f46e5),
        },
        Appearance::Dark => Preview {
            sidebar: h(0x0f0f10),
            canvas: h(0x0a0a0a),
            surface: h(0x121212),
            accent_surface: h(0x27272a),
            accent: h(0x1c1c1f),
            message_surface: h(0x27272a),
            message_action: h(0x8b9cff),
        },
    }
}

/// `getThemeCardDefinition`'s preview for one mode.
pub fn preview(colors: &ThemeColors) -> Preview {
    let c = |color: Color| color.painted();
    Preview {
        sidebar: c(colors.sidebar),
        canvas: c(colors.canvas),
        surface: c(colors.surface),
        accent_surface: c(colors.accent_surface),
        accent: c(colors.accent),
        message_surface: c(colors.message_surface),
        message_action: c(colors.message_action),
    }
}

/// `mixThemePreviewBase`'s CSS twin: `color-mix(in oklab, canvas 80%, target)`.
pub fn preview_base(preview: &Preview, appearance: Appearance) -> Css {
    let target = match appearance {
        Appearance::Light => Css::from_hex(0xffffff),
        Appearance::Dark => Css::from_hex(0x09090b),
    };
    mix_oklab(preview.canvas, 0.8, target)
}
