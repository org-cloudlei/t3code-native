//! A theme's custom CSS (`themeCss.ts` applies it as a stylesheet after `index.css`), read for
//! what a native theme can take: custom properties on the root, and on `[data-app-sidebar]`,
//! that name theme colors. A declaration counts where the browser's cascade would let it win:
//! `--app-theme-*` roles sit inline on `<html>`, so only `!important` beats them; a semantic
//! token needs at least the specificity of the `index.css` rule that sets it. Anything else
//! (element styles, layout, fonts, other at-rules) has no native equivalent and is skipped.

use super::color::{self, Css, mix_oklab, mix_srgb};
use super::palette::{ROLE_NAMES, SidebarTokens, ThemeColors, Tokens};

type Specificity = (u32, u32, u32);

/// Where a rule's custom properties land.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scope {
    Root,
    AppSidebar,
}

#[derive(Clone, Debug, PartialEq)]
struct Declaration {
    name: String,
    value: String,
    important: bool,
    scope: Scope,
    specificity: Specificity,
}

/// The custom-property declarations of `css` that apply in this appearance, in source order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sheet {
    declarations: Vec<Declaration>,
}

fn strip_comments(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        match rest[start + 2..].find("*/") {
            Some(end) => rest = &rest[start + 2 + end + 2..],
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

/// The text up to the `}` closing a block whose `{` came just before `text`.
fn block(text: &str) -> (&str, &str) {
    let mut depth = 1;
    let mut quote: Option<char> = None;
    for (index, c) in text.char_indices() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '{') => depth += 1,
            (None, '}') => {
                depth -= 1;
                if depth == 0 {
                    return (&text[..index], &text[index + 1..]);
                }
            }
            _ => {}
        }
    }
    (text, "")
}

/// `prefers-color-scheme` media queries hold in their appearance; any other condition is
/// one the native client cannot evaluate, so its rules are left out.
fn media_holds(query: &str, dark: bool) -> Option<bool> {
    let query = query.trim().to_ascii_lowercase().replace(' ', "");
    match query.as_str() {
        "(prefers-color-scheme:dark)" | "screenand(prefers-color-scheme:dark)" => Some(dark),
        "(prefers-color-scheme:light)" | "screenand(prefers-color-scheme:light)" => Some(!dark),
        "screen" | "all" => Some(true),
        _ => None,
    }
}

/// The selector's specificity, counting `:is()` and `:not()` by their arguments and
/// `:where()` as nothing.
fn specificity(selector: &str) -> Specificity {
    let mut total = (0, 0, 0);
    let chars: Vec<char> = selector.chars().collect();
    let mut i = 0;
    let add = |total: &mut Specificity, s: Specificity| {
        total.0 += s.0;
        total.1 += s.1;
        total.2 += s.2;
    };
    while i < chars.len() {
        match chars[i] {
            '#' => {
                total.0 += 1;
                i += 1;
                while i < chars.len() && is_name(chars[i]) {
                    i += 1;
                }
            }
            '.' => {
                total.1 += 1;
                i += 1;
                while i < chars.len() && is_name(chars[i]) {
                    i += 1;
                }
            }
            '[' => {
                total.1 += 1;
                while i < chars.len() && chars[i] != ']' {
                    i += 1;
                }
                i += 1;
            }
            ':' => {
                let element = chars.get(i + 1) == Some(&':');
                i += if element { 2 } else { 1 };
                let start = i;
                while i < chars.len() && is_name(chars[i]) {
                    i += 1;
                }
                let name: String = chars[start..i].iter().collect();
                if chars.get(i) == Some(&'(') {
                    let open = i + 1;
                    let mut depth = 1;
                    i += 1;
                    while i < chars.len() && depth > 0 {
                        match chars[i] {
                            '(' => depth += 1,
                            ')' => depth -= 1,
                            _ => {}
                        }
                        i += 1;
                    }
                    let inner: String = chars[open..i.saturating_sub(1)].iter().collect();
                    match name.as_str() {
                        "where" => {}
                        "is" | "not" | "has" | "matches" => {
                            let max = split_top(&inner, ',')
                                .iter()
                                .map(|s| specificity(s))
                                .max()
                                .unwrap_or((0, 0, 0));
                            add(&mut total, max);
                        }
                        _ if element => total.2 += 1,
                        _ => total.1 += 1,
                    }
                } else if element {
                    total.2 += 1;
                } else {
                    total.1 += 1;
                }
            }
            c if c.is_ascii_alphabetic() => {
                total.2 += 1;
                while i < chars.len() && is_name(chars[i]) {
                    i += 1;
                }
            }
            _ => i += 1,
        }
    }
    total
}

