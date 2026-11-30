//! Mermaid diagrams as `chat/MermaidDiagram.tsx` draws them. The web renders them with pele, and
//! so does this client: pele's own bundle, taken from `apps/web/node_modules` at build time, runs
//! in QuickJS on a worker thread with a text measurer over the fonts the diagram is drawn in, and
//! resvg rasterizes the SVG it returns. A diagram is laid out once per source and rasterized once
//! per theme and size; both are cached.

use gpui_kit::*;
use resvg::{tiny_skia, usvg};
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, mpsc};
use std::time::Duration;

static PELE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../web/node_modules/pele/dist/pele.global.js"
));

/// What the web passes to `pele.mount`, less what only a live DOM needs.
const GLUE: &str = r#"
globalThis.__peleRender = function (source, family, id) {
  const measurer = { width: (text, size, style) => __peleMeasure(text, size, style) };
  const result = pele.render(source, {
    measurer,
    fontFamily: family,
    idPrefix: "pele-" + id,
    links: false,
    images: false,
    autoDirection: false,
  });
  return { svg: result.svg, width: result.width, height: result.height };
};
"#;

/// The runtime is dropped once no diagram has needed it for this long.
const IDLE: Duration = Duration::from_secs(30);
/// The largest side a raster takes; past it the image is drawn scaled.
pub const MAX_RASTER: u32 = 4096;
const KEEP_RASTERS: usize = 48;

/// A diagram laid out by pele: its SVG with pele's color variables still unresolved.
#[derive(Debug)]
pub struct Layout {
    pub svg: String,
    pub width: f32,
    pub height: f32,
}

/// The `--pele-*` colors `.pele` sets in `apps/web/src/index.css`, as RGBA bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Palette {
    pub bg: [u8; 4],
    pub fg: [u8; 4],
    pub muted: [u8; 4],
    pub surface: [u8; 4],
    pub surface_alt: [u8; 4],
    pub border: [u8; 4],
    pub accent: [u8; 4],
    pub critical: [u8; 4],
    /// Painted under the diagram: the expanded image's `backgroundColor`.
    pub backdrop: Option<[u8; 4]>,
}

fn bytes(color: Hsla) -> [u8; 4] {
    let rgba = Rgba::from(color);
    let byte = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
    [byte(rgba.r), byte(rgba.g), byte(rgba.b), byte(rgba.a)]
}

impl Palette {
    pub fn new(cx: &App) -> Self {
        use gpui_kit::component::ActiveTheme;
        let theme = cx.theme();
        Self {
            bg: bytes(theme.background),
            fg: bytes(theme.foreground),
            muted: bytes(theme.muted_foreground),
            surface: bytes(theme.secondary),
            surface_alt: bytes(theme.accent),
            // `color-mix(in srgb, var(--foreground) 28%, transparent)`.
            border: bytes(theme.foreground.opacity(0.28)),
            accent: bytes(theme.primary),
            critical: bytes(theme.danger),
            backdrop: None,
        }
    }

    fn css(color: [u8; 4]) -> String {
        if color[3] == 255 {
            format!("#{:02x}{:02x}{:02x}", color[0], color[1], color[2])
        } else {
            format!(
                "rgba({},{},{},{:.3})",
                color[0],
                color[1],
                color[2],
                color[3] as f32 / 255.
            )
        }
    }

    fn variables(&self) -> HashMap<String, String> {
        [
            ("--pele-bg", self.bg),
            ("--pele-fg", self.fg),
            ("--pele-muted", self.muted),
            ("--pele-line", self.muted),
            ("--pele-surface", self.surface),
            ("--pele-surface-alt", self.surface_alt),
            ("--pele-border", self.border),
            ("--pele-accent", self.accent),
            ("--pele-critical", self.critical),
        ]
        .into_iter()
        .map(|(name, color)| (name.to_owned(), Self::css(color)))
        .collect()
    }
}

