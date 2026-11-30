//! Math in chat markdown (`mathRenderingEnabled`). The web's markdown renderer, Words
//! (`@pierre/words`, WebAssembly from `apps/web/node_modules`), finds `$…$`, `$$…$$`, `\(…\)`,
//! `\[…\]` and ```` ```math ```` and typesets each as SVG; this client runs that same module in
//! wasmi, so it finds the same formulas and draws the same glyph layout. The parse masks each
//! formula's source before markdown-rs reads the rest, and resvg rasterizes the SVG per formula,
//! color and size, off the main thread.

use gpui_kit::*;
use resvg::usvg;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

static WORDS: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../web/node_modules/@pierre/words/dist/words.wasm"
));

/// `.chat-markdown [data-markdown-math] > svg { font-size: 1.21em }`.
pub const SCALE: f32 = 1.21;
/// `MATH_SCROLL`'s `px-0.5` and `py-0.75` around each formula.
pub const PAD_X: f32 = 2.;
pub const PAD_Y: f32 = 3.;
/// A formula's source is masked with this private-use character, offset by its index.
const MARK: u32 = 0xE000;
const MAX_FORMULAS: usize = 6400;
const KEEP_RASTERS: usize = 256;

static ENABLED: AtomicBool = AtomicBool::new(false);

/// Math rendering, as the setting stands.
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

/// A formula Words typeset.
#[derive(Debug, PartialEq)]
pub struct Formula {
    /// Its source, delimiters included.
    pub range: Range<usize>,
    /// The TeX the SVG names (`aria-label`), which copying a formula copies.
    pub tex: String,
    /// `display:block`: `$$…$$`, `\[…\]` and math fences.
    pub display: bool,
    /// Display math Words keeps inside a paragraph (`$$…$$` written in a line of text).
    pub in_paragraph: bool,
    pub svg: String,
    /// The SVG's `width`, `height` and `vertical-align`, in its ems.
    pub width: f32,
    pub height: f32,
    pub valign: f32,
    pub view_box: [f32; 4],
    hash: u64,
}

impl Formula {
    /// The size it draws at, in pixels, beside text of `size`.
    pub fn em(size: f32) -> f32 {
        size * SCALE
    }
}

/// Whether `source` could hold a formula, which saves running Words for most messages.
pub fn candidates(source: &str) -> bool {
    source.contains('$') || source.contains("\\(") || source.contains("\\[") || source.contains("math")
}

/// Words' WebAssembly instance and its exported memory and `render`.
struct Words {
    store: wasmi::Store<()>,
    memory: wasmi::Memory,
    render: wasmi::TypedFunc<(), ()>,
}

const PAGE: usize = 65536;
/// `inputAt` in `@pierre/words/dist/core.js`.
const INPUT_AT: usize = 4 * PAGE;

impl Words {
    fn new() -> Option<Self> {
        let engine = wasmi::Engine::default();
        let module = wasmi::Module::new(&engine, WORDS).ok()?;
        let mut store = wasmi::Store::new(&engine, ());
        let linker = wasmi::Linker::<()>::new(&engine);
        let instance = linker.instantiate_and_start(&mut store, &module).ok()?;
        let memory = instance.get_memory(&store, "memory")?;
        let render = instance.get_typed_func::<(), ()>(&store, "render").ok()?;
        if let Ok(seed) = instance.get_typed_func::<i32, ()>(&store, "seed") {
            let _ = seed.call(&mut store, 0x7433);
        }
        Some(Self {
            store,
            memory,
            render,
        })
    }