fn is_name(c: char) -> bool {
    c.is_alphanumeric() || c == '-' || c == '_'
}

/// `text` split on `separator` outside parentheses and brackets.
fn split_top(text: &str, separator: char) -> Vec<String> {
    let mut parts = Vec::new();
    let mut depth = 0i32;
    let mut current = String::new();
    for c in text.chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth -= 1,
            _ => {}
        }
        if c == separator && depth == 0 {
            parts.push(std::mem::take(&mut current));
        } else {
            current.push(c);
        }
    }
    parts.push(current);
    parts
}

/// Whether a compound selector targets `<html>` in this appearance, or the app sidebar.
fn scope_of(selector: &str, dark: bool) -> Option<Scope> {
    let selector = selector.trim();
    let parts: Vec<&str> = selector.split_whitespace().collect();
    let (root, scope) = match parts.as_slice() {
        [root] => (*root, Scope::Root),
        [root, "[data-app-sidebar]"] => (*root, Scope::AppSidebar),
        _ if selector == "[data-app-sidebar]" => ("", Scope::AppSidebar),
        _ => return None,
    };
    if root == "[data-app-sidebar]" {
        return Some(Scope::AppSidebar);
    }
    // Strip what every root carries in the native client: the element, `:root`, and the
    // theme id marker the active palette sets.
    let mut rest = root.to_owned();
    for token in ["html", ":root"] {
        if let Some(stripped) = rest.strip_prefix(token) {
            rest = stripped.to_owned();
        }
    }
    let mut dark_only = false;
    let mut light_only = false;
    let mut cursor = rest.as_str();
    while !cursor.is_empty() {
        if let Some(after) = cursor.strip_prefix(":root") {
            cursor = after;
        } else if let Some(after) = cursor.strip_prefix(".dark") {
            dark_only = true;
            cursor = after;
        } else if let Some(after) = cursor
            .strip_prefix(":not(.dark)")
            .or_else(|| cursor.strip_prefix(".light"))
        {
            light_only = true;
            cursor = after;
        } else if cursor.starts_with("[data-theme-id") {
            let end = cursor.find(']')?;
            cursor = &cursor[end + 1..];
        } else {
            cursor = cursor.strip_prefix(":not([data-theme-id=\"\"])")?;
        }
    }
    if (dark_only && !dark) || (light_only && dark) {
        return None;
    }
    Some(scope)
}

impl Sheet {
    /// Reads `css` for `dark` or light.
    pub fn parse(css: &str, dark: bool) -> Self {
        let mut sheet = Sheet::default();
        sheet.read(&strip_comments(css), dark);
        sheet
    }

