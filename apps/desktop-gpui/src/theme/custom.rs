//! The device's own themes (`t3code:themes:v1` in `themePalette.ts`): the stored form, theme
//! files (`parseThemeFile`, `serializeThemeFile`), the editor's color math
//! (`getStandardThemeColors`, `updateThemeColorFamily`), and installing, updating and removing
//! them in [`Prefs::custom_themes`].

use super::color::{
    self, Color, Oklch, Rgb, WHITE, mix_rgb, oklch_color, oklch_to_rgb, readable_foreground,
    rgb_color, rgb_to_oklch, solve_lightness,
};
use super::palette::{self, Appearance, Definition, ROLE_NAMES, ThemeColors};
use crate::i18n::{number, t, t_with};
use crate::prefs::Prefs;
use serde_json::{Map, Value, json};

pub const FILE_VERSION: u64 = 1;
/// `THEME_CSS_MAX_LENGTH`.
pub const CSS_MAX_LENGTH: usize = 64 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub struct Collection {
    pub id: String,
    pub label: String,
}

/// A `ThemeDefinition` with the parts only device themes carry.
#[derive(Clone, Debug, PartialEq)]
pub struct CustomTheme {
    pub definition: Definition,
    pub collection: Option<Collection>,
    /// Guided-generator output: the editor reopens it in its two-color mode.
    pub managed: bool,
    pub css: Option<String>,
}

impl CustomTheme {
    pub fn id(&self) -> &str {
        &self.definition.id
    }

    pub fn label(&self) -> &str {
        &self.definition.label
    }

    pub fn modes(&self) -> Vec<Appearance> {
        self.definition.modes()
    }
}

/// `formatOklchThemeColor`.
pub fn format_color(color: Color) -> String {
    let number = |value: f64, precision: usize| {
        let value = if value.abs() < 10f64.powi(-(precision as i32)) / 2. {
            0.
        } else {
            value
        };
        let text = format!("{value:.precision$}");
        if text.contains('.') {
            text.trim_end_matches('0').trim_end_matches('.').to_owned()
        } else {
            text
        }
    };
    let Oklch { l, c, h } = color.oklch;
    let hue = if c < 0.0000005 {
        0.
    } else {
        h.rem_euclid(360.)
    };
    let body = format!("{} {} {}", number(l, 6), number(c, 6), number(hue, 3));
    if color.alpha < 1. {
        format!("oklch({body} / {})", number(color.alpha, 4))
    } else {
        format!("oklch({body})")
    }
}

/// `themeColorToHex`: `#rrggbb`, with `aa` when translucent.
pub fn color_hex(color: Color) -> String {
    let rgb = oklch_to_rgb(color.oklch, true);
    let opaque = format!(
        "#{:02x}{:02x}{:02x}",
        rgb.r as u8, rgb.g as u8, rgb.b as u8
    );
    if color.alpha >= 1. {
        opaque
    } else {
        format!("{opaque}{:02x}", (color.alpha * 255.).round() as u8)
    }
}

/// One appearance's colors in the stored and file form.
pub fn colors_value(colors: &ThemeColors) -> Value {
    let mut map = Map::new();
    for role in ROLE_NAMES {
        if let Some(color) = colors.role(role) {
            map.insert(role.to_owned(), Value::String(format_color(color)));
        }
    }
    Value::Object(map)
}

fn key(appearance: Appearance) -> &'static str {
    if appearance.is_dark() { "dark" } else { "light" }
}

fn appearance_of(value: &str) -> Option<Appearance> {
    match value {
        "light" => Some(Appearance::Light),
        "dark" => Some(Appearance::Dark),
        _ => None,
    }
}

/// `isThemeId`.
fn is_id(value: &str) -> bool {
    let bytes = value.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 48
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

/// `isThemeLabel`.
fn is_label(value: &str) -> bool {
    let trimmed = value.trim();
    !trimmed.is_empty() && trimmed.chars().count() <= 48
}

/// `parseThemeCollection`.
fn parse_collection(value: Option<&Value>) -> Option<Collection> {
    let value = value?.as_object()?;
    let id = value.get("id")?.as_str()?;
    let label = value.get("label")?.as_str()?;
    let id_ok = !id.is_empty()
        && id.len() <= 128
        && id.as_bytes()[0].is_ascii_alphanumeric()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b':' | b'-'));
    (id_ok && is_label(label)).then(|| Collection {
        id: id.to_owned(),
        label: label.trim().to_owned(),
    })
}