    /// `renderToHtml(source, { math, texDelimiters, sourcePositions, singleTilde })`, as
    /// `Renderer.render` lays its control bytes out.
    fn html(&mut self, source: &str, single_tilde: bool) -> Option<String> {
        let input = source.as_bytes();
        let needed = (INPUT_AT / PAGE + (input.len() + 8192).div_ceil(PAGE)) as u64;
        let pages = self.memory.size(&self.store);
        if needed > pages {
            self.memory.grow(&mut self.store, needed - pages).ok()?;
        }
        // `extensionFlags`: math 2, singleTilde off 4, sourcePositions 32, texDelimiters 1 << 23.
        let ext: u32 = 2 | if single_tilde { 0 } else { 4 } | 32 | (1 << 23);
        {
            let data = self.memory.data_mut(&mut self.store);
            data[INPUT_AT..INPUT_AT + input.len()].copy_from_slice(input);
            data[INPUT_AT + input.len()..INPUT_AT + input.len() + 32].fill(0);
            data[0] = 0;
            data[1] = 0;
            data[2..6].copy_from_slice(&(input.len() as u32).to_le_bytes());
            data[22..26].copy_from_slice(&0u32.to_le_bytes());
            data[26..28].copy_from_slice(&0u16.to_le_bytes());
            data[31] = (ext & 255) as u8;
            data[32..34].copy_from_slice(&0u16.to_le_bytes());
            data[34..36].copy_from_slice(&((ext >> 8) as u16).to_le_bytes());
            data[44..48].copy_from_slice(&0u32.to_le_bytes());
        }
        self.render.call(&mut self.store, ()).ok()?;
        let data = self.memory.data(&self.store);
        let word = |at: usize| u32::from_le_bytes(data[at..at + 4].try_into().unwrap()) as usize;
        let (start, length) = (word(6), word(10));
        let html = data.get(start..start + length)?;
        Some(String::from_utf8_lossy(html).into_owned())
    }
}

thread_local! {
    /// Loaded on the first message with math; `None` when the module failed to load.
    static ENGINE: RefCell<Option<Option<Words>>> = const { RefCell::new(None) };
}

/// The formulas Words finds in `source`, in order. `user` reads a single `~` as text, as a
/// sent message does.
pub fn formulas(source: &str, user: bool) -> Vec<Rc<Formula>> {
    if !candidates(source) {
        return Vec::new();
    }
    let html = ENGINE.with(|engine| {
        let mut engine = engine.borrow_mut();
        engine
            .get_or_insert_with(Words::new)
            .as_mut()
            .and_then(|words| words.html(source, !user))
    });
    let Some(html) = html else {
        return Vec::new();
    };
    let mut found = extract(&html, source.len());
    found.truncate(MAX_FORMULAS);
    found.into_iter().map(Rc::new).collect()
}

/// The `<svg>`s in Words' HTML, with the source each came from.
fn extract(html: &str, source_len: usize) -> Vec<Formula> {
    let mut out: Vec<Formula> = Vec::new();
    let mut cursor = 0;
    let mut depth: isize = 0;
    while let Some(found) = html[cursor..].find("<svg ") {
        let start = cursor + found;
        depth += count_tags(&html[cursor..start]);
        let Some(close) = html[start..].find("</svg>") else {
            break;
        };
        let end = start + close + "</svg>".len();
        cursor = end;
        let Some(tag_end) = html[start..].find('>') else {
            break;
        };
        let attrs = attributes(&html[start + 5..start + tag_end]);
        let attr = |name: &str| attrs.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str());
        let Some((from, to)) = attr("data-sourcepos")
            .and_then(|pos| pos.split_once('-'))
            .and_then(|(a, b)| Some((a.parse::<usize>().ok()?, b.parse::<usize>().ok()?)))
        else {
            continue;
        };
        if from >= to || to > source_len || out.last().is_some_and(|last| last.range.end > from) {
            continue;
        }
        let em = |name: &str| {
            attr(name)
                .and_then(|value| value.trim().strip_suffix("em"))
                .and_then(|value| value.parse::<f32>().ok())
        };
        let (Some(width), Some(height)) = (em("width"), em("height")) else {
            continue;
        };
        let view_box: Vec<f32> = attr("viewBox")
            .unwrap_or_default()
            .split_whitespace()
            .filter_map(|v| v.parse().ok())
            .collect();
        let Ok(view_box) = <[f32; 4]>::try_from(view_box) else {
            continue;
        };
        let style = attr("style").unwrap_or_default();
        let display = style.contains("display:block");
        let valign = style
            .split(';')
            .find_map(|rule| rule.trim().strip_prefix("vertical-align:"))
            .and_then(|value| value.trim().strip_suffix("em"))
            .and_then(|value| value.parse().ok())
            .unwrap_or(0.);
        let svg = html[start..end].to_owned();
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        svg.hash(&mut hasher);
        out.push(Formula {
            range: from..to,
            tex: decode(attr("aria-label").unwrap_or_default()).trim().to_owned(),
            display,
            in_paragraph: depth > 0,
            svg,
            width,
            height,
            valign,
            view_box,
            hash: hasher.finish(),
        });
    }
    out
}

