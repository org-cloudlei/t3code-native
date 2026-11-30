//! Code colors and language icons for fenced code: the web's `t3-light` (pierre-light darkened in
//! `apps/web/src/lib/readableSyntaxTheme.ts`) and `pierre-dark` Highlights palettes, keyed by the
//! Zed capture names both they and gpui-component's tree-sitter queries use, and the Pierre file
//! icons `MarkdownCodeBlock` shows for a fence's language.

use gpui_kit::base::input::{HighlightStyleResolver, Rope};
use gpui_kit::component::highlighter::SyntaxHighlighter;
use gpui_kit::{FontStyle, FontWeight, HighlightStyle, Hsla, SharedString, rgb};
use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::rc::Rc;

const PLAIN: u8 = 0;
const BOLD: u8 = 1;
const ITALIC: u8 = 2;

/// `(capture, t3-light, pierre-dark, style)`, generated from `@pierre/diffs`' resolved themes.
const SYNTAX: &[(&str, Option<u32>, Option<u32>, u8)] = &[
    ("comment", Some(0x5c5c5c), Some(0x737373), PLAIN),
    ("comment.doc", Some(0x5c5c5c), Some(0x737373), PLAIN),
    ("string", Some(0x106a2b), Some(0x5ecc71), PLAIN),
    ("string.escape", Some(0x0b685b), Some(0x61d5c0), PLAIN),
    ("string.regex", Some(0x0d6971), Some(0x64d1db), PLAIN),
    ("string.special", Some(0x0b685b), Some(0x61d5c0), PLAIN),
    (
        "string.special.symbol",
        Some(0x735b02),
        Some(0xffd452),
        PLAIN,
    ),
    ("number", Some(0x0b5267), Some(0x68cdf2), PLAIN),
    ("constant", Some(0x735b02), Some(0xffd452), PLAIN),
    ("boolean", Some(0x0b5267), Some(0x68cdf2), PLAIN),
    ("keyword", Some(0xb12251), Some(0xff678d), PLAIN),
    ("keyword.operator", Some(0x006781), Some(0x08c0ef), PLAIN),
    ("function", Some(0x693acf), Some(0x9d6afb), PLAIN),
    ("function.method", Some(0x693acf), Some(0x9d6afb), PLAIN),
    ("function.builtin", Some(0x693acf), Some(0x9d6afb), PLAIN),
    (
        "function.special.definition",
        Some(0x693acf),
        Some(0x9d6afb),
        PLAIN,
    ),
    ("function.call", Some(0x693acf), Some(0x9d6afb), PLAIN),
    ("type", Some(0x912ba7), Some(0xd568ea), PLAIN),
    ("type.builtin", Some(0x912ba7), Some(0xd568ea), PLAIN),
    ("constructor", Some(0x912ba7), Some(0xd568ea), PLAIN),
    ("variable", Some(0x8f4e17), Some(0xffa359), PLAIN),
    ("variable.builtin", Some(0x7e540e), Some(0xffab16), PLAIN),
    ("variable.member", Some(0x8f4e17), Some(0xffa359), PLAIN),
    ("variable.parameter", Some(0x4b4b4b), Some(0xa3a3a3), PLAIN),
    ("variable.special", Some(0x7e540e), Some(0xffab16), PLAIN),
    ("property", Some(0x8f4e17), Some(0xffa359), PLAIN),
    ("property.css", Some(0x00609f), Some(0x009fff), PLAIN),
    ("property.definition", Some(0x00609f), Some(0x009fff), PLAIN),
    ("property_name", Some(0x00609f), Some(0x009fff), PLAIN),
    ("value", Some(0x0b5267), Some(0x68cdf2), PLAIN),
    ("constant.css", Some(0x735b02), Some(0xffd452), PLAIN),
    ("string.plain", Some(0x0b5267), Some(0x68cdf2), PLAIN),
    ("plain_value", Some(0x0b5267), Some(0x68cdf2), PLAIN),
    ("tag.css", Some(0xa43d23), Some(0xff855e), PLAIN),
    ("tag_name", Some(0xa43d23), Some(0xff855e), PLAIN),
    ("class", Some(0x0e6944), Some(0x60d199), PLAIN),
    ("class_name", Some(0x0e6944), Some(0x60d199), PLAIN),
    ("selector.class", Some(0x0e6944), Some(0x60d199), PLAIN),
    ("selector.id", Some(0x693acf), Some(0x9d6afb), PLAIN),
    ("id_name", Some(0x693acf), Some(0x9d6afb), PLAIN),
    ("selector.pseudo", Some(0x006781), Some(0x08c0ef), PLAIN),
    (
        "pseudo_class_selector",
        Some(0x006781),
        Some(0x08c0ef),
        PLAIN,
    ),
    (
        "pseudo_element_selector",
        Some(0x006781),
        Some(0x08c0ef),
        PLAIN,
    ),
    ("keyword.directive", Some(0xb12251), Some(0xff678d), PLAIN),
    (
        "keyword.control.at-rule",
        Some(0xb12251),
        Some(0xff678d),
        PLAIN,
    ),
    ("at_keyword", Some(0xb12251), Some(0xff678d), PLAIN),
    ("variable.scss", Some(0x8f4e17), Some(0xffa359), PLAIN),
    ("variable.css", Some(0x8f4e17), Some(0xffa359), PLAIN),
    ("property.custom", Some(0x8f4e17), Some(0xffa359), PLAIN),
    ("unit", Some(0x0b5267), Some(0x68cdf2), PLAIN),
    ("number.unit", Some(0x0b5267), Some(0x68cdf2), PLAIN),
    ("color", Some(0x735b02), Some(0xffd452), PLAIN),
    ("constant.color", Some(0x735b02), Some(0xffd452), PLAIN),
    ("keyword.important", Some(0xb12251), Some(0xff678d), PLAIN),
    ("variable.language", Some(0x7e540e), Some(0xffab16), PLAIN),
    ("this", Some(0x7e540e), Some(0xffab16), PLAIN),
    ("self", Some(0x7e540e), Some(0xffab16), PLAIN),
    ("type.class", Some(0x912ba7), Some(0xd568ea), PLAIN),
    ("property.object", Some(0x8f4e17), Some(0xffa359), PLAIN),
    ("property_identifier", Some(0x8f4e17), Some(0xffa359), PLAIN),
    (
        "shorthand_property_identifier",
        Some(0x8f4e17),
        Some(0xffa359),
        PLAIN,
    ),
    (
        "shorthand_property_identifier_pattern",
        Some(0x8f4e17),
        Some(0xffa359),
        PLAIN,
    ),
    ("method_definition", Some(0x693acf), Some(0x9d6afb), PLAIN),
    (
        "function.method.call",
        Some(0x693acf),
        Some(0x9d6afb),
        PLAIN,
    ),
    ("string.template", Some(0x106a2b), Some(0x5ecc71), PLAIN),
    ("template_string", Some(0x106a2b), Some(0x5ecc71), PLAIN),
    ("tag.jsx", Some(0xa43d23), Some(0xff855e), PLAIN),
    ("tag.component", Some(0x912ba7), Some(0xd568ea), PLAIN),
    ("punctuation", Some(0x4b4b4b), Some(0x636363), PLAIN),
    ("punctuation.bracket", Some(0x4b4b4b), Some(0x636363), PLAIN),
    (
        "punctuation.delimiter",
        Some(0x4b4b4b),
        Some(0x636363),
        PLAIN,
    ),
    (
        "punctuation.list_marker",
        Some(0x4b4b4b),
        Some(0x636363),
        PLAIN,
    ),
    ("punctuation.special", Some(0xb12251), Some(0xff678d), PLAIN),
    ("operator", Some(0x006781), Some(0x08c0ef), PLAIN),
    ("tag", Some(0xa43d23), Some(0xff855e), PLAIN),
    ("attribute", Some(0x0e6944), Some(0x60d199), PLAIN),
    ("label", Some(0x7e540e), Some(0xffab16), PLAIN),
    ("namespace", Some(0x7e540e), Some(0xffab16), PLAIN),
    ("decorator", Some(0x0d4c7d), Some(0x69b1ff), PLAIN),
    ("attribute.builtin", Some(0x0d4c7d), Some(0x69b1ff), PLAIN),
    ("embedded", Some(0x0a0a0a), Some(0xfafafa), PLAIN),
    ("preproc", Some(0xb12251), Some(0xff678d), PLAIN),
    ("text.literal", Some(0x106a2b), Some(0x5ecc71), PLAIN),
    ("markup.heading", Some(0xa43d23), Some(0xff855e), BOLD),
    ("markup.bold", Some(0x735b02), Some(0xffd452), BOLD),
    ("markup.italic", Some(0xb12251), Some(0xff678d), ITALIC),
    (
        "markup.strikethrough",
        Some(0x5c5c5c),
        Some(0x737373),
        PLAIN,
    ),
    ("markup.link.url", Some(0x00609f), Some(0x009fff), PLAIN),
    ("markup.link.text", Some(0x693acf), Some(0x9d6afb), PLAIN),
    ("markup.quote", Some(0x5c5c5c), Some(0x737373), ITALIC),
    ("markup.list", Some(0xa43d23), Some(0xff855e), PLAIN),
    (
        "markup.list.numbered",
        Some(0xa43d23),
        Some(0xff855e),
        PLAIN,
    ),
    (
        "markup.list.unnumbered",
        Some(0xa43d23),
        Some(0xff855e),
        PLAIN,
    ),
    ("markup.raw", Some(0x106a2b), Some(0x5ecc71), PLAIN),
    ("markup.raw.inline", Some(0x106a2b), Some(0x5ecc71), PLAIN),
    ("markup.raw.block", Some(0x106a2b), Some(0x5ecc71), PLAIN),
    ("diff.plus", Some(0x0e6944), Some(0x07c480), PLAIN),
    ("diff.minus", Some(0xb3242c), Some(0xff2e3f), PLAIN),
    ("diff.delta", Some(0x735b02), Some(0xffca00), PLAIN),
    ("link_text", Some(0x00609f), Some(0x009fff), PLAIN),
    ("link_uri", Some(0xb12251), Some(0xff678d), PLAIN),
    ("emphasis", None, None, ITALIC),
    ("emphasis.strong", None, None, BOLD),
    ("primary", Some(0x00609f), Some(0x009fff), PLAIN),
    ("title", Some(0xa43d23), Some(0xff855e), BOLD),
    ("predictive", Some(0x5c5c5c), Some(0x636363), ITALIC),
    ("selector", Some(0xa43d23), Some(0xff855e), PLAIN),
    ("enum", Some(0x912ba7), Some(0xd568ea), PLAIN),
    ("hint", Some(0x5c5c5c), Some(0x737373), PLAIN),
    ("variant", Some(0x735b02), Some(0xffd452), PLAIN),
];