/// Lenient overrides onto `base` (`parseStoredThemeColors`).
fn lenient(mut base: ThemeColors, value: &Value) -> Option<ThemeColors> {
    let map = value.as_object()?;
    for (role, color) in map {
        if let (Some(slot), Some(color)) = (
            base.role_mut(role),
            color.as_str().and_then(color::canonical),
        ) {
            *slot = color;
        }
    }
    Some(base)
}

/// `parseStoredTheme`: one entry of the stored library, or `None` when it is unusable.
pub fn parse_stored(value: &Value) -> Option<CustomTheme> {
    let id = value.get("id")?.as_str()?;
    if !is_id(id) || palette::is_reserved(id) {
        return None;
    }
    let label = value.get("label")?.as_str()?;
    if !is_label(label) {
        return None;
    }
    let appearance = appearance_of(value.get("appearance")?.as_str()?)?;
    let colors = lenient(palette::default_colors(appearance), value.get("colors")?)?;
    let mut variant = None;
    if let Some(variants) = value.get("variants") {
        let variants = variants.as_object()?;
        for (name, colors) in variants {
            let mode = appearance_of(name)?;
            if mode == appearance {
                continue;
            }
            variant = Some(lenient(palette::default_colors(mode), colors)?);
        }
    }
    let css = value
        .get("css")
        .and_then(Value::as_str)
        .filter(|css| !css.is_empty() && css.len() <= CSS_MAX_LENGTH)
        .map(str::to_owned);
    Some(CustomTheme {
        definition: Definition {
            id: id.to_owned(),
            label: label.trim().to_owned(),
            appearance,
            colors,
            variant,
            sidebar_artwork: false,
        },
        collection: parse_collection(value.get("collection")),
        managed: value.get("managed") == Some(&Value::Bool(true)),
        css,
    })
}

/// `parseStoredThemes`: the usable entries, first of each id.
pub fn parse_library(values: &[Value]) -> Vec<CustomTheme> {
    let mut themes: Vec<CustomTheme> = Vec::new();
    for value in values {
        if let Some(theme) = parse_stored(value)
            && !themes.iter().any(|t| t.id() == theme.id())
        {
            themes.push(theme);
        }
    }
    themes
}

/// The stored form (`canonicalizeThemeDefinition`), as the web keeps it in local storage.
pub fn stored(theme: &CustomTheme) -> Value {
    let definition = &theme.definition;
    let mut value = json!({
        "id": definition.id,
        "label": definition.label,
        "appearance": key(definition.appearance),
        "colors": colors_value(&definition.colors),
    });
    if let Some(variant) = &definition.variant {
        value["variants"] = json!({ key(definition.appearance.other()): colors_value(variant) });
    }
    if let Some(collection) = &theme.collection {
        value["collection"] = json!({"id": collection.id, "label": collection.label});
    }
    if theme.managed {
        value["managed"] = json!(true);
    }
    if let Some(css) = &theme.css {
        value["css"] = json!(css);
    }
    value
}

/// `serializeThemeFile`.
pub fn serialize_file(theme: &CustomTheme) -> String {
    let definition = &theme.definition;
    let mut file = Map::new();
    file.insert("version".into(), json!(FILE_VERSION));
    file.insert("id".into(), json!(definition.id));
    file.insert("name".into(), json!(definition.label));
    file.insert("appearance".into(), json!(key(definition.appearance)));
    file.insert("colors".into(), colors_value(&definition.colors));
    if let Some(variant) = &definition.variant {
        file.insert(
            "variants".into(),
            json!({ key(definition.appearance.other()): colors_value(variant) }),
        );
    }
    if let Some(collection) = &theme.collection {
        file.insert(
            "collection".into(),
            json!({"id": collection.id, "label": collection.label}),
        );
    }
    if theme.managed {
        file.insert("managed".into(), json!(true));
    }
    if let Some(css) = &theme.css {
        file.insert("css".into(), json!(css));
    }
    format!(
        "{}\n",
        serde_json::to_string_pretty(&Value::Object(file)).unwrap_or_default()
    )
}