/// `<p>` opened minus closed in `html`.
fn count_tags(html: &str) -> isize {
    (html.matches("<p>").count() + html.matches("<p ").count()) as isize
        - html.matches("</p>").count() as isize
}

/// A tag's `name="value"` attributes.
fn attributes(tag: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = tag;
    while let Some(eq) = rest.find("=\"") {
        let name = rest[..eq].trim().rsplit(char::is_whitespace).next().unwrap_or("");
        let value_start = eq + 2;
        let Some(len) = rest[value_start..].find('"') else {
            break;
        };
        out.push((name.to_owned(), rest[value_start..value_start + len].to_owned()));
        rest = &rest[value_start + len + 1..];
    }
    out
}

fn decode(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

/// `source` with each formula replaced by its mark and filler of the same length, so markdown-rs
/// keeps every other offset and reads no syntax inside a formula.
pub fn mask(source: &str, formulas: &[Rc<Formula>]) -> String {
    let mut out = String::with_capacity(source.len());
    let mut cursor = 0;
    for (index, formula) in formulas.iter().enumerate() {
        let range = formula.range.clone();
        if range.start < cursor
            || range.len() < 3
            || !source.is_char_boundary(range.start)
            || !source.is_char_boundary(range.end)
        {
            continue;
        }
        out.push_str(&source[cursor..range.start]);
        out.push(char::from_u32(MARK + index as u32).unwrap_or('\u{fffd}'));
        out.extend(std::iter::repeat_n('x', range.len() - 3));
        cursor = range.end;
    }
    out.push_str(&source[cursor..]);
    out
}

/// The formula a masked text's character marks, and how many filler bytes follow it.
pub fn marked(c: char, formulas: &[Rc<Formula>]) -> Option<(usize, usize)> {
    let index = (c as u32).checked_sub(MARK)? as usize;
    let formula = formulas.get(index)?;
    Some((index, formula.range.len() - 3))
}

/// Where an inline formula sits on a line: its `inline-block align-middle` box around the
/// baseline, and the SVG's top inside it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Inline {
    pub width: Pixels,
    pub above: Pixels,
    pub below: Pixels,
    /// From the box's top to the SVG's.
    pub svg_top: Pixels,
}

/// The text a formula sits in: its size, its rounded ascent and descent, its line height and
/// its x-height.
#[derive(Clone, Copy, Debug)]
pub struct Text {
    pub size: Pixels,
    pub ascent: Pixels,
    pub descent: Pixels,
    pub line_height: Pixels,
    pub x_height: Pixels,
}

/// CSS's box for an inline formula: the wrapper's own line box holds a strut of the text (Blink
/// floors the half-leading above the baseline) and the SVG on its baseline (`vertical-align` in
/// the SVG's ems); the wrapper's padding goes around it, and `align-middle` centers the box half
/// an x-height above the parent's baseline.
pub fn inline_box(formula: &Formula, text: Text) -> Inline {
    let em = text.size * SCALE;
    let svg_below = em * -formula.valign;
    let svg_above = em * formula.height - svg_below;
    let half_leading = ((text.line_height - text.ascent - text.descent) / 2.).floor();
    let strut_above = text.ascent + half_leading;
    let above = strut_above.max(svg_above);
    let below = (text.line_height - strut_above).max(svg_below);
    let x_height = text.x_height;
    let height = above + below + px(PAD_Y * 2.);
    let middle = x_height / 2.;
    Inline {
        width: em * formula.width + px(PAD_X * 2.),
        above: middle + height / 2.,
        below: height / 2. - middle,
        svg_top: px(PAD_Y) + above - svg_above,
    }
}