/// The `<pre>` foreground of each palette, for text no capture colors.
pub fn foreground(dark: bool) -> Hsla {
    rgb(if dark { 0xfafafa } else { 0x0a0a0a }).into()
}

/// Plain-text fences take the surrounding text color (`index.css`, `[data-language="text" i]`).
pub fn is_plain(lang: &str) -> bool {
    matches!(
        lang.to_ascii_lowercase().as_str(),
        "text" | "txt" | "plain" | "plaintext"
    )
}

struct Palette {
    dark: bool,
}

impl HighlightStyleResolver for Palette {
    fn style(&self, name: &str) -> Option<HighlightStyle> {
        let mut name = name;
        loop {
            if let Some(&(_, light, dark, flags)) = SYNTAX.iter().find(|(key, ..)| *key == name) {
                return Some(HighlightStyle {
                    color: if self.dark { dark } else { light }.map(|c| rgb(c).into()),
                    font_weight: (flags & BOLD != 0).then_some(FontWeight::BOLD),
                    font_style: (flags & ITALIC != 0).then_some(FontStyle::Italic),
                    ..Default::default()
                });
            }
            name = &name[..name.rfind('.')?];
        }
    }
}

/// The palette as an editor's style resolver, for the file editor's code colors.
pub fn resolver(dark: bool) -> std::sync::Arc<dyn HighlightStyleResolver> {
    std::sync::Arc::new(Palette { dark })
}