/// The end of the `var(...)` starting at `open` (just past `var(`), and where its fallback
/// starts, if it has one.
fn var_end(text: &str, open: usize) -> Option<(usize, Option<usize>)> {
    let mut depth = 0usize;
    let mut comma = None;
    for (offset, c) in text[open..].char_indices() {
        match c {
            '(' => depth += 1,
            ')' if depth == 0 => return Some((open + offset, comma)),
            ')' => depth -= 1,
            ',' if depth == 0 && comma.is_none() => comma = Some(open + offset + 1),
            _ => {}
        }
    }
    None
}

/// Replaces every `var(--name[, fallback])` in `text` with what `lookup` resolves it to.
fn resolve_vars(text: &str, vars: &HashMap<String, String>, depth: usize) -> String {
    if depth > 8 || !text.contains("var(") {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = 0;
    while let Some(found) = text[rest..].find("var(") {
        let start = rest + found;
        let open = start + 4;
        let Some((close, fallback)) = var_end(text, open) else {
            break;
        };
        out.push_str(&text[rest..start]);
        let name = text[open..fallback.map_or(close, |f| f - 1)].trim();
        let value = match vars.get(name) {
            Some(value) => resolve_vars(value, vars, depth + 1),
            None => fallback
                .map(|f| resolve_vars(text[f..close].trim(), vars, depth + 1))
                .unwrap_or_default(),
        };
        out.push_str(&value);
        rest = close + 1;
    }
    out.push_str(&text[rest..]);
    out
}

/// Pele's SVG with its colors and radius resolved for a renderer without CSS variables.
pub fn themed_svg(layout: &Layout, palette: &Palette) -> String {
    let mut vars = palette.variables();
    // The root's own `--_x:var(--pele-x,#default)` aliases.
    if let Some(style_at) = layout.svg.find(" style=\"") {
        let style_start = style_at + 8;
        if let Some(len) = layout.svg[style_start..].find('"') {
            for declaration in layout.svg[style_start..style_start + len].split(';') {
                if let Some((name, value)) = declaration.split_once(':')
                    && name.trim().starts_with("--")
                {
                    vars.insert(name.trim().to_owned(), value.trim().to_owned());
                }
            }
        }
    }
    let svg = resolve_vars(&layout.svg, &vars, 0);
    // `rx:` is geometry, which usvg only reads as an attribute.
    let mut svg = svg.replace("style=\"rx:", "rx=\"");
    // Nor does it read the root's `font:16px …` shorthand, which sizes every label.
    if let Some(size) = root_font_size(&svg)
        && let Some(open) = svg.find("<svg ")
    {
        svg.insert_str(open + 5, &format!("font-size=\"{size}\" "));
    }
    if let Some(backdrop) = palette.backdrop
        && let Some(end) = svg.find('>')
    {
        let rect = format!(
            "<rect x=\"0\" y=\"0\" width=\"100%\" height=\"100%\" fill=\"{}\"/>",
            Palette::css(backdrop)
        );
        svg.insert_str(end + 1, &rect);
    }
    svg
}

/// The pixel size of the root's `font:<size>px <family>` declaration.
fn root_font_size(svg: &str) -> Option<f32> {
    let root = &svg[..svg.find('>')?];
    let style = &root[root.find(" style=\"")? + 8..];
    let style = &style[..style.find('"')?];
    style.split(';').find_map(|declaration| {
        let (name, value) = declaration.split_once(':')?;
        (name.trim() == "font")
            .then(|| value.split_whitespace().next())
            .flatten()
            .and_then(|size| size.strip_suffix("px"))
            .and_then(|size| size.parse().ok())
    })
}

/// The fonts diagrams, formulas and SVG images are drawn in: the app's Inter, then the system's.
/// Loaded once, on the first worker that needs them.
pub(super) fn svg_options() -> &'static usvg::Options<'static> {
    options()
}

fn options() -> &'static usvg::Options<'static> {
    static OPTIONS: std::sync::OnceLock<usvg::Options<'static>> = std::sync::OnceLock::new();
    OPTIONS.get_or_init(|| {
        let family = FAMILY.get().map_or("Inter", String::as_str);
        let mut db = usvg::fontdb::Database::new();
        for font in crate::assets::FONTS {
            db.load_font_data(font.to_vec());
        }
        db.load_system_fonts();
        db.set_sans_serif_family(family);
        // Chromium's `serif` is Times New Roman, which fontconfig on Linux answers with a
        // metric-compatible face when it is missing; formulas use it where the system has no math
        // font.
        if cfg!(target_os = "linux")
            && let Some(serif) = [
                "Times New Roman",
                "Liberation Serif",
                "Tinos",
                "Nimbus Roman",
                "DejaVu Serif",
                "FreeSerif",
            ]
            .into_iter()
            .find(|name| db.faces().any(|face| face.families.iter().any(|(f, _)| f == name)))
        {
            db.set_serif_family(serif);
        }
        let mut options = usvg::Options {
            font_family: family.to_owned(),
            fontdb: Arc::new(db),
            ..usvg::Options::default()
        };
        if cfg!(target_os = "linux") {
            options.font_resolver.select_fallback = linux_fallback();
        }
        // Nothing an SVG says may read a file or a URL; pele draws no images.
        options.image_href_resolver = usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _| None),
            resolve_string: Box::new(|_, _| None),
        };
        options
    })
}