/// A raster's key: the formula, its color, and its device size.
type Key = (u64, u32, u32, u32);

struct Rasters {
    images: HashMap<Key, Option<Arc<RenderImage>>>,
    order: VecDeque<Key>,
    waiting: HashSet<EntityId>,
}

struct Global(Entity<Rasters>);

impl gpui_kit::Global for Global {}

fn store(cx: &mut App) -> Entity<Rasters> {
    if let Some(global) = cx.try_global::<Global>() {
        return global.0.clone();
    }
    let entity = cx.new(|_| Rasters {
        images: HashMap::new(),
        order: VecDeque::new(),
        waiting: HashSet::new(),
    });
    cx.set_global(Global(entity.clone()));
    entity
}

/// `formula` drawn `em` pixels to the em in `color`, `scale` device pixels to the pixel, with
/// the wrapper's padding around it (where glyphs that reach past the SVG still show). Asks for it
/// the first time, and draws `view` again once it lands.
pub fn raster(
    formula: &Formula,
    em: Pixels,
    color: Hsla,
    scale: f32,
    view: EntityId,
    window: &mut Window,
    cx: &mut App,
) -> Option<Arc<RenderImage>> {
    let em = f32::from(em);
    let width = ((em * formula.width + PAD_X * 2.) * scale).round().max(1.) as u32;
    let height = ((em * formula.height + PAD_Y * 2.) * scale).round().max(1.) as u32;
    let rgba = color.to_rgb();
    let packed = u32::from_be_bytes(
        [rgba.r, rgba.g, rgba.b, rgba.a].map(|v| (v.clamp(0., 1.) * 255.).round() as u8),
    );
    let key = (formula.hash, packed, width, height);
    let store = store(cx);
    if let Some(found) = store.read(cx).images.get(&key).cloned() {
        if found.is_none() {
            store.update(cx, |this, _| {
                this.waiting.insert(view);
            });
        }
        return found;
    }
    let svg = sized_svg(formula, em, packed);
    window.defer(cx, move |_, cx| {
        let pending = store.update(cx, |this, _| {
            this.waiting.insert(view);
            if this.images.contains_key(&key) {
                return false;
            }
            if this.order.len() >= KEEP_RASTERS
                && let Some(oldest) = this.order.pop_front()
            {
                this.images.remove(&oldest);
            }
            this.images.insert(key, None);
            this.order.push_back(key);
            true
        });
        if !pending {
            return;
        }
        let task = cx.background_executor().spawn(async move {
            let tree = usvg::Tree::from_str(&svg, super::mermaid::svg_options()).ok()?;
            super::mermaid::rasterize_tree(&tree, width, height)
        });
        cx.spawn(async move |cx| {
            let image = task.await;
            store.update(cx, |this, cx| {
                this.images.insert(key, image);
                let waiting = std::mem::take(&mut this.waiting);
                cx.defer(move |cx| {
                    for view in waiting {
                        App::notify(cx, view);
                    }
                });
            });
        })
        .detach();
    });
    None
}

/// The formula's SVG at `em` pixels to the em, its box grown by the wrapper's padding, with
/// `currentColor` resolved to `color` (RGBA).
fn sized_svg(formula: &Formula, em: f32, color: u32) -> String {
    let [r, g, b, a] = color.to_be_bytes();
    let [x, y, w, h] = formula.view_box;
    // The view box is in thousandths of an em.
    let units = 1000. / em.max(0.01);
    let (pad_x, pad_y) = (PAD_X * units, PAD_Y * units);
    let open_end = formula.svg.find('>').unwrap_or(0);
    let inner = &formula.svg[open_end + 1..];
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{}" height="{}" viewBox="{} {} {} {}" fill="#{r:02x}{g:02x}{b:02x}" fill-opacity="{}" font-family="'STIX Two Math','Cambria Math','Latin Modern Math',math,serif">{inner}"##,
        em * formula.width + PAD_X * 2.,
        em * formula.height + PAD_Y * 2.,
        x - pad_x,
        y - pad_y,
        w + pad_x * 2.,
        h + pad_y * 2.,
        a as f32 / 255.,
    )
}

