//! Typography (`appearanceFonts.ts`, `applyAppearanceFontVariables`): the interface, prompt,
//! code and terminal fonts the device picked, and what paints with them. An empty family is
//! the built-in default.

use crate::prefs::Prefs;
use gpui_kit::component::Theme;
use gpui_kit::*;
use serde_json::Value;

pub const DEFAULT_INTERFACE_SIZE: f32 = 16.;
pub const DEFAULT_PROMPT_SIZE: f32 = 14.;
pub const DEFAULT_CODE_SIZE: f32 = 13.;
pub const DEFAULT_TERMINAL_SIZE: f32 = 12.;
pub const INTERFACE_SIZES: (u32, u32) = (12, 20);
pub const PROMPT_SIZES: (u32, u32) = (12, 20);
pub const CODE_SIZES: (u32, u32) = (10, 18);
pub const TERMINAL_SIZES: (u32, u32) = (8, 20);

/// The bundled interface face (`"Inter Variable"` in the web's stack).
pub const DEFAULT_SANS: &str = "Inter";

/// `DEFAULT_CODE_FONT_STACK`'s face on this platform.
pub fn default_mono() -> &'static str {
    if cfg!(target_os = "macos") {
        "Menlo"
    } else {
        "Liberation Mono"
    }
}

/// `t3code:typography-advanced`: separate prompt, code and terminal fonts.
pub const ADVANCED_KEY: &str = "typographyAdvanced";

#[derive(Clone, Debug, PartialEq)]
pub struct Fonts {
    pub sans: String,
    pub code: String,
    pub composer: String,
    pub terminal: String,
    pub size_interface: f32,
    pub size_prompt: f32,
    pub size_code: f32,
    pub size_terminal: f32,
    pub separate: bool,
}

impl Global for Fonts {}

impl Default for Fonts {
    fn default() -> Self {
        Self::read(&Prefs::default())
    }
}

fn clamp(value: Option<&Value>, (min, max): (u32, u32), fallback: f32) -> f32 {
    value
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite())
        .map(|v| (v.round() as f32).clamp(min as f32, max as f32))
        .unwrap_or(fallback)
}

impl Fonts {
    pub fn read(prefs: &Prefs) -> Self {
        let text = |key: &str| {
            prefs
                .client
                .get(key)
                .and_then(Value::as_str)
                .map(|s| s.trim().to_owned())
                .unwrap_or_default()
        };
        Self {
            sans: text("fontFamilySans"),
            code: text("fontFamilyCode"),
            composer: text("fontFamilyComposer"),
            terminal: text("fontFamilyTerminal"),
            size_interface: clamp(
                prefs.client.get("fontSizeInterface"),
                INTERFACE_SIZES,
                DEFAULT_INTERFACE_SIZE,
            ),
            size_prompt: clamp(
                prefs.client.get("fontSizePrompt"),
                PROMPT_SIZES,
                DEFAULT_PROMPT_SIZE,
            ),
            size_code: clamp(prefs.client.get("fontSizeCode"), CODE_SIZES, DEFAULT_CODE_SIZE),
            size_terminal: clamp(
                prefs.client.get("fontSizeTerminal"),
                TERMINAL_SIZES,
                DEFAULT_TERMINAL_SIZE,
            ),
            separate: prefs.client.get(ADVANCED_KEY) == Some(&Value::Bool(true)),
        }
    }

    /// `--font-sans`.
    pub fn sans_family(&self) -> SharedString {
        first(&self.sans).unwrap_or(DEFAULT_SANS).to_owned().into()
    }

    /// `--font-mono`.
    pub fn code_family(&self) -> SharedString {
        first(&self.code).unwrap_or(default_mono()).to_owned().into()
    }

    /// `--font-composer`: its own font only while typography is split.
    pub fn composer_family(&self) -> SharedString {
        match self.separate.then(|| first(&self.composer)).flatten() {
            Some(family) => family.to_owned().into(),
            None => self.sans_family(),
        }
    }

    /// Interface size (`html { font-size }`): the window zooms by it, as every rem-based size
    /// on the web grows with the root font.
    pub fn zoom(&self) -> f32 {
        self.size_interface / DEFAULT_INTERFACE_SIZE
    }

    /// A size the web sets in `px`, which the root font leaves alone: the window's zoom is
    /// divided back out.
    fn unzoomed(&self, size: f32) -> f32 {
        size / self.zoom()
    }

    /// `--font-size-prompt`: `text-sm` (which scales with the interface) unless typography is
    /// split, when it is the prompt's own pixel size.
    pub fn prompt_size(&self) -> f32 {
        if self.separate {
            self.unzoomed(self.size_prompt)
        } else {
            14.
        }
    }