    fn read(&mut self, mut text: &str, dark: bool) {
        loop {
            text = text.trim_start();
            if text.is_empty() {
                return;
            }
            let Some(open) = text.find(['{', ';']) else {
                return;
            };
            let prelude = text[..open].trim();
            if text.as_bytes()[open] == b';' {
                // `@import`, `@charset`, `@layer a, b;` and stray text carry no declarations.
                text = &text[open + 1..];
                continue;
            }
            let (body, rest) = block(&text[open + 1..]);
            text = rest;
            if let Some(at) = prelude.strip_prefix('@') {
                let (name, condition) = at.split_once(char::is_whitespace).unwrap_or((at, ""));
                match name.to_ascii_lowercase().as_str() {
                    "media" if media_holds(condition, dark) == Some(true) => self.read(body, dark),
                    "layer" | "supports" | "scope" => self.read(body, dark),
                    _ => {}
                }
                continue;
            }
            let selectors: Vec<(Scope, Specificity)> = split_top(prelude, ',')
                .iter()
                .filter_map(|s| scope_of(s, dark).map(|scope| (scope, specificity(s))))
                .collect();
            if selectors.is_empty() {
                continue;
            }
            for declaration in split_top(body, ';') {
                let Some((name, value)) = declaration.split_once(':') else {
                    continue;
                };
                let name = name.trim();
                if !name.starts_with("--") {
                    continue;
                }
                let value = value.trim();
                let (value, important) = match value.strip_suffix("!important") {
                    Some(value) => (value.trim(), true),
                    None => (value, false),
                };
                for (scope, specificity) in &selectors {
                    self.declarations.push(Declaration {
                        name: name.to_owned(),
                        value: value.to_owned(),
                        important,
                        scope: *scope,
                        specificity: *specificity,
                    });
                }
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.declarations.is_empty()
    }

    /// The winning value of `name` in `scope` over a rule of `against` specificity.
    fn winning(&self, name: &str, scope: Scope, against: Option<Specificity>) -> Option<&Declaration> {
        let candidates: Vec<&Declaration> = self
            .declarations
            .iter()
            .filter(|d| d.name == name && d.scope == scope)
            .filter(|d| d.important || against.is_some_and(|against| d.specificity >= against))
            .collect();
        // Important declarations win over normal ones; within each, the later wins.
        candidates
            .iter()
            .rev()
            .find(|d| d.important)
            .or(candidates.last())
            .copied()
    }

    /// `var(--x, fallback)` against the sheet's root properties, then `known`.
    fn resolve(&self, value: &str, known: &dyn Fn(&str) -> Option<Css>, depth: u8) -> Option<Css> {
        let value = value.trim();
        if depth > 8 {
            return None;
        }
        if let Some(inner) = value.strip_prefix("var(").and_then(|v| v.strip_suffix(')')) {
            let (name, fallback) = match inner.split_once(',') {
                Some((name, fallback)) => (name.trim(), Some(fallback.trim())),
                None => (inner.trim(), None),
            };
            let own = self
                .declarations
                .iter()
                .rfind(|d| d.name == name && d.scope == Scope::Root)
                .and_then(|d| self.resolve(&d.value, known, depth + 1));
            return own
                .or_else(|| known(name))
                .or_else(|| fallback.and_then(|f| self.resolve(f, known, depth + 1)));
        }
        if let Some(inner) = value.strip_prefix("color-mix(").and_then(|v| v.strip_suffix(')')) {
            let parts = split_top(inner, ',');
            let [space, a, b] = parts.as_slice() else {
                return None;
            };
            let side = |part: &str| -> Option<(Css, Option<f64>)> {
                let part = part.trim();
                let (color, percent) = match part.rsplit_once(char::is_whitespace) {
                    Some((color, p)) if p.ends_with('%') => {
                        (color, p.trim_end_matches('%').parse::<f64>().ok().map(|p| p / 100.))
                    }
                    _ => (part, None),
                };
                Some((self.resolve(color, known, depth + 1)?, percent))
            };
            let ((a, pa), (b, pb)) = (side(a)?, side(b)?);
            let p = pa.or(pb.map(|pb| 1. - pb)).unwrap_or(0.5);
            return match space.trim() {
                "in srgb" => Some(mix_srgb(a, p, b)),
                "in oklab" => Some(mix_oklab(a, p, b)),
                _ => None,
            };
        }
        color::parse(value).map(|c| c.painted())
    }
}

/// `APP_THEME_VARIABLES`: a role's custom property.
fn role_variable(role: &str) -> String {
    if role == "terminalSelection" {
        return "--app-theme-terminal-selection-background".into();
    }
    let mut name = String::from("--app-theme-");
    for c in role.chars() {
        if c.is_ascii_uppercase() {
            name.push('-');
            name.push(c.to_ascii_lowercase());
        } else {
            name.push(c);
        }
    }
    name
}

/// Overrides the palette's roles that an `!important` root declaration names.
pub fn apply_roles(sheet: &Sheet, colors: &mut ThemeColors) {
    let current = *colors;
    let known = move |name: &str| {
        ROLE_NAMES
            .iter()
            .find(|role| role_variable(role) == name)
            .and_then(|role| current.role(role))
            .map(|c| c.painted())
    };
    for role in ROLE_NAMES {
        let variable = role_variable(role);
        let Some(declaration) = sheet.winning(&variable, Scope::Root, None) else {
            continue;
        };
        if let (Some(value), Some(slot)) = (
            sheet.resolve(&declaration.value, &known, 0).and_then(|css| color::parse(&css_text(css))),
            colors.role_mut(role),
        ) {
            *slot = value;
        }
    }
}

fn css_text(css: Css) -> String {
    format!(
        "rgb({} {} {} / {})",
        (css.r * 255.).round(),
        (css.g * 255.).round(),
        (css.b * 255.).round(),
        css.a
    )
}

/// The specificity of the `index.css` rule that sets the semantic tokens.
fn token_specificity(themed: bool, dark: bool, scope: Scope) -> Specificity {
    match (themed, scope) {
        // `html[data-theme-id]:not([data-theme-id=""])`, `html[data-theme-id] [data-app-sidebar]`.
        (true, Scope::Root) => (0, 2, 1),
        (true, Scope::AppSidebar) => (0, 2, 1),
        // `:root` and `[data-app-sidebar]`, their `@variant dark` one class higher.
        (false, _) if dark => (0, 2, 0),
        (false, _) => (0, 1, 0),
    }
}

/// Overrides the semantic tokens the sheet's root and app sidebar declarations win.
pub fn apply_tokens(sheet: &Sheet, themed: bool, tokens: &mut Tokens) {
    if sheet.is_empty() {
        return;
    }
    let snapshot = *tokens;
    let known = move |name: &str| root_slot(&mut snapshot.clone(), name).map(|slot| *slot);
    let dark = tokens.dark;
    let root = token_specificity(themed, dark, Scope::Root);
    for name in ROOT_TOKENS {
        if let Some(declaration) = sheet.winning(name, Scope::Root, Some(root))
            && let Some(value) = sheet.resolve(&declaration.value, &known, 0)
            && let Some(slot) = root_slot(tokens, name)
        {
            *slot = value;
        }
    }
    let sidebar = token_specificity(themed, dark, Scope::AppSidebar);
    for name in SIDEBAR_TOKENS {
        if let Some(declaration) = sheet.winning(name, Scope::AppSidebar, Some(sidebar))
            && let Some(value) = sheet.resolve(&declaration.value, &known, 0)
            && let Some(slot) = sidebar_slot(tokens, name)
        {
            *slot = value;
        }
    }
}

const ROOT_TOKENS: [&str; 46] = [
    "--background",
    "--foreground",
    "--card",
    "--popover",
    "--popover-foreground",
    "--surface-raised",
    "--primary",
    "--primary-foreground",
    "--secondary",
    "--secondary-foreground",
    "--muted",
    "--muted-foreground",
    "--placeholder",
    "--secondary-label",
    "--icon-muted",
    "--accent",
    "--accent-foreground",
    "--message-surface",
    "--message-foreground",
    "--error",
    "--destructive",
    "--error-foreground",
    "--destructive-foreground",
    "--warning",
    "--warning-foreground",
    "--info-foreground",
    "--success-foreground",
    "--border",
    "--input",
    "--ring",
    "--code-background",
    "--code-foreground",
    "--terminal-background",
    "--terminal-foreground",
    "--terminal-cursor",
    "--terminal-selection-background",
    "--sidebar",
    "--sidebar-foreground",
    "--sidebar-muted-foreground",
    "--sidebar-control-surface",
    "--sidebar-row-hover",
    "--sidebar-row-active",
    "--sidebar-row-selected",
    "--sidebar-border",
    "--sidebar-stage-fade",
    "--sidebar-icon-color",
];

fn sidebar_part<'a>(sidebar: &'a mut SidebarTokens, name: &str) -> Option<&'a mut Css> {
    Some(match name {
        "--sidebar" => &mut sidebar.bg,
        "--sidebar-foreground" => &mut sidebar.foreground,
        "--sidebar-muted-foreground" => &mut sidebar.muted_foreground,
        "--sidebar-control-surface" => &mut sidebar.control,
        "--sidebar-row-hover" => &mut sidebar.row_hover,
        "--sidebar-row-active" => &mut sidebar.row_active,
        "--sidebar-row-selected" => &mut sidebar.row_selected,
        "--sidebar-border" => &mut sidebar.border,
        "--sidebar-stage-fade" => &mut sidebar.stage_fade,
        _ => return None,
    })
}