#[cfg(test)]
mod tests {
    use super::{Text, extract, formulas, inline_box, mask, marked};
    use gpui_kit::px;

    #[test]
    fn words_finds_the_web_formulas() {
        let source = "Inline $x^2$, cost $5 and $10, `$y$` code, and \\(a\\).\n\n$$\n\\frac{a}{b}\n$$\n\nText $$q$$ mid.";
        let found = formulas(source, false);
        let texts: Vec<(&str, bool, bool)> = found
            .iter()
            .map(|f| (&source[f.range.clone()], f.display, f.in_paragraph))
            .collect();
        assert_eq!(
            texts,
            [
                ("$x^2$", false, true),
                ("\\(a\\)", false, true),
                ("$$\n\\frac{a}{b}\n$$", true, false),
                ("$$q$$", true, true),
            ]
        );
        assert_eq!(found[0].tex, "x^2");
        assert_eq!((found[0].width, found[0].height, found[0].valign), (0.96, 0.818, -0.01));
        // The mask keeps every offset, and names each formula by its mark.
        let masked = mask(source, &found);
        assert_eq!(masked.len(), source.len());
        let mark = masked[found[1].range.clone()].chars().next().unwrap();
        assert_eq!(marked(mark, &found), Some((1, 2)));
        assert!(masked.contains("cost $5 and $10"));
    }

    #[test]
    fn inline_formulas_center_on_the_x_height() {
        let html = r#"<p>a <svg xmlns="http://www.w3.org/2000/svg" data-sourcepos="2-7" width="0.96em" height="0.818em" viewBox="0 -808 960 818" style="display:inline;vertical-align:-0.01em;overflow:visible" aria-label="x^2"><g/></svg></p>"#;
        let formula = &extract(html, 10)[0];
        // Inter at 14px in a 22.75px line: Chromium's text baseline sits 16px down, and the
        // x-height is 7.65px.
        let text = Text {
            size: px(14.),
            ascent: px(14.),
            descent: px(3.),
            line_height: px(22.75),
            x_height: px(7.65),
        };
        let placed = inline_box(formula, text);
        let height = f32::from(placed.above + placed.below);
        assert!((height - 28.75).abs() < 0.01, "{height}");
        assert!((f32::from(placed.width) - (0.96 * 14. * 1.21 + 4.)).abs() < 0.01);
        // As Chromium measures `$e^{i\pi} + 1 = 0$` (0.869em tall, -0.04em): the wrapper's
        // top 18.2px above the text baseline, and the SVG 4.95px into it.
        let euler = &extract(
            r#"<p><svg data-sourcepos="0-18" width="4.534em" height="0.869em" viewBox="0 -829 4534 869" style="display:inline;vertical-align:-0.04em;overflow:visible"></svg></p>"#,
            20,
        )[0];
        let placed = inline_box(euler, text);
        assert!((f32::from(placed.above) - 18.2).abs() < 0.01, "{:?}", placed.above);
        assert!((f32::from(placed.svg_top) - 4.95).abs() < 0.01, "{:?}", placed.svg_top);
        // A taller sum (1.625em, -0.592em) grows the wrapper to 33.52px with the SVG at its top.
        let sum = &extract(
            r#"<p><svg data-sourcepos="0-30" width="3.342em" height="1.625em" viewBox="0 -1033 3342 1625" style="display:inline;vertical-align:-0.592em;overflow:visible"></svg></p>"#,
            40,
        )[0];
        let placed = inline_box(sum, text);
        assert!((f32::from(placed.above + placed.below) - 33.52).abs() < 0.01);
        assert!((f32::from(placed.svg_top) - 3.).abs() < 0.01);
        assert!((f32::from(placed.above) - 20.59).abs() < 0.01, "{:?}", placed.above);
    }
}