/// A face for a character the chosen font lacks, as Chromium asks fontconfig on Linux: the
/// stock `sans-serif` preferences that have it, then any face that does.
fn linux_fallback() -> usvg::FallbackSelectionFn<'static> {
    const SANS: [&str; 9] = [
        "DejaVu Sans",
        "Bitstream Vera Sans",
        "Verdana",
        "Arial",
        "Liberation Sans",
        "Nimbus Sans",
        "Noto Sans",
        "FreeSans",
        "Noto Sans Math",
    ];
    let default = usvg::FontResolver::default_fallback_selector();
    Box::new(move |c, exclude, db| {
        // The stock selector takes the first face with the character, so each preferred family
        // is offered alone by excluding every other face.
        let preferred = SANS.iter().find_map(|name| {
            let mut others = exclude.to_vec();
            others.extend(
                db.faces()
                    .filter(|face| !face.families.iter().any(|(family, _)| family == name))
                    .map(|face| face.id),
            );
            default(c, &others, db)
        });
        preferred.or_else(|| default(c, exclude, db))
    })
}

/// The UI's sans family, which diagrams are laid out in.
static FAMILY: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// An SVG image shrunk to fit `max_side` (and drawn at most at twice its size), in BGRA, with its
/// own size.
pub fn rasterize_svg_image(bytes: &[u8], max_side: u32) -> Option<(Arc<RenderImage>, (u32, u32))> {
    let tree = usvg::Tree::from_data(bytes, options()).ok()?;
    let size = tree.size();
    let natural = (
        size.width().round().max(1.) as u32,
        size.height().round().max(1.) as u32,
    );
    let scale = (max_side as f32 / natural.0.max(natural.1) as f32).min(2.);
    let width = (natural.0 as f32 * scale).round().max(1.) as u32;
    let height = (natural.1 as f32 * scale).round().max(1.) as u32;
    Some((rasterize_tree(&tree, width, height)?, natural))
}

pub(super) fn rasterize_tree(tree: &usvg::Tree, width: u32, height: u32) -> Option<Arc<RenderImage>> {
    let mut pixmap = tiny_skia::Pixmap::new(width.max(1), height.max(1))?;
    let size = tree.size();
    let transform = tiny_skia::Transform::from_scale(
        width as f32 / size.width().max(1.),
        height as f32 / size.height().max(1.),
    );
    resvg::render(tree, transform, &mut pixmap.as_mut());
    let mut data = pixmap.take();
    for pixel in data.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
        let alpha = pixel[3];
        if alpha > 0 && alpha < 255 {
            let a = alpha as f32 / 255.;
            for channel in &mut pixel[..3] {
                *channel = ((*channel as f32 / a).round()).min(255.) as u8;
            }
        }
    }
    let buffer = image::RgbaImage::from_raw(width.max(1), height.max(1), data)?;
    Some(Arc::new(RenderImage::new([image::Frame::new(buffer)])))
}

/// Text widths pele asks for, measured in the fonts the diagram is drawn in.
struct Fonts {
    widths: HashMap<(String, u32, i32), f64>,
}

impl Fonts {
    fn new(family: &str) -> Self {
        let _ = FAMILY.set(family.to_owned());
        Self {
            widths: HashMap::new(),
        }
    }