    /// `--font-size-code`: code blocks in chat and previews, in pixels.
    pub fn code_size(&self) -> f32 {
        self.unzoomed(self.size_code)
    }

    /// `resolveTerminalFontPreference`: the code font unless typography is split.
    pub fn terminal_family(&self) -> Option<String> {
        let family = if self.separate {
            &self.terminal
        } else {
            &self.code
        };
        first(family).map(str::to_owned)
    }

    /// `resolveTerminalFontSizePreference`, in pixels.
    pub fn terminal_size(&self) -> f32 {
        self.unzoomed(if self.separate {
            self.size_terminal
        } else {
            self.size_code
        })
    }
}

/// The first family of a comma-separated list, unquoted.
fn first(list: &str) -> Option<&str> {
    list.split(',')
        .map(|name| name.trim().trim_matches(|c| c == '"' || c == '\''))
        .find(|name| !name.is_empty())
}

pub fn get(cx: &App) -> Fonts {
    cx.try_global::<Fonts>().cloned().unwrap_or_default()
}

/// Writes the fonts into gpui-component's theme (after a palette repaint, which resets them).
pub fn paint(cx: &mut App) {
    let fonts = match cx.try_global::<crate::state::Stores>() {
        Some(stores) => Fonts::read(&stores.prefs.read(cx).prefs),
        None => get(cx),
    };
    Theme::update(cx, |theme| {
        theme.font_family = fonts.sans_family();
        theme.mono_font_family = fonts.code_family();
    });
    cx.set_global(fonts);
}

/// Repaints when the device's typography changed.
pub fn refresh(cx: &mut App) {
    let Some(stores) = cx.try_global::<crate::state::Stores>() else {
        return;
    };
    let fonts = Fonts::read(&stores.prefs.read(cx).prefs);
    if cx.try_global::<Fonts>() == Some(&fonts) {
        return;
    }
    paint(cx);
    cx.refresh_windows();
}

/// `isMonospaceFamily`: the same advance for narrow and wide glyphs.
pub fn is_monospace(family: &str, cx: &App) -> bool {
    let text = cx.text_system();
    let font = gpui_kit::font(SharedString::from(family.to_owned()));
    let id = text.resolve_font(&font);
    let size = px(32.);
    let advances: Vec<f32> = ['i', 'M', 'W', '0', '@', '#', '.']
        .into_iter()
        .filter_map(|c| text.advance(id, size, c).ok())
        .map(|a| f32::from(a.width))
        .collect();
    let Some(reference) = advances.first().copied().filter(|a| *a > 0.) else {
        return true;
    };
    advances.iter().all(|a| (a - reference).abs() < 0.01)
}

/// The families installed on this machine, sorted, without dot-prefixed system faces
/// (`queryInstalledFontFamilies`).
pub fn installed(cx: &App) -> Vec<String> {
    let mut names = cx.text_system().all_font_names();
    names.retain(|name| !name.starts_with('.'));
    names.sort_by_key(|name| name.to_lowercase());
    names.dedup();
    names
}

#[cfg(test)]
mod tests {
    use super::{ADVANCED_KEY, DEFAULT_CODE_SIZE, DEFAULT_SANS, Fonts, Prefs};
    use serde_json::json;

    #[test]
    fn fonts_fall_back_to_the_defaults() {
        let mut prefs = Prefs::default();
        let fonts = Fonts::read(&prefs);
        assert_eq!(fonts.sans_family().as_ref(), DEFAULT_SANS);
        assert_eq!(fonts.terminal_size(), DEFAULT_CODE_SIZE);
        assert_eq!(fonts.prompt_size(), 14.);
        prefs.client.insert("fontFamilyCode".into(), json!(" \"Fira Code\", mono"));
        prefs.client.insert("fontSizeInterface".into(), json!(40));
        prefs.client.insert("fontFamilyComposer".into(), json!("Serif"));
        let fonts = Fonts::read(&prefs);
        assert_eq!(fonts.code_family().as_ref(), "Fira Code");
        assert_eq!(fonts.size_interface, 20.);
        // Pixel sizes hold still while the interface zooms.
        assert_eq!(fonts.zoom(), 1.25);
        assert_eq!(fonts.code_size() * fonts.zoom(), DEFAULT_CODE_SIZE);
        assert_eq!(fonts.prompt_size(), 14.);
        assert_eq!(fonts.terminal_family().as_deref(), Some("Fira Code"));
        assert_eq!(fonts.composer_family().as_ref(), DEFAULT_SANS);
        prefs.client.insert(ADVANCED_KEY.into(), json!(true));
        assert_eq!(Fonts::read(&prefs).composer_family().as_ref(), "Serif");
        assert_eq!(Fonts::read(&prefs).terminal_family(), None);
    }
}