pub type Highlights = Rc<Vec<(Range<usize>, HighlightStyle)>>;

const MAX_HIGHLIGHTED_BYTES: usize = 256 * 1024;
const MAX_CACHED: usize = 256;

#[derive(Default)]
struct Cache {
    highlighters: HashMap<SharedString, SyntaxHighlighter>,
    results: HashMap<(SharedString, bool, u64), (Highlights, u64)>,
    tick: u64,
}

thread_local! {
    static CACHE: RefCell<Cache> = RefCell::new(Cache::default());
}

/// The highlighted ranges of `code`, cached by content so a streaming reply re-highlights only
/// the block that is still growing.
pub fn highlight(lang: &SharedString, code: &str, dark: bool) -> Highlights {
    if is_plain(lang) || code.is_empty() || code.len() > MAX_HIGHLIGHTED_BYTES {
        return Rc::default();
    }
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    code.hash(&mut hasher);
    let key = (lang.clone(), dark, hasher.finish());
    CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        cache.tick += 1;
        let tick = cache.tick;
        if let Some((highlights, used)) = cache.results.get_mut(&key) {
            *used = tick;
            return highlights.clone();
        }
        let lowered = SharedString::from(lang.to_ascii_lowercase());
        let highlighter = cache
            .highlighters
            .entry(lowered.clone())
            .or_insert_with(|| SyntaxHighlighter::new(&lowered));
        highlighter.update(None, &Rope::from(code), None);
        let mut styles: Vec<_> = highlighter
            .styles(&(0..code.len()), &Palette { dark })
            .into_iter()
            .filter(|(range, style)| !range.is_empty() && *style != HighlightStyle::default())
            .collect();
        styles.sort_by_key(|(range, _)| range.start);
        let highlights = Rc::new(styles);
        if cache.results.len() >= MAX_CACHED {
            let oldest = cache
                .results
                .iter()
                .min_by_key(|(_, (_, used))| *used)
                .map(|(key, _)| key.clone());
            if let Some(oldest) = oldest {
                cache.results.remove(&oldest);
            }
        }
        cache.results.insert(key, (highlights.clone(), tick));
        highlights
    })
}