/// `themeIdFromName`.
pub fn id_from_name(name: &str) -> String {
    let label = name.trim().to_lowercase();
    let mut normalized = String::new();
    let mut dash = false;
    for c in label.chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            if dash && !normalized.is_empty() {
                normalized.push('-');
            }
            dash = false;
            normalized.push(c);
        } else {
            dash = true;
        }
    }
    let normalized: String = normalized.chars().take(48).collect();
    let normalized = normalized.trim_end_matches('-').to_owned();
    if !normalized.is_empty() {
        return normalized;
    }
    if label.is_empty() {
        return "custom-theme".into();
    }
    // Names without ASCII letters or digits still need independent, stable ids.
    let mut hash: u32 = 2_166_136_261;
    for unit in label.encode_utf16() {
        hash ^= unit as u32;
        hash = hash.wrapping_mul(16_777_619);
    }
    format!("theme-{}", radix36(hash))
}

fn radix36(mut value: u32) -> String {
    if value == 0 {
        return "0".into();
    }
    let digits = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut out = Vec::new();
    while value > 0 {
        out.push(digits[(value % 36) as usize]);
        value /= 36;
    }
    out.reverse();
    String::from_utf8(out).unwrap_or_default()
}

/// `parseThemeColorOverrides`: strict, for theme files.
fn strict(mut base: ThemeColors, value: &Value) -> Result<ThemeColors, String> {
    let map = value
        .as_object()
        .ok_or_else(|| t("Theme colors must be objects."))?;
    let mut count = 0;
    for (role, color) in map {
        let Some(slot) = base.role_mut(role) else {
            return Err(t_with("\"{role}\" is not a supported theme color role.", &[("role", role)]));
        };
        let Some(parsed) = color.as_str().and_then(color::canonical) else {
            return Err(t_with(
                "The color for \"{role}\" must be a literal CSS color such as oklch(0.62 0.2 280).",
                &[("role", role)],
            ));
        };
        *slot = parsed;
        count += 1;
    }
    if count == 0 {
        return Err(t("Add at least one color role to the theme file."));
    }
    Ok(base)
}

/// `parseThemeFile`.
pub fn parse_file(value: &Value) -> Result<CustomTheme, String> {
    let Some(object) = value.as_object() else {
        return Err(t("Theme files must contain a JSON object."));
    };
    if object.get("version").and_then(Value::as_u64) != Some(FILE_VERSION) {
        return Err(t_with(
            "This theme file uses an unsupported version. Expected {version}.",
            &[("version", &number(FILE_VERSION))],
        ));
    }
    let name = object
        .get("name")
        .and_then(Value::as_str)
        .filter(|name| is_label(name))
        .ok_or_else(|| t("Theme files need a name (48 characters or fewer)."))?;
    let appearance = object
        .get("appearance")
        .and_then(Value::as_str)
        .and_then(appearance_of)
        .ok_or_else(|| t("Theme files need an appearance of \"light\" or \"dark\"."))?;
    let colors = object
        .get("colors")
        .filter(|c| c.is_object())
        .ok_or_else(|| t("Theme files need a colors object."))?;
    let id = match object.get("id") {
        None => id_from_name(name),
        Some(Value::String(id)) => id.clone(),
        Some(_) => String::new(),
    };
    if !is_id(&id) {
        return Err(t("Theme ids may only contain lowercase letters, numbers, and hyphens."));
    }
    if palette::is_reserved(&id) {
        return Err(t_with("The theme id \"{id}\" is reserved.", &[("id", &id)]));
    }
    let collection = parse_collection(object.get("collection"));
    if object.contains_key("collection") && collection.is_none() {
        return Err(t("Theme collections need a valid id and label."));
    }
    let css = match object.get("css") {
        None => None,
        Some(Value::String(css)) if css.len() <= CSS_MAX_LENGTH => {
            (!css.is_empty()).then(|| css.clone())
        }
        Some(_) => {
            return Err(t_with(
                "Theme CSS must be text of {max} characters or fewer.",
                &[("max", &number(CSS_MAX_LENGTH))],
            ));
        }
    };
    let seed = |name: &str| -> Result<Option<String>, String> {
        match object.get(name) {
            None => Ok(None),
            Some(Value::String(v)) if color::canonical(v).is_some() => Ok(Some(v.clone())),
            Some(_) => Err(t_with("The theme''s \"{name}\" must be a literal CSS color.", &[("name", name)])),
        }
    };
    let fallback = match (seed("canvas")?, seed("accent")?) {
        (Some(canvas), Some(accent)) => palette::vivid_colors(appearance, &canvas, &accent),
        _ => palette::default_colors(appearance),
    };
    let mut variant = None;
    if let Some(variants) = object.get("variants") {
        let variants = variants
            .as_object()
            .ok_or_else(|| t("Theme variants must be an object."))?;
        for (name, colors) in variants {
            let mode = appearance_of(name).ok_or_else(|| {
                t("Theme variants may only be named \"light\" or \"dark\".")
            })?;
            if mode == appearance {
                return Err(t_with(
                    "Theme variants must not repeat the base appearance \"{appearance}\".",
                    &[("appearance", key(appearance))],
                ));
            }
            variant = Some(strict(palette::default_colors(mode), colors)?);
        }
    }
    Ok(CustomTheme {
        definition: Definition {
            id,
            label: name.trim().to_owned(),
            appearance,
            colors: strict(fallback, colors)?,
            variant,
            sidebar_artwork: false,
        },
        collection,
        managed: object.get("managed") == Some(&Value::Bool(true)),
        css,
    })
}