    /// `TextMeasurer.width`: the advance of one line of `text` (`Style` bits: bold 1, italic 2,
    /// mono 4), read from the underline usvg lays under it.
    fn width(&mut self, family: &str, text: &str, size: f64, style: i32) -> f64 {
        if text.is_empty() {
            return 0.;
        }
        let key = (text.to_owned(), (size as f32).to_bits(), style);
        if let Some(width) = self.widths.get(&key) {
            return *width;
        }
        let family = if style & 4 != 0 { "monospace" } else { family };
        let mut svg = String::from(
            r#"<svg xmlns="http://www.w3.org/2000/svg"><text xml:space="preserve" text-decoration="underline" font-family=""#,
        );
        escape_into(&mut svg, family);
        svg.push_str(&format!(
            r#"" font-size="{size}" font-weight="{}" font-style="{}">"#,
            if style & 1 != 0 { "bold" } else { "normal" },
            if style & 2 != 0 { "italic" } else { "normal" },
        ));
        escape_into(&mut svg, text);
        svg.push_str("</text></svg>");
        let width = usvg::Tree::from_str(&svg, options())
            .map(|tree| f64::from(underline_width(tree.root())))
            .unwrap_or(text.chars().count() as f64 * size * 0.55);
        if self.widths.len() > 20_000 {
            self.widths.clear();
        }
        self.widths.insert(key, width);
        width
    }

    fn rasterize(&self, svg: &str, width: u32, height: u32) -> Option<Arc<RenderImage>> {
        let tree = usvg::Tree::from_str(svg, options()).ok()?;
        rasterize_tree(&tree, width, height)
    }
}

fn underline_width(group: &usvg::Group) -> f32 {
    group.children().iter().fold(0., |width, node| {
        width
            + match node {
                usvg::Node::Text(text) => text
                    .layouted()
                    .iter()
                    .filter_map(|span| span.underline.as_ref())
                    .fold(0., |width, underline| width + underline.data().bounds().width()),
                usvg::Node::Group(group) => underline_width(group),
                usvg::Node::Path(_) | usvg::Node::Image(_) => 0.,
            }
    })
}

fn escape_into(xml: &mut String, text: &str) {
    for c in text.chars() {
        match c {
            '&' => xml.push_str("&amp;"),
            '<' => xml.push_str("&lt;"),
            '>' => xml.push_str("&gt;"),
            '"' => xml.push_str("&quot;"),
            '\u{0}'..='\u{8}' | '\u{b}' | '\u{c}' | '\u{e}'..='\u{1f}' => {}
            _ => xml.push(c),
        }
    }
}

/// Pele loaded into a QuickJS context.
struct Engine {
    _runtime: rquickjs::Runtime,
    context: rquickjs::Context,
    next_id: u64,
}

impl Engine {
    fn new(fonts: Arc<std::sync::Mutex<Fonts>>, family: String) -> Result<Self, String> {
        use rquickjs::{CatchResultExt, Function};
        let runtime = rquickjs::Runtime::new().map_err(|e| e.to_string())?;
        runtime.set_memory_limit(256 * 1024 * 1024);
        runtime.set_max_stack_size(4 * 1024 * 1024);
        let context = rquickjs::Context::full(&runtime).map_err(|e| e.to_string())?;
        context.with(|ctx| -> Result<(), String> {
            let measure = Function::new(ctx.clone(), move |text: String, size: f64, style: i32| {
                fonts
                    .lock()
                    .map(|mut fonts| fonts.width(&family, &text, size, style))
                    .unwrap_or(0.)
            })
            .map_err(|e| e.to_string())?;
            ctx.globals()
                .set("__peleMeasure", measure)
                .map_err(|e| e.to_string())?;
            ctx.eval::<(), _>(PELE)
                .catch(&ctx)
                .map_err(|e| e.to_string())?;
            ctx.eval::<(), _>(GLUE)
                .catch(&ctx)
                .map_err(|e| e.to_string())
        })?;
        Ok(Self {
            _runtime: runtime,
            context,
            next_id: 0,
        })
    }