fn root_slot<'a>(tokens: &'a mut Tokens, name: &str) -> Option<&'a mut Css> {
    Some(match name {
        "--background" => &mut tokens.background,
        "--foreground" => &mut tokens.foreground,
        "--card" => &mut tokens.card,
        "--popover" => &mut tokens.popover,
        "--popover-foreground" => &mut tokens.popover_foreground,
        "--surface-raised" => &mut tokens.surface_raised,
        "--primary" => &mut tokens.primary,
        "--primary-foreground" => &mut tokens.primary_foreground,
        "--secondary" => &mut tokens.secondary,
        "--secondary-foreground" => &mut tokens.secondary_foreground,
        "--muted" => &mut tokens.muted,
        "--muted-foreground" => &mut tokens.muted_foreground,
        "--placeholder" => &mut tokens.placeholder,
        "--secondary-label" => &mut tokens.secondary_label,
        "--icon-muted" => &mut tokens.icon_muted,
        "--accent" => &mut tokens.accent,
        "--accent-foreground" => &mut tokens.accent_foreground,
        "--message-surface" => &mut tokens.message_surface,
        "--message-foreground" => &mut tokens.message_foreground,
        "--error" | "--destructive" => &mut tokens.error,
        "--error-foreground" | "--destructive-foreground" => &mut tokens.error_foreground,
        "--warning" => &mut tokens.warning,
        "--warning-foreground" => &mut tokens.warning_foreground,
        "--info-foreground" => &mut tokens.info_foreground,
        "--success-foreground" => &mut tokens.success_foreground,
        "--border" => &mut tokens.border,
        "--input" => &mut tokens.input,
        "--ring" => &mut tokens.ring,
        "--code-background" => &mut tokens.code_background,
        "--code-foreground" => &mut tokens.code_foreground,
        "--terminal-background" => &mut tokens.terminal_background,
        "--terminal-foreground" => &mut tokens.terminal_foreground,
        "--terminal-cursor" => &mut tokens.terminal_cursor,
        "--terminal-selection-background" => &mut tokens.terminal_selection,
        "--sidebar-icon-color" => &mut tokens.sidebar_icon,
        other => return sidebar_part(&mut tokens.nav, other),
    })
}