/// `(fence language, icon, light, dark)`: the languages `hasSpecificPierreIconForFileName` gives
/// an icon, with `PierreEntryIcon`'s token colors.
const LANGUAGE_ICONS: &[(&str, &str, u32, u32)] = &[
    ("ts", "typescript", 0x1a85d4, 0x69b1ff),
    ("typescript", "typescript", 0x1a85d4, 0x69b1ff),
    ("tsx", "react", 0x1ca1c7, 0x68cdf2),
    ("js", "javascript", 0xd5a910, 0xffd452),
    ("javascript", "javascript", 0xd5a910, 0xffd452),
    ("jsx", "react", 0x1ca1c7, 0x68cdf2),
    ("mjs", "javascript", 0xd5a910, 0xffd452),
    ("cjs", "javascript", 0xd5a910, 0xffd452),
    ("json", "json", 0xd47628, 0xffa359),
    ("jsonc", "json", 0xd47628, 0xffa359),
    ("json5", "json", 0xd47628, 0xffa359),
    ("rust", "rust", 0xd47628, 0xffa359),
    ("rs", "rust", 0xd47628, 0xffa359),
    ("python", "python", 0x1a85d4, 0x69b1ff),
    ("py", "python", 0x1a85d4, 0x69b1ff),
    ("go", "go", 0x1ca1c7, 0x68cdf2),
    ("bash", "bash", 0x199f43, 0x5ecc71),
    ("sh", "bash", 0x199f43, 0x5ecc71),
    ("shell", "bash", 0x199f43, 0x5ecc71),
    ("shellscript", "bash", 0x199f43, 0x5ecc71),
    ("zsh", "bash", 0x199f43, 0x5ecc71),
    ("fish", "bash", 0x199f43, 0x5ecc71),
    ("powershell", "powershell", 0x1a85d4, 0x69b1ff),
    ("ps1", "powershell", 0x1a85d4, 0x69b1ff),
    ("css", "css", 0x693acf, 0x9d6afb),
    ("scss", "sass", 0xd32a61, 0xff678d),
    ("sass", "sass", 0xd32a61, 0xff678d),
    ("less", "css", 0x693acf, 0x9d6afb),
    ("html", "html", 0xd47628, 0xffa359),
    ("xml", "xml", 0xd47628, 0xffa359),
    ("svg", "svg", 0xd47628, 0xffa359),
    ("md", "markdown", 0x199f43, 0x5ecc71),
    ("markdown", "markdown", 0x199f43, 0x5ecc71),
    ("mdx", "markdown", 0x199f43, 0x5ecc71),
    ("yaml", "yml", 0xd52c36, 0xff6762),
    ("yml", "yml", 0xd52c36, 0xff6762),
    ("toml", "toml", 0x84848a, 0xadadb1),
    ("sql", "database", 0xa631be, 0xd568ea),
    ("c", "c", 0x1a85d4, 0x69b1ff),
    ("h", "c", 0x1a85d4, 0x69b1ff),
    ("cpp", "cpp", 0x1a85d4, 0x69b1ff),
    ("hpp", "cpp", 0x1a85d4, 0x69b1ff),
    ("cs", "csharp", 0xa631be, 0xd568ea),
    ("csharp", "csharp", 0xa631be, 0xd568ea),
    ("java", "java", 0xd47628, 0xffa359),
    ("kotlin", "kotlin", 0xd32a61, 0xff678d),
    ("kt", "kotlin", 0xd32a61, 0xff678d),
    ("swift", "swift", 0xd47628, 0xffa359),
    ("ruby", "ruby", 0xd52c36, 0xff6762),
    ("rb", "ruby", 0xd52c36, 0xff6762),
    ("php", "php", 0x693acf, 0x9d6afb),
    ("lua", "lua", 0x1a85d4, 0x69b1ff),
    ("dart", "dart", 0x1ca1c7, 0x68cdf2),
    ("elixir", "elixir", 0xa631be, 0xd568ea),
    ("ex", "elixir", 0xa631be, 0xd568ea),
    ("haskell", "haskell", 0x693acf, 0x9d6afb),
    ("hs", "haskell", 0x693acf, 0x9d6afb),
    ("scala", "scala", 0xd52c36, 0xff6762),
    ("r", "r", 0x1a85d4, 0x69b1ff),
    ("zig", "zig", 0xd47628, 0xffa359),
    ("vue", "vue", 0x199f43, 0x5ecc71),
    ("svelte", "svelte", 0xd52c36, 0xff6762),
    ("astro", "astro", 0xa631be, 0xd568ea),
    ("graphql", "graphql", 0xd32a61, 0xff678d),
    ("gql", "graphql", 0xd32a61, 0xff678d),
    ("dockerfile", "docker", 0x1a85d4, 0x69b1ff),
    ("diff", "diff", 0x199f43, 0x5ecc71),
    ("patch", "diff", 0x199f43, 0x5ecc71),
    ("ini", "text", 0x84848a, 0xadadb1),
    ("txt", "text", 0x84848a, 0xadadb1),
    ("plaintext", "text", 0x84848a, 0xadadb1),
    ("tf", "terraform", 0x693acf, 0x9d6afb),
    ("wasm", "wasm", 0x693acf, 0x9d6afb),
    ("log", "text", 0x84848a, 0xadadb1),
    ("csv", "spreadsheet", 0x199f43, 0x5ecc71),
    ("env", "text", 0x84848a, 0xadadb1),
];