/// `renameTheme`: a copy under `name` and the id it derives, without its collection.
pub fn rename(theme: &CustomTheme, name: &str) -> Result<CustomTheme, String> {
    let mut file = serde_json::from_str::<Value>(&serialize_file(theme)).unwrap_or(Value::Null);
    if let Some(object) = file.as_object_mut() {
        object.remove("id");
        object.remove("collection");
        object.insert("name".into(), json!(name));
    }
    parse_file(&file)
}

/// `T3_CODE_LIGHT_THEME_COLORS` / `T3_CODE_DARK_THEME_COLORS` with the black dark canvas
/// (`getStandardThemeColors`), which the editor starts from.
pub fn standard_colors(appearance: Appearance) -> ThemeColors {
    const LIGHT: [(&str, &str); 61] = [
        ("searchMatchBackground", "#ffde8b"),
        ("searchMatchForeground", "#21180a"),
        ("searchMatchActiveBackground", "#eea52b"),
        ("searchMatchActiveForeground", "#21180a"),
        ("canvas", "#fcfcfc"),
        ("chrome", "#fcfcfc"),
        ("toolbar", "#fcfcfc"),
        ("toolbarForeground", "#27272a"),
        ("toolbarBorder", "#e4e4e7"),
        ("toolbarControl", "#ffffff"),
        ("toolbarControlForeground", "#27272a"),
        ("toolbarControlHover", "#f4f4f5"),
        ("surface", "#ffffff"),
        ("surfaceRaised", "#fcfcfc"),
        ("surfaceOverlay", "#ffffff"),
        ("text", "#27272a"),
        ("textMuted", "#71717b"),
        ("border", "#e4e4e7"),
        ("input", "#d4d4d8"),
        ("focus", "#1b4ed8"),
        ("accent", "#1b4ed8"),
        ("accentForeground", "#ffffff"),
        ("secondary", "#fafafa"),
        ("secondaryForeground", "#27272a"),
        ("muted", "#fafafa"),
        ("mutedForeground", "#71717b"),
        ("placeholder", "#71717b"),
        ("secondaryLabel", "#71717b"),
        ("iconMuted", "#71717b"),
        ("error", "#fb2c36"),
        ("errorForeground", "#c10007"),
        ("errorSurface", "#fcebec"),
        ("warning", "#fe9a00"),
        ("warningForeground", "#bb4d00"),
        ("warningSurface", "#fcf4e8"),
        ("update", "#1b4ed8"),
        ("updateForeground", "#1b4ed8"),
        ("updateSurface", "#e0e6f7"),
        ("accentSurface", "#f4f4f5"),
        ("accentSurfaceForeground", "#18181b"),
        ("messageSurface", "#f4f4f5"),
        ("messageForeground", "#27272a"),
        ("messageAction", "#1b4ed8"),
        ("messageActionForeground", "#ffffff"),
        ("messageActionHover", "#3160db"),
        ("codeBackground", "#ffffff"),
        ("codeForeground", "#27272a"),
        ("sidebar", "#fafafa"),
        ("sidebarForeground", "#27272a"),
        ("sidebarMutedForeground", "#71717b"),
        ("sidebarControlSurface", "#f4f4f5"),
        ("sidebarRowHover", "#fcfcfc"),
        ("sidebarRowActive", "#ffffff"),
        ("sidebarRowSelected", "#ffffff"),
        ("sidebarBorder", "#e4e4e7"),
        ("terminalBackground", "#fcfcfc"),
        ("terminalForeground", "#27272a"),
        ("terminalCursor", "#26384e"),
        ("terminalSelection", "#d0d6dd"),
        ("terminalScrollbar", "#d6d6d6"),
        ("terminalScrollbarHover", "#bdbdbd"),
    ];
    const DARK: [(&str, &str); 61] = [
        ("searchMatchBackground", "#8c6c1f"),
        ("searchMatchForeground", "#f5f5f5"),
        ("searchMatchActiveBackground", "#eea52b"),
        ("searchMatchActiveForeground", "#21180a"),
        ("canvas", "#000000"),
        ("chrome", "#0a0a0a"),
        ("toolbar", "#0a0a0a"),
        ("toolbarForeground", "#f5f5f5"),
        ("toolbarBorder", "#191919"),
        ("toolbarControl", "#111111"),
        ("toolbarControlForeground", "#f5f5f5"),
        ("toolbarControlHover", "#141414"),
        ("surface", "#111111"),
        ("surfaceRaised", "#111111"),
        ("surfaceOverlay", "#111111"),
        ("text", "#f5f5f5"),
        ("textMuted", "#818181"),
        ("border", "#191919"),
        ("input", "#1e1e1e"),
        ("focus", "#346bf1"),
        ("accent", "#346bf1"),
        ("accentForeground", "#ffffff"),
        ("secondary", "#111111"),
        ("secondaryForeground", "#f5f5f5"),
        ("muted", "#111111"),
        ("mutedForeground", "#818181"),
        ("placeholder", "#818181"),
        ("secondaryLabel", "#818181"),
        ("iconMuted", "#818181"),
        ("error", "#fb414a"),
        ("errorForeground", "#ff6467"),
        ("errorSurface", "#301214"),
        ("warning", "#fe9a00"),
        ("warningForeground", "#ffb900"),
        ("warningSurface", "#312108"),
        ("update", "#346bf1"),
        ("updateForeground", "#51a2ff"),
        ("updateSurface", "#121b34"),
        ("accentSurface", "#141414"),
        ("accentSurfaceForeground", "#f5f5f5"),
        ("messageSurface", "#141414"),
        ("messageForeground", "#f5f5f5"),
        ("messageAction", "#346bf1"),
        ("messageActionForeground", "#ffffff"),
        ("messageActionHover", "#3061d9"),
        ("codeBackground", "#111111"),
        ("codeForeground", "#f5f5f5"),
        ("sidebar", "#000000"),
        ("sidebarForeground", "#f1f3f7"),
        ("sidebarMutedForeground", "#a3a3a3"),
        ("sidebarControlSurface", "#0a0a0a"),
        ("sidebarRowHover", "#131313"),
        ("sidebarRowActive", "#1a1b1b"),
        ("sidebarRowSelected", "#111111"),
        ("sidebarBorder", "#141414"),
        ("terminalBackground", "#0a0a0a"),
        ("terminalForeground", "#f5f5f5"),
        ("terminalCursor", "#b4cbff"),
        ("terminalSelection", "#343a47"),
        ("terminalScrollbar", "#222222"),
        ("terminalScrollbarHover", "#363636"),
    ];
    let table = if appearance.is_dark() { &DARK } else { &LIGHT };
    let mut colors = palette::default_colors(appearance);
    for (role, hex) in table {
        if let (Some(slot), Some(color)) = (colors.role_mut(role), color::canonical(hex)) {
            *slot = color;
        }
    }
    colors
}