    fn layout(&mut self, source: &str, family: &str) -> Result<Layout, String> {
        use rquickjs::{CatchResultExt, CaughtError, Function, Object};
        self.next_id += 1;
        let id = self.next_id;
        self.context.with(|ctx| {
            let render: Function = ctx.globals().get("__peleRender").map_err(|e| e.to_string())?;
            let result: Result<Object, _> = render
                .call((source.to_owned(), family.to_owned(), id))
                .catch(&ctx);
            match result {
                Ok(object) => Ok(Layout {
                    svg: object.get("svg").map_err(|e| e.to_string())?,
                    width: object.get::<_, f64>("width").map_err(|e| e.to_string())? as f32,
                    height: object.get::<_, f64>("height").map_err(|e| e.to_string())? as f32,
                }),
                Err(CaughtError::Exception(exception)) => Err(exception
                    .message()
                    .unwrap_or_else(|| "The diagram could not be rendered.".to_owned())),
                Err(CaughtError::Value(value)) => Err(value
                    .as_string()
                    .and_then(|s| s.to_string().ok())
                    .unwrap_or_else(|| "The diagram could not be rendered.".to_owned())),
                Err(CaughtError::Error(error)) => Err(error.to_string()),
            }
        })
    }
}

enum Request {
    Layout {
        key: u64,
        source: String,
    },
    Raster {
        key: RasterKey,
        layout: Arc<Layout>,
        palette: Palette,
    },
}

enum Reply {
    Layout(u64, Result<Arc<Layout>, Failure>),
    Raster(RasterKey, Option<Arc<RenderImage>>),
}

/// Why a diagram has no layout: its source (`message`), or the renderer itself (`load`).
#[derive(Clone, Debug)]
pub struct Failure {
    pub message: SharedString,
    pub load: bool,
}

/// A raster: the diagram, the palette's hash and its pixel size.
pub type RasterKey = (u64, u64, u32, u32);

fn worker(inbox: mpsc::Receiver<Request>, done: async_channel::Sender<Reply>, family: String) {
    let fonts = Arc::new(std::sync::Mutex::new(Fonts::new(&family)));
    let mut engine: Option<Result<Engine, String>> = None;
    loop {
        let request = match inbox.recv_timeout(IDLE) {
            Ok(request) => request,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                engine = None;
                match inbox.recv() {
                    Ok(request) => request,
                    Err(_) => return,
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        };
        let reply = match request {
            Request::Layout { key, source } => {
                let loaded =
                    engine.get_or_insert_with(|| Engine::new(fonts.clone(), family.clone()));
                let result = match loaded {
                    Ok(loaded) => loaded
                        .layout(&source, &family)
                        .map(Arc::new)
                        .map_err(|message| Failure {
                            message: message.into(),
                            load: false,
                        }),
                    Err(_) => Err(Failure {
                        message: "The diagram renderer failed to load.".into(),
                        load: true,
                    }),
                };
                if result.as_ref().is_err_and(|failure| failure.load) {
                    // A retry starts the renderer again.
                    engine = None;
                }
                Reply::Layout(key, result)
            }
            Request::Raster {
                key,
                layout,
                palette,
            } => {
                let svg = themed_svg(&layout, &palette);
                let image = fonts
                    .lock()
                    .ok()
                    .and_then(|fonts| fonts.rasterize(&svg, key.2, key.3));
                Reply::Raster(key, image)
            }
        };
        if done.send_blocking(reply).is_err() {
            return;
        }
    }
}

pub enum Slot {
    Pending,
    Ready(Arc<Layout>),
    Failed(Failure),
}

/// The diagrams laid out this session and their rasters.
pub struct Diagrams {
    layouts: HashMap<u64, Slot>,
    rasters: HashMap<RasterKey, Option<Arc<RenderImage>>>,
    raster_order: VecDeque<RasterKey>,
    waiting: HashSet<EntityId>,
    requests: mpsc::Sender<Request>,
    _results: Task<()>,
}

struct Global(Entity<Diagrams>);

impl gpui_kit::Global for Global {}

pub fn hash_source(source: &str) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    source.trim().hash(&mut hasher);
    hasher.finish()
}

fn hash_palette(palette: &Palette) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    palette.hash(&mut hasher);
    hasher.finish()
}