/// The icon `MarkdownCodeBlockTitleContent` shows for a fence's language, if it has its own.
pub fn language_icon(lang: &str, dark: bool) -> Option<(SharedString, Hsla)> {
    let lang = lang.to_ascii_lowercase();
    LANGUAGE_ICONS
        .iter()
        .find(|(name, ..)| *name == lang)
        .map(|&(_, icon, light, dark_color)| {
            (
                SharedString::from(format!("pierre/{icon}.svg")),
                rgb(if dark { dark_color } else { light }).into(),
            )
        })
}

macro_rules! pierre_icons {
    ($($name:literal),* $(,)?) => {
        /// Pierre file icons (`@pierre/trees`, MIT, and `apps/web/src/pierre-icons.ts`) drawn
        /// single-color, as GPUI tints SVGs.
        pub static ICONS: &[(&str, &[u8])] = &[
            $((concat!("pierre/", $name, ".svg"), include_bytes!(concat!("../../../assets/pierre/", $name, ".svg")))),*
        ];
    };
}

pierre_icons!(
    "astro",
    "bash",
    "c",
    "cpp",
    "csharp",
    "css",
    "dart",
    "database",
    "diff",
    "docker",
    "elixir",
    "go",
    "graphql",
    "haskell",
    "html",
    "java",
    "javascript",
    "json",
    "kotlin",
    "lua",
    "markdown",
    "php",
    "powershell",
    "python",
    "r",
    "react",
    "ruby",
    "rust",
    "sass",
    "scala",
    "spreadsheet",
    "svelte",
    "svg",
    "swift",
    "terraform",
    "text",
    "toml",
    "typescript",
    "vue",
    "wasm",
    "xml",
    "yml",
    "zig",
);