/// `createVividThemeColors` from the editor's two guided colors (`getManagedEditorColors`).
pub fn managed_colors(appearance: Appearance, colors: &ThemeColors) -> ThemeColors {
    palette::vivid_colors(
        appearance,
        &format_color(colors.canvas),
        &format_color(colors.accent),
    )
}

/// `updateThemeColorFamily`: an advanced edit of `role`, and the roles that follow it.
pub fn update_family(
    appearance: Appearance,
    colors: &ThemeColors,
    role: &str,
    value: Color,
) -> ThemeColors {
    let mut next = *colors;
    let normalized = value.canonical();
    let rgb_of = |color: Color| oklch_to_rgb(color.oklch, true);
    let canvas = rgb_of(colors.canvas);
    let selected = rgb_of(normalized);
    let selected_on = |background: Rgb| mix_rgb(background, selected, normalized.alpha);
    let selected_on_canvas = selected_on(canvas);
    let accent = rgb_of(colors.accent);
    let canvas_dark = color::is_dark(canvas);
    let terminal_dark = color::is_dark(selected_on_canvas);
    let foreground_on = |background: Rgb| rgb_color(readable_foreground(background));
    let tone_on = |background: Rgb| {
        oklch_color(solve_lightness(
            normalized.oklch,
            &[background],
            4.6,
            color::is_dark(background),
        ))
    };
    let status = || {
        let surface = mix_rgb(
            canvas,
            selected_on_canvas,
            if canvas_dark { 0.16 } else { 0.08 },
        );
        (tone_on(surface), rgb_color(surface))
    };
    let mut set = |name: &str, color: Color| {
        if let Some(slot) = next.role_mut(name) {
            *slot = color;
        }
    };
    let _ = appearance;
    match role {
        "canvas" => {
            for name in ["canvas", "chrome", "toolbar"] {
                set(name, normalized);
            }
        }
        "text" => {
            for name in ["text", "toolbarForeground", "toolbarControlForeground"] {
                set(name, normalized);
            }
        }
        "mutedForeground" => {
            for name in [
                "textMuted",
                "mutedForeground",
                "placeholder",
                "secondaryLabel",
                "iconMuted",
                "sidebarMutedForeground",
            ] {
                set(name, normalized);
            }
        }
        "border" => {
            for name in ["border", "toolbarBorder", "sidebarBorder"] {
                set(name, normalized);
            }
        }
        "secondary" => {
            set("secondary", normalized);
            set("secondaryForeground", foreground_on(selected_on_canvas));
            set("muted", normalized);
            set("toolbarControl", normalized);
        }
        "accentSurface" => {
            set("accentSurface", normalized);
            set("accentSurfaceForeground", foreground_on(selected_on_canvas));
            set("toolbarControlHover", normalized);
        }
        "accent" => {
            let update_surface = mix_rgb(
                canvas,
                selected_on_canvas,
                if canvas_dark { 0.32 } else { 0.16 },
            );
            set("accent", normalized);
            set("accentForeground", foreground_on(selected_on_canvas));
            set("focus", normalized);
            set("update", normalized);
            set("updateForeground", tone_on(update_surface));
            set("updateSurface", rgb_color(update_surface));
            set("terminalCursor", normalized);
        }
        "messageAction" => {
            let action_foreground = readable_foreground(selected_on_canvas);
            let light_foreground = action_foreground == WHITE
                || action_foreground
                    == (Rgb {
                        r: 255.,
                        g: 250.,
                        b: 255.,
                    });
            let toward = if light_foreground {
                color::BLACK
            } else {
                WHITE
            };
            let hover = mix_rgb(selected, toward, 0.12);
            set("messageAction", normalized);
            set("messageActionForeground", rgb_color(action_foreground));
            set(
                "messageActionHover",
                Color {
                    oklch: rgb_to_oklch(hover),
                    alpha: normalized.alpha,
                }
                .canonical(),
            );
        }
        "messageSurface" => {
            set("messageSurface", normalized);
            set("messageForeground", foreground_on(selected_on_canvas));
        }
        "searchMatchBackground" => {
            set("searchMatchBackground", rgb_color(selected_on_canvas));
            set("searchMatchForeground", foreground_on(selected_on_canvas));
        }
        "searchMatchActiveBackground" => {
            set("searchMatchActiveBackground", rgb_color(selected_on_canvas));
            set(
                "searchMatchActiveForeground",
                foreground_on(selected_on_canvas),
            );
        }
        "codeBackground" => {
            set("codeBackground", normalized);
            set("codeForeground", foreground_on(selected_on_canvas));
        }
        "sidebar" => {
            set("sidebar", normalized);
            set("sidebarForeground", foreground_on(selected_on_canvas));
        }
        "sidebarRowSelected" => {
            let sidebar = rgb_of(colors.sidebar);
            let on_sidebar = selected_on(sidebar);
            set("sidebarRowHover", rgb_color(mix_rgb(sidebar, on_sidebar, 0.5)));
            set(
                "sidebarRowActive",
                rgb_color(mix_rgb(sidebar, on_sidebar, 0.8)),
            );
            set("sidebarRowSelected", normalized);
        }
        "terminalBackground" => {
            let terminal_foreground = readable_foreground(selected_on_canvas);
            set("terminalBackground", normalized);
            set("terminalForeground", rgb_color(terminal_foreground));
            set(
                "terminalSelection",
                rgb_color(mix_rgb(
                    selected_on_canvas,
                    accent,
                    if terminal_dark { 0.35 } else { 0.18 },
                )),
            );
            set(
                "terminalScrollbar",
                rgb_color(mix_rgb(
                    selected_on_canvas,
                    terminal_foreground,
                    if terminal_dark { 0.42 } else { 0.22 },
                )),
            );
            set(
                "terminalScrollbarHover",
                rgb_color(mix_rgb(
                    selected_on_canvas,
                    terminal_foreground,
                    if terminal_dark { 0.55 } else { 0.32 },
                )),
            );
        }
        "error" | "warning" => {
            let (foreground, surface) = status();
            set(role, normalized);
            set(&format!("{role}Foreground"), foreground);
            set(&format!("{role}Surface"), surface);
        }
        other => set(other, normalized),
    }
    next
}