fn store(cx: &mut App) -> Entity<Diagrams> {
    if let Some(global) = cx.try_global::<Global>() {
        return global.0.clone();
    }
    use gpui_kit::component::ActiveTheme;
    let family = cx.theme().font_family.to_string();
    let (requests, inbox) = mpsc::channel::<Request>();
    let (done, results) = async_channel::unbounded::<Reply>();
    let _ = std::thread::Builder::new()
        .name("diagrams".into())
        .spawn(move || worker(inbox, done, family));
    let entity = cx.new(|cx: &mut Context<Diagrams>| Diagrams {
        layouts: HashMap::new(),
        rasters: HashMap::new(),
        raster_order: VecDeque::new(),
        waiting: HashSet::new(),
        requests,
        _results: cx.spawn(async move |this, cx| {
            while let Ok(reply) = results.recv().await {
                let _ = this.update(cx, |this, cx| {
                    match reply {
                        Reply::Layout(key, result) => {
                            this.layouts.insert(
                                key,
                                match result {
                                    Ok(layout) => Slot::Ready(layout),
                                    Err(failure) => Slot::Failed(failure),
                                },
                            );
                        }
                        Reply::Raster(key, image) => {
                            this.rasters.insert(key, image);
                        }
                    }
                    let waiting = std::mem::take(&mut this.waiting);
                    cx.defer(move |cx| {
                        for view in waiting {
                            App::notify(cx, view);
                        }
                    });
                });
            }
        }),
    });
    cx.set_global(Global(entity.clone()));
    entity
}

/// The diagram for `source`, asking for its layout the first time; `view` is drawn again once
/// it lands.
pub fn layout(source: &str, view: EntityId, window: &mut Window, cx: &mut App) -> SlotRef {
    let key = hash_source(source);
    let store = store(cx);
    match store.read(cx).layouts.get(&key) {
        Some(Slot::Ready(layout)) => return SlotRef::Ready(layout.clone()),
        Some(Slot::Failed(failure)) => return SlotRef::Failed(failure.clone()),
        Some(Slot::Pending) => {}
        None => {
            let source = source.trim().to_owned();
            window.defer(cx, move |_, cx| {
                store.update(cx, |this, _| {
                    if this.layouts.contains_key(&key) {
                        this.waiting.insert(view);
                        return;
                    }
                    this.layouts.insert(key, Slot::Pending);
                    this.waiting.insert(view);
                    let _ = this.requests.send(Request::Layout { key, source });
                })
            });
            return SlotRef::Pending;
        }
    }
    let store = store.clone();
    window.defer(cx, move |_, cx| {
        store.update(cx, |this, _| {
            this.waiting.insert(view);
        })
    });
    SlotRef::Pending
}

/// A layout's state, as one frame reads it.
pub enum SlotRef {
    Pending,
    Ready(Arc<Layout>),
    Failed(Failure),
}

/// Forgets a renderer failure so the next frame starts it again (`DiagramError`'s Retry).
pub fn retry(source: &str, cx: &mut App) {
    let key = hash_source(source);
    let store = store(cx);
    store.update(cx, |this, cx| {
        this.layouts.remove(&key);
        cx.notify();
    });
}

/// The diagram rasterized at `width` by `height` device pixels in `palette`, asking for it the
/// first time.
#[allow(clippy::too_many_arguments)]
pub fn raster(
    layout: &Arc<Layout>,
    source_key: u64,
    palette: Palette,
    width: u32,
    height: u32,
    view: EntityId,
    window: &mut Window,
    cx: &mut App,
) -> Option<Arc<RenderImage>> {
    let scale = (MAX_RASTER as f32 / width.max(height).max(1) as f32).min(1.);
    let width = ((width as f32 * scale).round() as u32).max(1);
    let height = ((height as f32 * scale).round() as u32).max(1);
    let key = (source_key, hash_palette(&palette), width, height);
    let store = store(cx);
    if let Some(found) = store.read(cx).rasters.get(&key) {
        return found.clone();
    }
    let layout = layout.clone();
    window.defer(cx, move |_, cx| {
        store.update(cx, |this, _| {
            this.waiting.insert(view);
            if this.rasters.contains_key(&key) {
                return;
            }
            if this.raster_order.len() >= KEEP_RASTERS
                && let Some(oldest) = this.raster_order.pop_front()
            {
                this.rasters.remove(&oldest);
            }
            this.rasters.insert(key, None);
            this.raster_order.push_back(key);
            let _ = this.requests.send(Request::Raster {
                key,
                layout,
                palette,
            });
        })
    });
    None
}