const SIDEBAR_TOKENS: [&str; 14] = [
    "--foreground",
    "--muted-foreground",
    "--secondary-label",
    "--accent",
    "--sidebar",
    "--sidebar-foreground",
    "--sidebar-muted-foreground",
    "--sidebar-control-surface",
    "--sidebar-row-hover",
    "--sidebar-row-active",
    "--sidebar-row-selected",
    "--sidebar-border",
    "--sidebar-stage-fade",
    "--sidebar-edge",
];

fn sidebar_slot<'a>(tokens: &'a mut Tokens, name: &str) -> Option<&'a mut Css> {
    Some(match name {
        "--foreground" => &mut tokens.sidebar_text,
        "--muted-foreground" => &mut tokens.sidebar_muted_text,
        "--secondary-label" => &mut tokens.sidebar_secondary_label,
        "--accent" => &mut tokens.sidebar_accent,
        "--sidebar-edge" => &mut tokens.sidebar_edge,
        other => return sidebar_part(&mut tokens.app_sidebar, other),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::palette::{self, Appearance};

    fn hex(css: Css) -> String {
        css.hex()
    }

    #[test]
    fn root_tokens_need_the_specificity_index_css_gives_them() {
        let base = palette::tokens(None, Appearance::Light);
        let mut tokens = base;
        apply_tokens(&Sheet::parse(":root { --background: #ff0000; }", false), false, &mut tokens);
        assert_eq!(hex(tokens.background), "#ff0000");
        // A themed palette sets its tokens at `html[data-theme-id]:not([data-theme-id=""])`.
        let mut themed = base;
        apply_tokens(&Sheet::parse(":root { --background: #ff0000; }", false), true, &mut themed);
        assert_eq!(themed.background, base.background);
        apply_tokens(
            &Sheet::parse(":root { --background: #ff0000 !important; }", false),
            true,
            &mut themed,
        );
        assert_eq!(hex(themed.background), "#ff0000");
        let mut specific = base;
        apply_tokens(
            &Sheet::parse("html[data-theme-id]:not([data-theme-id=\"\"]) { --primary: rgb(0 128 0); }", false),
            true,
            &mut specific,
        );
        assert_eq!(hex(specific.primary), "#008000");
    }

    #[test]
    fn appearance_selectors_pick_their_mode() {
        let css = ":root.dark { --border: #111111; } :root:not(.dark) { --border: #eeeeee; }";
        let mut light = palette::tokens(None, Appearance::Light);
        apply_tokens(&Sheet::parse(css, false), false, &mut light);
        assert_eq!(hex(light.border), "#eeeeee");
        let mut dark = palette::tokens(None, Appearance::Dark);
        apply_tokens(&Sheet::parse(css, true), false, &mut dark);
        assert_eq!(hex(dark.border), "#111111");
        // A bare `.dark` loses to the stock dark block, `:root:is(.dark, .dark *)`.
        let base = palette::tokens(None, Appearance::Dark);
        let mut bare = base;
        apply_tokens(&Sheet::parse(".dark { --border: #111111; }", true), false, &mut bare);
        assert_eq!(bare.border, base.border);
        let media = "@media (prefers-color-scheme: dark) { :root:is(.dark) { --ring: #123456; } }";
        let mut light = palette::tokens(None, Appearance::Light);
        apply_tokens(&Sheet::parse(media, false), false, &mut light);
        assert_ne!(hex(light.ring), "#123456");
    }

    #[test]
    fn variables_and_mixes_resolve() {
        let css = ":root { --brand: #0000ff; --primary: var(--brand); --accent: color-mix(in srgb, var(--brand) 50%, #ffffff); --muted: var(--missing, #222222); }";
        let mut tokens = palette::tokens(None, Appearance::Light);
        apply_tokens(&Sheet::parse(css, false), false, &mut tokens);
        assert_eq!(hex(tokens.primary), "#0000ff");
        assert_eq!(hex(tokens.accent), "#8080ff");
        assert_eq!(hex(tokens.muted), "#222222");
    }

    #[test]
    fn element_styles_and_other_scopes_are_skipped() {
        let css = "/* x */ [data-slot=\"button\"] { --background: red; border-radius: 0; } .chat-markdown { --foreground: red; } @import url(x.css); @keyframes k { from { --background: red; } }";
        assert!(Sheet::parse(css, false).is_empty());
    }

    #[test]
    fn important_roles_override_the_palette_before_tokens_derive() {
        let mut colors = palette::default_colors(Appearance::Light);
        let before = colors;
        apply_roles(&Sheet::parse(":root { --app-theme-canvas: #ff0000; }", false), &mut colors);
        assert_eq!(colors, before);
        apply_roles(
            &Sheet::parse(":root { --app-theme-canvas: #ff0000 !important; }", false),
            &mut colors,
        );
        assert_eq!(colors.canvas.painted().hex(), "#ff0000");
    }

    #[test]
    fn the_app_sidebar_scope_reaches_its_own_tokens() {
        let mut tokens = palette::tokens(None, Appearance::Light);
        let root_sidebar = tokens.nav.bg;
        apply_tokens(
            &Sheet::parse("[data-app-sidebar] { --sidebar: #010203; }", false),
            false,
            &mut tokens,
        );
        assert_eq!(hex(tokens.app_sidebar.bg), "#010203");
        assert_eq!(tokens.nav.bg, root_sidebar);
    }

    #[test]
    fn specificity_counts_like_the_browser() {
        assert_eq!(specificity(":root"), (0, 1, 0));
        assert_eq!(specificity("html[data-theme-id]:not([data-theme-id=\"\"])"), (0, 2, 1));
        assert_eq!(specificity(":root:is(.dark, .dark *)"), (0, 2, 0));
        assert_eq!(specificity(":where(.dark) html"), (0, 0, 1));
    }
}