/// The library as stored on this device, parsed.
pub fn library(prefs: &Prefs) -> Vec<CustomTheme> {
    parse_library(&prefs.custom_themes)
}

/// `installCustomTheme`.
pub fn install(prefs: &mut Prefs, theme: CustomTheme) -> Result<CustomTheme, String> {
    if palette::is_reserved(theme.id()) {
        return Err(t_with("The theme id \"{id}\" is reserved.", &[("id", theme.id())]));
    }
    let taken = palette::builtin_definitions()
        .iter()
        .any(|d| d.id == theme.id())
        || prefs
            .custom_themes
            .iter()
            .any(|stored| stored.get("id").and_then(Value::as_str) == Some(theme.id()));
    if taken {
        return Err(t_with(
            "A theme named \"{label}\" is already installed.",
            &[("label", theme.label())],
        ));
    }
    let canonical = parse_stored(&stored(&theme)).unwrap_or(theme);
    prefs.custom_themes.push(stored(&canonical));
    Ok(canonical)
}

/// `updateCustomTheme`.
pub fn update(prefs: &mut Prefs, theme: CustomTheme) -> Result<CustomTheme, String> {
    if palette::is_reserved(theme.id()) {
        return Err(t_with("The theme id \"{id}\" is reserved.", &[("id", theme.id())]));
    }
    if !library(prefs).iter().any(|t| t.id() == theme.id()) {
        return Err(t_with("The theme \"{label}\" is not installed.", &[("label", theme.label())]));
    }
    let canonical = parse_stored(&stored(&theme)).unwrap_or(theme);
    let mut replaced = false;
    let id = canonical.id().to_owned();
    let value = stored(&canonical);
    prefs.custom_themes = std::mem::take(&mut prefs.custom_themes)
        .into_iter()
        .filter_map(|entry| {
            if entry.get("id").and_then(Value::as_str) != Some(id.as_str()) {
                Some(entry)
            } else if !replaced {
                replaced = true;
                Some(value.clone())
            } else {
                None
            }
        })
        .collect();
    Ok(canonical)
}