#[cfg(test)]
mod tests {
    use super::*;

    fn color(name: &str, dark: bool) -> Option<Hsla> {
        Palette { dark }.style(name).and_then(|style| style.color)
    }

    #[test]
    fn captures_fall_back_to_their_parent_scope() {
        assert_eq!(
            color("punctuation.bracket", false),
            Some(rgb(0x4b4b4b).into())
        );
        assert_eq!(
            color("constant.builtin.boolean", false),
            Some(rgb(0x735b02).into())
        );
        assert_eq!(
            color("keyword.control.import", true),
            Some(rgb(0xff678d).into())
        );
        assert_eq!(color("nothing", false), None);
    }

    /// The colors of the showcase fence, from the web's `showcase-top.dump`.
    #[test]
    fn the_showcase_fence_takes_the_web_colors() {
        let code = "clamp(12, 0, 10); // 10\nclamp(-3, 0, 10); // 0";
        let highlights = highlight(&"ts".into(), code, false);
        let at = |needle: &str, nth: usize| {
            let start = code.match_indices(needle).nth(nth).unwrap().0;
            highlights
                .iter()
                .find(|(range, _)| range.contains(&start))
                .and_then(|(_, style)| style.color)
        };
        assert_eq!(at("clamp", 0), Some(rgb(0x693acf).into()));
        assert_eq!(at("12", 0), Some(rgb(0x0b5267).into()));
        assert_eq!(at("(", 0), Some(rgb(0x4b4b4b).into()));
        assert_eq!(at("-", 0), Some(rgb(0x006781).into()));
        assert_eq!(at("// 10", 0), Some(rgb(0x5c5c5c).into()));
    }

    #[test]
    fn plain_fences_are_not_highlighted() {
        assert!(highlight(&"text".into(), "let x = 1;", false).is_empty());
    }

    #[test]
    fn languages_resolve_to_icons() {
        let (path, color) = language_icon("TS", false).unwrap();
        assert_eq!(path.as_ref(), "pierre/typescript.svg");
        assert_eq!(color, rgb(0x1a85d4).into());
        assert!(ICONS.iter().any(|(name, _)| *name == path.as_ref()));
        assert!(language_icon("makefile", false).is_none());
        for (_, icon, ..) in LANGUAGE_ICONS {
            let path = format!("pierre/{icon}.svg");
            assert!(ICONS.iter().any(|(name, _)| *name == path), "{path}");
        }
    }
}