#[cfg(test)]
mod tests {
    use super::{Engine, Fonts, Layout, Palette, themed_svg};
    use std::sync::Arc;

    #[test]
    fn colors_resolve_through_peles_aliases() {
        let layout = Layout {
            svg: r##"<svg style="--_fg:var(--pele-fg,#1f1f1f);--_r:var(--pele-radius,4px)" fill="var(--_fg)"><rect style="rx:var(--_r)" fill="var(--pele-series-1,#4e79a7)"/></svg>"##.into(),
            width: 10.,
            height: 10.,
        };
        let palette = Palette {
            bg: [255; 4],
            fg: [1, 2, 3, 255],
            muted: [0; 4],
            surface: [0; 4],
            surface_alt: [0; 4],
            border: [0, 0, 0, 71],
            accent: [0; 4],
            critical: [0; 4],
            backdrop: None,
        };
        let svg = themed_svg(&layout, &palette);
        assert!(svg.contains(r##"fill="#010203""##), "{svg}");
        assert!(svg.contains(r#"rx="4px""#), "{svg}");
        assert!(svg.contains(r##"fill="#4e79a7""##), "{svg}");
    }

    #[test]
    #[ignore]
    fn pele_lays_out_diagrams_in_quickjs() {
        let fonts = Arc::new(std::sync::Mutex::new(Fonts::new("Inter")));
        let started = std::time::Instant::now();
        let mut engine = Engine::new(fonts.clone(), "Inter".into()).unwrap();
        eprintln!("load {:?}", started.elapsed());
        for source in [
            "flowchart LR\n  A[Start] --> B{Is it?}\n  B -->|Yes| C[OK]\n  B -->|No| D[End]",
            "sequenceDiagram\n  Alice->>Bob: Hello Bob\n  Bob-->>Alice: Hi Alice",
            "classDiagram\n  Animal <|-- Duck\n  Animal : +int age\n  Duck : +swim()",
            "stateDiagram-v2\n  [*] --> Still\n  Still --> Moving\n  Moving --> [*]",
        ] {
            let started = std::time::Instant::now();
            let layout = engine.layout(source, "Inter").unwrap();
            eprintln!("layout {:?} {}x{}", started.elapsed(), layout.width, layout.height);
            let started = std::time::Instant::now();
            let svg = themed_svg(&layout, &Palette {
                bg: [255; 4],
                fg: [20, 20, 20, 255],
                muted: [110, 110, 110, 255],
                surface: [240, 240, 240, 255],
                surface_alt: [230, 230, 230, 255],
                border: [20, 20, 20, 71],
                accent: [50, 80, 200, 255],
                critical: [200, 40, 40, 255],
                backdrop: Some([255; 4]),
            });
            let image = fonts
                .lock()
                .unwrap()
                .rasterize(&svg, layout.width as u32 * 2, layout.height as u32 * 2);
            eprintln!("raster {:?} {}", started.elapsed(), image.is_some());
            if let Ok(dir) = std::env::var("MERMAID_OUT") {
                let name = source.split_whitespace().next().unwrap();
                std::fs::write(format!("{dir}/{name}.svg"), &svg).unwrap();
                let image = image.unwrap();
                let frame = image.as_bytes(0).unwrap().to_vec();
                let size = image.size(0);
                let mut rgba = frame;
                for pixel in rgba.as_chunks_mut::<4>().0 {
                    pixel.swap(0, 2);
                }
                image::RgbaImage::from_raw(size.width.0 as u32, size.height.0 as u32, rgba)
                    .unwrap()
                    .save(format!("{dir}/{name}.png"))
                    .unwrap();
            }
        }
        let error = engine.layout("flowchart LR\n  A --> ", "Inter");
        eprintln!("error {error:?}");
        assert!(error.is_err());
    }
}