/// `removeCustomThemes`.
pub fn remove(prefs: &mut Prefs, ids: &[String]) {
    prefs.custom_themes.retain(|entry| {
        !entry
            .get("id")
            .and_then(Value::as_str)
            .is_some_and(|id| ids.iter().any(|removed| removed == id))
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_follow_the_web() {
        assert_eq!(id_from_name("  Aurora Night "), "aurora-night");
        assert_eq!(id_from_name("--Hi!!there--"), "hi-there");
        assert_eq!(id_from_name(""), "custom-theme");
        assert!(id_from_name("日本").starts_with("theme-"));
    }

    #[test]
    fn colors_format_like_the_stored_library() {
        let color = color::canonical("#1b4ed8").unwrap();
        assert_eq!(format_color(color), "oklch(0.487701 0.217531 264.105)");
        assert_eq!(color_hex(color), "#1b4ed8");
        let translucent = Color {
            alpha: 0.5,
            ..color
        };
        assert!(format_color(translucent).ends_with(" / 0.5)"));
        assert_eq!(color_hex(translucent), "#1b4ed880");
    }

    #[test]
    fn theme_files_round_trip() {
        let file = json!({
            "version": 1,
            "name": "Aurora",
            "appearance": "dark",
            "colors": {"canvas": "#101010", "accent": "#ff0080"},
            "variants": {"light": {"canvas": "#fafafa"}},
            "css": ".x { color: red; }",
        });
        let theme = parse_file(&file).unwrap();
        assert_eq!(theme.id(), "aurora");
        assert_eq!(theme.modes(), vec![Appearance::Light, Appearance::Dark]);
        let again = parse_file(&serde_json::from_str(&serialize_file(&theme)).unwrap()).unwrap();
        assert_eq!(again, theme);
        let stored_again = parse_stored(&stored(&theme)).unwrap();
        assert_eq!(stored_again, theme);
    }

    #[test]
    fn theme_files_are_checked() {
        let base = |extra: Value| {
            let mut file = json!({"version": 1, "name": "A", "appearance": "light", "colors": {"canvas": "#fff"}});
            for (k, v) in extra.as_object().unwrap() {
                file[k] = v.clone();
            }
            parse_file(&file)
        };
        assert!(base(json!({"version": 2})).is_err());
        assert!(base(json!({"id": "grove"})).unwrap_err().contains("reserved"));
        assert!(base(json!({"colors": {"nope": "#fff"}})).is_err());
        assert!(base(json!({"colors": {"canvas": "var(--x)"}})).is_err());
        assert!(base(json!({"variants": {"light": {"canvas": "#000"}}})).is_err());
    }

    #[test]
    fn the_library_installs_updates_and_removes() {
        let mut prefs = Prefs::default();
        let theme = parse_file(&json!({"version": 1, "name": "Mine", "appearance": "light", "colors": {"accent": "#ff0000"}})).unwrap();
        install(&mut prefs, theme.clone()).unwrap();
        assert!(install(&mut prefs, theme.clone()).is_err());
        let mut renamed = theme.clone();
        renamed.definition.label = "Mine 2".into();
        update(&mut prefs, renamed).unwrap();
        assert_eq!(library(&prefs)[0].label(), "Mine 2");
        remove(&mut prefs, &["mine".into()]);
        assert!(library(&prefs).is_empty());
    }

    #[test]
    fn advanced_edits_follow_their_family() {
        let colors = standard_colors(Appearance::Light);
        let red = color::canonical("#ff0000").unwrap();
        let next = update_family(Appearance::Light, &colors, "canvas", red);
        assert_eq!(next.chrome, red.canonical());
        assert_eq!(next.toolbar, red.canonical());
        let next = update_family(Appearance::Light, &colors, "accent", red);
        assert_eq!(next.focus, red.canonical());
        // Neither soft foreground reaches 4.5:1 on pure red, so black wins over white.
        assert_eq!(color_hex(next.accent_foreground), "#000000");
    }
}
