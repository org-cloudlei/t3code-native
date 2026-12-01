//! `EpubViewer` and its `ReadingFrame`: chapter navigation over the contents, the reading size,
//! narration (`EpubNarration`), and the chapter drawn as the sandboxed frame shows it, on a white
//! page (a dark one for a book without styles in the dark theme), its blocks in a virtualized
//! column, or a pre-paginated page scaled to fit. Pictures and SVG decode once at the size they
//! draw, while near the view; links lead within the book or out to the browser.

use super::audio::{AudioPreview, Player, Report};
use super::epub::Book;
use super::epub_doc::{Align, Block, Content, Cue, Display, Family, Float, Inline, Len, Link, Page, Picture, Position, Style};
use crate::i18n::{t, t_with};
use crate::ui::widgets::Typography;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

/// Decoded pictures and SVG rasters kept for the blocks near the view.
const KEEP_RASTERS: usize = 32;
/// `EpubNarration` synchronizes every 50ms while it plays.
const NARRATION_TICK: Duration = Duration::from_millis(50);

/// The highlight `.t3-epub-narration-active` draws.
fn narration_color() -> Hsla {
    rgb(0x3195ac).into()
}

static NEXT_BOOK: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(1);

/// A raster's source identity and the device width it draws at.
type RasterKey = (usize, u32);

/// Rasters by their key, `None` while one decodes.
#[derive(Default)]
struct Rasters {
    images: RefCell<HashMap<RasterKey, Option<Arc<RenderImage>>>>,
    order: RefCell<VecDeque<RasterKey>>,
    formulas: RefCell<HashMap<String, Option<Rc<crate::ui::markdown::math::Formula>>>>,
}

enum Source {
    Bitmap(Arc<Vec<u8>>),
    Svg(Arc<str>),
}

impl Rasters {
    /// The raster of `source` at `width` device pixels, asked for when it is missing.
    fn get(self: &Rc<Self>, key: usize, width: u32, source: Source, view: WeakEntity<EpubView>, window: &mut Window, cx: &mut App) -> Option<Arc<RenderImage>> {
        let entry = (key, width.max(1));
        if let Some(found) = self.images.borrow().get(&entry) {
            return found.clone();
        }
        self.images.borrow_mut().insert(entry, None);
        {
            let mut order = self.order.borrow_mut();
            order.push_back(entry);
            if order.len() > KEEP_RASTERS
                && let Some(oldest) = order.pop_front()
            {
                self.images.borrow_mut().remove(&oldest);
            }
        }
        let rasters = self.clone();
        window.defer(cx, move |_, cx| {
            let task = cx.background_executor().spawn(async move {
                match source {
                    Source::Bitmap(bytes) => crate::ui::media::store::decode(&bytes, entry.1.min(4096)).map(|(image, _)| image),
                    Source::Svg(markup) => svg_raster(&markup, entry.1),
                }
            });
            cx.spawn(async move |cx| {
                let image = task.await;
                cx.update(|cx| {
                    if let Some(slot) = rasters.images.borrow_mut().get_mut(&entry) {
                        *slot = image;
                    }
                    let _ = view.update(cx, |_, cx| cx.notify());
                });
            })
            .detach();
        });
        None
    }
}

/// A chapter's SVG at `width` device pixels, its own pictures inlined; nothing it names outside
/// the markup loads.
fn svg_raster(markup: &str, width: u32) -> Option<Arc<RenderImage>> {
    use resvg::{tiny_skia, usvg};
    static OPTIONS: std::sync::OnceLock<usvg::Options<'static>> = std::sync::OnceLock::new();
    let options = OPTIONS.get_or_init(|| {
        let mut db = usvg::fontdb::Database::new();
        for font in crate::assets::FONTS {
            db.load_font_data(font.to_vec());
        }
        db.load_system_fonts();
        usvg::Options {
            fontdb: Arc::new(db),
            image_href_resolver: usvg::ImageHrefResolver {
                resolve_data: usvg::ImageHrefResolver::default_data_resolver(),
                resolve_string: Box::new(|_, _| None),
            },
            ..usvg::Options::default()
        }
    });
    let tree = usvg::Tree::from_str(markup, options).ok()?;
    let size = tree.size();
    let width = width.clamp(1, 8192);
    let height = ((width as f32 * size.height() / size.width().max(1.)).round() as u32).clamp(1, 8192);
    let mut pixmap = tiny_skia::Pixmap::new(width, height)?;
    let transform = tiny_skia::Transform::from_scale(width as f32 / size.width().max(1.), height as f32 / size.height().max(1.));
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    let mut data = pixmap.take();
    for pixel in data.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
        let alpha = pixel[3];
        if alpha > 0 && alpha < 255 {
            let a = f32::from(alpha) / 255.;
            for channel in &mut pixel[..3] {
                *channel = (f32::from(*channel) / a).round().min(255.) as u8;
            }
        }
    }
    let buffer = image::RgbaImage::from_raw(width, height, data)?;
    Some(Arc::new(RenderImage::new([image::Frame::new(buffer)])))
}

/// A chapter's video written where the system's player can open it, as the reading frame hands
/// its `<video>` a blob URL: private to this user, and removed with the chapter.
struct MediaFile {
    path: std::path::PathBuf,
    url: String,
}

impl MediaFile {
    fn write(bytes: &[u8], name: &str) -> Option<Arc<Self>> {
        use std::io::Write;
        // AVFoundation and Media Foundation find the container by the file's extension.
        let extension: String = name.rsplit_once('.').map_or("", |(_, ext)| ext).chars().filter(char::is_ascii_alphanumeric).take(5).collect();
        let path = std::env::temp_dir().join(format!("t3-epub-media-{}.{}", uuid::Uuid::new_v4().simple(), extension.to_ascii_lowercase()));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(&path).ok()?;
        let media = MediaFile { url: url::Url::from_file_path(&path).map(String::from).unwrap_or_default(), path };
        let written = file.write_all(bytes).is_ok();
        drop(file);
        (written && !media.url.is_empty()).then(|| Arc::new(media))
    }
}

impl Drop for MediaFile {
    fn drop(&mut self) {
        if std::fs::remove_file(&self.path).is_err() && self.path.exists() {
            // Windows keeps a file a player still holds; the player lets go once it stops drawing.
            let path = std::mem::take(&mut self.path);
            let _ = std::thread::Builder::new().name("epub-media-cleanup".into()).spawn(move || {
                std::thread::sleep(std::time::Duration::from_secs(2));
                let _ = std::fs::remove_file(path);
            });
        }
    }
}

/// The registered faces of the book's fonts, by CSS family and style.
type Faces = HashMap<String, SharedString>;

/// What drawing a page needs besides the page.
struct Frame {
    zoom: f32,
    ink: Hsla,
    link: Hsla,
    serif: SharedString,
    sans: SharedString,
    mono: SharedString,
    faces: Rc<Faces>,
    highlight: Option<usize>,
    view: WeakEntity<EpubView>,
    view_id: EntityId,
    page: Arc<Page>,
    sounds: Rc<HashMap<usize, Entity<AudioPreview>>>,
    videos: Rc<Vec<Option<Arc<MediaFile>>>>,
    rasters: Rc<Rasters>,
    scale: f32,
}

impl Frame {
    fn family(&self, style: &Style) -> SharedString {
        for family in &style.families {
            match family {
                Family::Serif => return self.serif.clone(),
                Family::Sans => return self.sans.clone(),
                Family::Mono => return self.mono.clone(),
                Family::Named(name) => {
                    if let Some(face) = self.faces.get(&name.to_ascii_lowercase()) {
                        return face.clone();
                    }
                    if system_has(name) {
                        return name.clone().into();
                    }
                }
            }
        }
        self.serif.clone()
    }

    fn px(&self, len: Len, of: f32) -> f32 {
        match len {
            Len::Px(px) => px * self.zoom,
            Len::Percent(percent) => of * percent / 100.,
            Len::Auto => 0.,
        }
    }
}

thread_local! {
    static SYSTEM_FONTS: RefCell<Option<HashSet<String>>> = const { RefCell::new(None) };
}

fn system_has(name: &str) -> bool {
    SYSTEM_FONTS.with(|fonts| fonts.borrow().as_ref().is_some_and(|fonts| fonts.contains(&name.to_ascii_lowercase())))
}

/// Chromium's generic families on this system: `serif` is Times New Roman, which fontconfig on
/// Linux answers with a metric-compatible face.
fn generic(window: &Window, candidates: &[&str], fallback: &SharedString) -> SharedString {
    let names = SYSTEM_FONTS.with(|fonts| {
        fonts
            .borrow_mut()
            .get_or_insert_with(|| window.text_system().all_font_names().into_iter().map(|n| n.to_ascii_lowercase()).collect())
            .clone()
    });
    candidates
        .iter()
        .find(|name| names.contains(&name.to_ascii_lowercase()))
        .map_or_else(|| fallback.clone(), |name| SharedString::from((*name).to_owned()))
}

/// `text-indent` as leading em and thin spaces, the line's start having no box to indent.
fn indent(px: f32, size: f32) -> String {
    if px <= 0. || size <= 0. {
        return String::new();
    }
    let ems = px / size;
    let whole = ems.floor() as usize;
    let mut out = "\u{2003}".repeat(whole.min(20));
    let mut rest = ems - whole as f32;
    while rest >= 0.2 {
        out.push('\u{2009}');
        rest -= 0.2;
    }
    out
}

fn picture_key(picture: &Picture) -> usize {
    Arc::as_ptr(&picture.bytes) as usize
}

/// A picture's box: its own size, the size its element asks for, and the width it may take.
fn picture_box(picture: &Picture, frame: &Frame, width: f32) -> (f32, f32) {
    replaced_box(picture.size, (picture.width, picture.height, picture.max_width), frame, width)
}

/// A replaced element's box from its natural size and its CSS width, height and max-width.
fn replaced_box(natural: (f32, f32), (width_len, height_len, max_width): (Len, Len, Len), frame: &Frame, width: f32) -> (f32, f32) {
    let (w0, h0) = (natural.0 * frame.zoom, natural.1 * frame.zoom);
    let mut w = match width_len {
        Len::Auto => None,
        other => Some(frame.px(other, width)),
    };
    let mut h = match height_len {
        Len::Auto | Len::Percent(_) => None,
        other => Some(frame.px(other, width)),
    };
    if w.is_none() && h.is_none() {
        w = Some(w0);
        h = Some(h0);
    }
    let w = w.unwrap_or_else(|| h.unwrap_or(h0) * w0 / h0.max(1.));
    let h = h.unwrap_or_else(|| w * h0 / w0.max(1.));
    let max = match max_width {
        Len::Auto => width,
        other => frame.px(other, width).min(width.max(1.)),
    };
    if w > max && max > 0. { (max, h * max / w) } else { (w, h) }
}

fn render_picture(picture: &Picture, frame: &Frame, width: f32, window: &mut Window, cx: &mut App) -> AnyElement {
    let (w, h) = picture_box(picture, frame, width);
    let device = (w * frame.scale).ceil() as u32;
    let image = frame.rasters.get(picture_key(picture), device, Source::Bitmap(picture.bytes.clone()), frame.view.clone(), window, cx);
    div()
        .w(px(w))
        .h(px(h))
        .flex_none()
        .when_some(image, |d, image| d.child(img(image).size_full().object_fit(ObjectFit::Fill)))
        .into_any_element()
}

fn render_svg(markup: &Arc<str>, size: (f32, f32), frame: &Frame, width: f32, window: &mut Window, cx: &mut App) -> AnyElement {
    let (mut w, mut h) = (size.0 * frame.zoom, size.1 * frame.zoom);
    if w > width && width > 0. {
        h = h * width / w;
        w = width;
    }
    let device = (w * frame.scale).ceil() as u32;
    let key = Arc::as_ptr(markup) as *const u8 as usize;
    let image = frame.rasters.get(key, device, Source::Svg(markup.clone()), frame.view.clone(), window, cx);
    div()
        .w(px(w))
        .h(px(h))
        .flex_none()
        .when_some(image, |d, image| d.child(img(image).size_full().object_fit(ObjectFit::Contain)))
        .into_any_element()
}

fn render_math(tex: &str, display: bool, style: &Style, frame: &Frame, window: &mut Window, cx: &mut App) -> AnyElement {
    let source = if display { format!("$${tex}$$") } else { format!("${tex}$") };
    let formula = frame
        .rasters
        .formulas
        .borrow_mut()
        .entry(source.clone())
        .or_insert_with(|| crate::ui::markdown::math::formulas(&source, false).into_iter().next())
        .clone();
    let size = style.size * frame.zoom;
    let color = style.color.unwrap_or(frame.ink);
    let Some(formula) = formula else {
        return div().text_color(color).child(tex.to_owned()).into_any_element();
    };
    let em = crate::ui::markdown::math::Formula::em(size);
    let image = crate::ui::markdown::math::raster(&formula, px(em), color, frame.scale, frame.view_id, window, cx);
    div()
        .w(px(em * formula.width + 4.))
        .h(px(em * formula.height + 4.))
        .flex_none()
        .when_some(image, |d, image| d.child(img(image).size_full()))
        .into_any_element()
}

fn render_media(inline: &Inline, frame: &Frame, width: f32, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    match inline {
        Inline::Picture(picture) => Some(render_picture(picture, frame, width, window, cx)),
        Inline::Svg { markup, size } => Some(render_svg(markup, *size, frame, width, window, cx)),
        Inline::Audio(index) => frame.sounds.get(index).map(|bar| bar.clone().into_any_element()),
        Inline::Video(video) => {
            // `<video>`'s box: the poster's size, or 300x150, under the element's CSS size.
            let natural = video.poster.as_ref().map_or((300., 150.), |poster| poster.size);
            let (w, h) = replaced_box(natural, (video.width, video.height, video.max_width), frame, width);
            let file = video.media.and_then(|index| Some((index, frame.videos.get(index)?.clone()?)));
            let content = match file {
                Some((index, file)) => {
                    use crate::ui::media::video::{Layout, Options, player};
                    let key = SharedString::from(format!("epub-video-{}-{index}", Arc::as_ptr(&frame.page) as usize));
                    let source = crate::ui::media::store::Source::Url(file.url.clone());
                    let label = video.title.clone().unwrap_or_else(|| t("Video preview"));
                    player(key, source, label, Options::new(Layout::Fill), window, cx).into_any_element()
                }
                None => div()
                    .size_full()
                    .bg(black())
                    .when_some(video.poster.as_ref(), |d, poster| d.child(render_picture(poster, frame, w, window, cx)))
                    .into_any_element(),
            };
            Some(div().w(px(w)).h(px(h)).flex_none().overflow_hidden().child(content).into_any_element())
        }
        _ => None,
    }
}

/// A paragraph: its text in runs of the block's size, and its pictures and formulas on rows of
/// their own.
fn paragraph(block: &Block, inlines: &[Inline], frame: &Frame, width: f32, id: &str, window: &mut Window, cx: &mut App) -> AnyElement {
    let style = &block.style;
    let size = style.size * frame.zoom;
    let line = style.line() * frame.zoom;
    let mut rows: Vec<AnyElement> = Vec::new();
    let mut text = indent(frame.px(style.indent, width), size);
    let mut runs: Vec<TextRun> = Vec::new();
    if !text.is_empty() {
        runs.push(run(&text, style, frame, None, false));
    }
    let mut links: Vec<(std::ops::Range<usize>, usize)> = Vec::new();
    let mut segment = 0;
    let flush = |text: &mut String, runs: &mut Vec<TextRun>, links: &mut Vec<(std::ops::Range<usize>, usize)>, rows: &mut Vec<AnyElement>, segment: &mut usize| {
        if text.is_empty() {
            return;
        }
        let styled = StyledText::new(std::mem::take(text)).with_runs(std::mem::take(runs));
        let found = std::mem::take(links);
        let element = if found.is_empty() {
            div().w_full().child(styled).into_any_element()
        } else {
            let page = frame.page.clone();
            let view = frame.view.clone();
            let ranges: Vec<std::ops::Range<usize>> = found.iter().map(|(range, _)| range.clone()).collect();
            let targets: Vec<usize> = found.iter().map(|(_, link)| *link).collect();
            InteractiveText::new(SharedString::from(format!("{id}-text-{segment}")), styled)
                .on_click(ranges, move |at, _, cx| {
                    let Some(link) = targets.get(at).and_then(|link| page.links.get(*link)).cloned() else { return };
                    let _ = view.update(cx, |this, cx| this.follow(link, cx));
                })
                .into_any_element()
        };
        rows.push(element);
        *segment += 1;
    };
    for inline in inlines {
        match inline {
            Inline::Text { text: piece, style: piece_style, link, anchors } => {
                let start = text.len();
                text.push_str(piece);
                let lit = frame.highlight.is_some_and(|active| anchors.contains(&active));
                runs.push(run(piece, piece_style, frame, *link, lit));
                if let Some(link) = link {
                    links.push((start..text.len(), *link));
                }
            }
            Inline::Break => {
                text.push('\n');
                runs.push(run("\n", style, frame, None, false));
            }
            Inline::Math { tex, display } if !display => {
                flush(&mut text, &mut runs, &mut links, &mut rows, &mut segment);
                rows.push(render_math(tex, false, style, frame, window, cx));
            }
            Inline::Math { tex, .. } => {
                flush(&mut text, &mut runs, &mut links, &mut rows, &mut segment);
                rows.push(div().w_full().flex().justify_center().child(render_math(tex, true, style, frame, window, cx)).into_any_element());
            }
            other => {
                flush(&mut text, &mut runs, &mut links, &mut rows, &mut segment);
                if let Some(element) = render_media(other, frame, width, window, cx) {
                    rows.push(element);
                }
            }
        }
    }
    flush(&mut text, &mut runs, &mut links, &mut rows, &mut segment);
    v_flex()
        .w_full()
        .min_w_0()
        .text_size(px(size))
        .line_height(px(line))
        .map(|d| match style.align {
            Align::Center => d.items_center().text_center(),
            Align::End => d.items_end().text_right(),
            Align::Start | Align::Justify => d.items_start(),
        })
        .when(style.nowrap, |d| d.whitespace_nowrap())
        .children(rows)
        .into_any_element()
}

fn run(text: &str, style: &Style, frame: &Frame, link: Option<usize>, lit: bool) -> TextRun {
    let color = match (style.color, link) {
        (Some(color), _) => color,
        (None, Some(_)) => frame.link,
        (None, None) => frame.ink,
    };
    TextRun {
        len: text.len(),
        font: Font {
            family: frame.family(style),
            weight: FontWeight(f32::from(style.weight)),
            style: if style.italic { FontStyle::Italic } else { FontStyle::Normal },
            ..Font::default()
        },
        color: if style.hidden { color.opacity(0.) } else { color },
        background_color: if lit { Some(narration_color().opacity(0.25)) } else { style.background },
        underline: style.underline.then_some(UnderlineStyle { thickness: px(1.), color: Some(color), wavy: false }),
        strikethrough: style.strike.then_some(StrikethroughStyle { thickness: px(1.), color: Some(color) }),
    }
}

/// A block's own top and bottom margins.
fn margins(block: &Block, frame: &Frame, width: f32) -> (f32, f32) {
    (frame.px(block.style.margin[0], width), frame.px(block.style.margin[2], width))
}

/// A block's horizontal box in `width`: its margins, padding and borders, its own width when it
/// asks for one, its border box and its content's width.
struct Widths {
    left: f32,
    right: f32,
    padding: [f32; 4],
    borders: [Option<(f32, Hsla)>; 4],
    box_width: Option<f32>,
    outer: f32,
    inner: f32,
}

fn widths(block: &Block, frame: &Frame, width: f32) -> Widths {
    let style = &block.style;
    let left = frame.px(style.margin[3], width);
    let right = frame.px(style.margin[1], width);
    let padding = style.padding.map(|p| frame.px(p, width));
    let borders = style.border.map(|side| side.map(|(w, c)| ((w * frame.zoom).max(1.), c.or(style.color).unwrap_or(frame.ink))));
    let border_width = |index: usize| borders[index].map_or(0., |(w, _)| w);
    let mut box_width = match style.width {
        Len::Auto => None,
        other => Some(frame.px(other, width)),
    };
    if let Len::Percent(_) | Len::Px(_) = style.max_width {
        let max = frame.px(style.max_width, width);
        box_width = Some(box_width.unwrap_or(width - left - right).min(max));
    }
    let outer = box_width.unwrap_or(width - left - right).max(0.);
    let inner = (outer - padding[1] - padding[3] - border_width(1) - border_width(3)).max(0.);
    Widths { left, right, padding, borders, box_width, outer, inner }
}

/// The border-box height a block's `height` asks for, its content overflowing it as Chromium
/// paints it. A table's rows size the table.
fn block_height(block: &Block, frame: &Frame, width: f32) -> Option<f32> {
    let Len::Px(height) = block.style.height else { return None };
    let (top, bottom) = chrome(block, frame, width);
    (!matches!(block.content, Content::Table(_))).then_some(height * frame.zoom + top + bottom)
}

/// A block's padding and borders above and below its content.
fn chrome(block: &Block, frame: &Frame, width: f32) -> (f32, f32) {
    let Widths { padding, borders, .. } = widths(block, frame, width);
    let border = |index: usize| borders[index].map_or(0., |(w, _)| w);
    (padding[0] + border(0), padding[2] + border(2))
}

/// A paragraph's text and runs as `paragraph` sets them, with the length of its indent; `None`
/// when it holds more than text.
fn paragraph_runs(block: &Block, inlines: &[Inline], frame: &Frame, width: f32) -> Option<(String, Vec<TextRun>, usize)> {
    let style = &block.style;
    let mut text = indent(frame.px(style.indent, width), style.size * frame.zoom);
    let lead = text.len();
    let mut runs = Vec::new();
    if lead > 0 {
        runs.push(run(&text, style, frame, None, false));
    }
    for inline in inlines {
        match inline {
            Inline::Text { text: piece, style: piece_style, link, .. } => {
                text.push_str(piece);
                runs.push(run(piece, piece_style, frame, *link, false));
            }
            Inline::Break => {
                text.push('\n');
                runs.push(run("\n", style, frame, None, false));
            }
            _ => return None,
        }
    }
    Some((text, runs, lead))
}

/// Text shaped as the paragraph wraps it at `width`.
fn shaped(block: &Block, text: String, runs: &[TextRun], frame: &Frame, width: Option<f32>, window: &Window) -> Vec<WrappedLine> {
    if text.is_empty() {
        return Vec::new();
    }
    let size = px(block.style.size * frame.zoom);
    window.text_system().shape_text(text.into(), size, runs, width.map(px), None).map(|lines| lines.into_vec()).unwrap_or_default()
}

/// The height a block's border box takes at `width`, as its parts lay out.
fn estimate(block: &Block, frame: &Frame, width: f32, window: &Window) -> f32 {
    if let Some(height) = block_height(block, frame, width) {
        return height;
    }
    let inner = widths(block, frame, width).inner;
    let (top, bottom) = chrome(block, frame, width);
    let line = block.style.line() * frame.zoom;
    let content = match &block.content {
        Content::Text(inlines) => match paragraph_runs(block, inlines, frame, inner) {
            Some((text, runs, _)) => {
                let lines: usize = shaped(block, text, &runs, frame, Some(inner), window).iter().map(|line| line.wrap_boundaries.len() + 1).sum();
                lines as f32 * line
            }
            // Pictures and formulas on rows of their own, the text between them a line or more.
            None => inlines
                .iter()
                .map(|inline| match inline {
                    Inline::Picture(picture) => picture_box(picture, frame, inner).1,
                    Inline::Svg { size, .. } => size.1 * frame.zoom * (inner / (size.0 * frame.zoom)).min(1.),
                    Inline::Video(video) => {
                        let natural = video.poster.as_ref().map_or((300., 150.), |poster| poster.size);
                        replaced_box(natural, (video.width, video.height, video.max_width), frame, inner).1
                    }
                    Inline::Math { .. } | Inline::Audio(_) => line * 2.,
                    Inline::Text { .. } | Inline::Break => 0.,
                })
                .sum::<f32>()
                .max(line),
        },
        Content::Blocks(children) => {
            let mut total = 0.;
            let mut previous: Option<f32> = None;
            for child in children.iter().filter(|child| !child.style.position.out_of_flow()) {
                let (top, bottom) = margins(child, frame, inner);
                total += previous.map_or(top, |previous| previous.max(top)) + estimate(child, frame, inner, window);
                previous = Some(bottom);
            }
            total + previous.unwrap_or(0.)
        }
        Content::Table(rows) => {
            let columns = rows.iter().map(|row| row.iter().map(|cell| cell.style.span).sum::<usize>()).max().unwrap_or(1).max(1);
            let gap = 2. * frame.zoom;
            rows.iter()
                .map(|row| {
                    row.iter()
                        .map(|cell| estimate(cell, frame, inner * cell.style.span as f32 / columns as f32, window))
                        .fold(0., f32::max)
                        + gap
                })
                .sum()
        }
        Content::Rule => 1.,
    };
    top + content + bottom
}

/// The widest a block's border box gets when nothing wraps (`max-content`), up to `room`.
fn max_content(block: &Block, frame: &Frame, room: f32, window: &Window) -> f32 {
    let style = &block.style;
    if style.width != Len::Auto {
        return widths(block, frame, room).outer.min(room);
    }
    let Widths { padding, borders, .. } = widths(block, frame, room);
    let border = |index: usize| borders[index].map_or(0., |(w, _)| w);
    let sides = padding[1] + padding[3] + border(1) + border(3);
    let inner = (room - sides).max(0.);
    let content = match &block.content {
        Content::Text(inlines) => match paragraph_runs(block, inlines, frame, inner) {
            Some((text, runs, _)) => shaped(block, text, &runs, frame, None, window).iter().map(|line| f32::from(line.width())).fold(0., f32::max),
            None => inlines
                .iter()
                .map(|inline| match inline {
                    Inline::Picture(picture) => picture_box(picture, frame, inner).0,
                    Inline::Svg { size, .. } => size.0 * frame.zoom,
                    Inline::Video(video) => {
                        let natural = video.poster.as_ref().map_or((300., 150.), |poster| poster.size);
                        replaced_box(natural, (video.width, video.height, video.max_width), frame, inner).0
                    }
                    _ => inner,
                })
                .fold(0., f32::max),
        },
        Content::Blocks(children) => children
            .iter()
            .map(|child| {
                let (left, right) = (frame.px(child.style.margin[3], inner), frame.px(child.style.margin[1], inner));
                left + max_content(child, frame, (inner - left - right).max(0.), window) + right
            })
            .fold(0., f32::max),
        Content::Table(_) | Content::Rule => inner,
    };
    // A pixel of room against the box's edges snapping to whole pixels.
    (content.ceil() + 1. + sides).min(room)
}

/// A paragraph's first `lines` lines at `width`, and the rest after them; `None` when it has no
/// more lines than that or holds more than text.
fn split_lines(block: &Block, frame: &Frame, width: f32, lines: usize, window: &Window) -> Option<(Block, Block)> {
    let Content::Text(inlines) = &block.content else { return None };
    let inner = widths(block, frame, width).inner;
    let (text, runs, lead) = paragraph_runs(block, inlines, frame, inner)?;
    let mut seen = 0;
    let mut start = 0;
    let mut cut = None;
    'lines: for line in shaped(block, text, &runs, frame, Some(inner), window) {
        let breaks = line.wrap_boundaries.iter().filter_map(|boundary| {
            Some(start + line.unwrapped_layout.runs.get(boundary.run_ix)?.glyphs.get(boundary.glyph_ix)?.index)
        });
        for at in std::iter::once(start).chain(breaks) {
            if seen == lines {
                cut = Some(at);
                break 'lines;
            }
            seen += 1;
        }
        start += line.len() + 1;
    }
    let cut = cut?.checked_sub(lead)?;
    let (mut first, mut rest) = (Vec::new(), Vec::new());
    let mut at = 0;
    for inline in inlines {
        let len = match inline {
            Inline::Text { text, .. } => text.len(),
            _ => 1,
        };
        match inline {
            Inline::Text { text, style, link, anchors } if at < cut && at + len > cut && text.is_char_boundary(cut - at) => {
                let (head, tail) = text.split_at(cut - at);
                first.push(Inline::Text { text: head.to_owned(), style: style.clone(), link: *link, anchors: anchors.clone() });
                rest.push(Inline::Text { text: tail.to_owned(), style: style.clone(), link: *link, anchors: anchors.clone() });
            }
            _ if at < cut => first.push(inline.clone()),
            _ => rest.push(inline.clone()),
        }
        at += len;
    }
    // The paragraph's box breaks between the two: its top edge stays with the first lines, its
    // bottom edge goes with the rest.
    let (mut head, mut tail) = (block.style.as_ref().clone(), Style { indent: Len::Px(0.), ..block.style.as_ref().clone() });
    (head.margin[2], head.padding[2], head.border[2]) = (Len::Px(0.), Len::Px(0.), None);
    (tail.margin[0], tail.padding[0], tail.border[0]) = (Len::Px(0.), Len::Px(0.), None);
    Some((
        Block { style: Arc::new(head), content: Content::Text(first), marker: block.marker.clone(), ids: block.ids.clone() },
        Block { style: Arc::new(tail), content: Content::Text(rest), marker: None, ids: Vec::new() },
    ))
}

/// What a stack lays out: a part's own top and bottom margins and its element.
type Unit = (f32, f32, AnyElement);

/// Where a run of blocks lays out: the width it fills, its elements' id prefix, and whether a
/// positioned box holds the absolutely positioned boxes inside it.
#[derive(Clone, Copy)]
struct Place<'a> {
    width: f32,
    id: &'a str,
    contained: bool,
}

/// A float and the blocks after it that wrap around it: the float beside the lines that start
/// above its bottom edge, the rest of the paragraph it ends in below it at the full width. The
/// blocks it took end before `next`.
fn float_group(blocks: &[Block], at: usize, frame: &Frame, place: Place, window: &mut Window, cx: &mut App) -> (Vec<Unit>, usize) {
    let Place { width, id, contained } = place;
    let float = &blocks[at];
    let style = &float.style;
    let (left, right) = (frame.px(style.margin[3], width).max(0.), frame.px(style.margin[1], width).max(0.));
    let (top, bottom) = margins(float, frame, width);
    let room = (width - left - right).max(0.);
    let border_box = match style.width {
        Len::Auto => max_content(float, frame, room, window),
        _ => widths(float, frame, width).outer,
    }
    .min(room);
    let outer = left + border_box + right;
    // Percentages resolve against the containing block; an auto width shrinks to fit.
    let param = if style.width == Len::Auto { outer } else { width };
    let height = top.max(0.) + estimate(float, frame, param, window) + bottom.max(0.);
    let beside_width = width - outer;
    let element = div()
        .flex_none()
        .w(px(outer))
        .pt(px(top.max(0.)))
        .pb(px(bottom.max(0.)))
        .child(render_block(float, frame, param, &format!("{id}-{at}"), contained, window, cx));
    if beside_width < 48. * frame.zoom {
        return (vec![(0., 0., element.into_any_element())], at + 1);
    }
    let mut beside: Vec<Block> = Vec::new();
    let mut taken = 0.;
    let mut previous: Option<f32> = None;
    let mut first_top = 0.;
    let mut rest: Option<(Block, f32)> = None;
    let mut next = at + 1;
    while let Some(block) = blocks.get(next) {
        if contained && block.style.position.out_of_flow() {
            next += 1;
            continue;
        }
        let clears = if style.float == Float::Right { block.style.clear.1 } else { block.style.clear.0 };
        if block.style.float != Float::None || clears {
            break;
        }
        let (block_top, block_bottom) = margins(block, frame, beside_width);
        let y = taken + previous.map_or(0., |previous| previous.max(block_top));
        if y >= height {
            break;
        }
        if previous.is_none() {
            first_top = block_top;
        }
        let tall = estimate(block, frame, beside_width, window);
        previous = Some(block_bottom);
        next += 1;
        if y + tall <= height {
            beside.push(block.clone());
            taken = y + tall;
            continue;
        }
        // The lines that start above the float's bottom are shortened; the others are not.
        let (pad, _) = chrome(block, frame, beside_width);
        let lines = ((height - y - pad) / (block.style.line() * frame.zoom)).ceil().max(1.) as usize;
        match split_lines(block, frame, beside_width, lines, window) {
            Some((head, tail)) => {
                beside.push(head);
                rest = Some((tail, block_bottom));
            }
            None => beside.push(block.clone()),
        }
        taken = height.max(y + tall);
        break;
    }
    let inside = format!("{id}-{at}-beside");
    let place = Place { width: beside_width, id: &inside, contained };
    let column = v_flex().flex_1().min_w_0().child(stack_parts(&beside, frame, place, (false, false), window, cx));
    let row = h_flex().w_full().items_start().map(|d| if style.float == Float::Right { d.child(column).child(element) } else { d.child(element).child(column) });
    let after = if rest.is_some() || taken < height { 0. } else { previous.unwrap_or(0.) };
    let mut units = vec![(first_top, after, row.into_any_element())];
    if let Some((tail, bottom)) = rest {
        units.push((0., bottom, render_block(&tail, frame, width, &format!("{id}-{at}-rest"), contained, window, cx)));
    }
    (units, next)
}

/// The absolutely positioned boxes among `children` and inside the ones not positioned.
fn absolutes_in<'a>(children: &'a [Block], out: &mut Vec<&'a Block>) {
    for child in children {
        if child.style.position.out_of_flow() {
            out.push(child);
        } else if child.style.position == Position::Static {
            match &child.content {
                Content::Blocks(inner) => absolutes_in(inner, out),
                Content::Table(rows) => rows.iter().for_each(|row| absolutes_in(row, out)),
                Content::Text(_) | Content::Rule => {}
            }
        }
    }
}

/// The absolutely positioned boxes whose containing block is `block`.
fn absolutes(block: &Block) -> Vec<&Block> {
    let mut out = Vec::new();
    match &block.content {
        Content::Blocks(children) => absolutes_in(children, &mut out),
        Content::Table(rows) => rows.iter().for_each(|row| absolutes_in(row, &mut out)),
        Content::Text(_) | Content::Rule => {}
    }
    out
}

/// The most top-level blocks after a float it may wrap: a float beside more than this is rare,
/// and each group draws as one row of the virtualized column.
const WRAP_SPAN: usize = 12;

/// Each top-level float's group: the blocks it may wrap, up to one that clears it.
fn float_groups(blocks: &[Block]) -> Vec<Option<usize>> {
    let mut owners = vec![None; blocks.len()];
    let mut index = 0;
    while let Some(block) = blocks.get(index) {
        if block.style.float == Float::None {
            index += 1;
            continue;
        }
        let right = block.style.float == Float::Right;
        let mut end = index + 1;
        while let Some(next) = blocks.get(end) {
            let clears = if right { next.style.clear.1 } else { next.style.clear.0 };
            if clears || end - index > WRAP_SPAN {
                break;
            }
            end += 1;
        }
        for owner in &mut owners[index..end] {
            *owner = Some(index);
        }
        index = end;
    }
    owners
}

/// An absolutely positioned box in its containing block of `cb` (its height when known): at its
/// offsets, its own width, the room its offsets leave, or the width its content takes.
fn render_absolute(block: &Block, frame: &Frame, cb: (f32, Option<f32>), id: &str, window: &mut Window, cx: &mut App) -> AnyElement {
    let style = &block.style;
    let resolve = |len: Len, of: f32| (len != Len::Auto).then(|| frame.px(len, of));
    let [top, right, bottom, left] = style.inset;
    let height = cb.1.unwrap_or(cb.0);
    let (top, right, bottom, left) = (resolve(top, height), resolve(right, cb.0), resolve(bottom, height), resolve(left, cb.0));
    let (param, fixed) = match (style.width, left, right) {
        (Len::Auto, Some(left), Some(right)) => ((cb.0 - left - right).max(0.), true),
        (Len::Auto, ..) => {
            let room = (cb.0 - left.unwrap_or(0.)).max(0.);
            let (margin_left, margin_right) = (frame.px(style.margin[3], cb.0), frame.px(style.margin[1], cb.0));
            (margin_left + max_content(block, frame, (room - margin_left - margin_right).max(0.), window) + margin_right, true)
        }
        _ => (cb.0, false),
    };
    div()
        .absolute()
        .map(|d| match (left, right) {
            (Some(left), _) => d.left(px(left)),
            (None, Some(right)) => d.right(px(right)),
            (None, None) => d.left_0(),
        })
        .map(|d| match (top, bottom) {
            (Some(top), _) => d.top(px(top)),
            (None, Some(bottom)) => d.bottom(px(bottom)),
            (None, None) => d.top_0(),
        })
        .when(fixed, |d| d.w(px(param)))
        .child(render_block(block, frame, param, id, true, window, cx))
        .into_any_element()
}

/// Blocks stacked with their margins collapsed between them.
fn stack(blocks: &[Block], frame: &Frame, width: f32, id: &str, contained: bool, window: &mut Window, cx: &mut App) -> Div {
    stack_parts(blocks, frame, Place { width, id, contained }, (true, true), window, cx)
}

/// `stack`, with or without the first block's top margin and the last one's bottom margin. A
/// float takes the blocks that wrap around it; a box positioned in a containing block leaves the
/// flow to it.
fn stack_parts(blocks: &[Block], frame: &Frame, place: Place, (leading, trailing): (bool, bool), window: &mut Window, cx: &mut App) -> Div {
    let Place { width, id, contained } = place;
    let mut units: Vec<Unit> = Vec::new();
    let mut index = 0;
    while let Some(block) = blocks.get(index) {
        if contained && block.style.position.out_of_flow() {
            index += 1;
            continue;
        }
        if block.style.float != Float::None {
            let (group, next) = float_group(blocks, index, frame, place, window, cx);
            units.extend(group);
            index = next;
            continue;
        }
        let (top, bottom) = margins(block, frame, width);
        units.push((top, bottom, render_block(block, frame, width, &format!("{id}-{index}"), contained, window, cx)));
        index += 1;
    }
    let mut column = v_flex().w_full().min_w_0();
    let mut previous: Option<f32> = None;
    for (top, bottom, element) in units {
        let gap = match previous {
            Some(previous) => previous.max(top),
            None if leading => top,
            None => 0.,
        };
        if gap > 0. {
            column = column.child(div().h(px(gap)).flex_none());
        }
        column = column.child(element);
        previous = Some(bottom);
    }
    if let Some(previous) = previous.filter(|p| *p > 0. && trailing) {
        column = column.child(div().h(px(previous)).flex_none());
    }
    column
}

/// A block's box: its side margins, borders, padding and background around its content.
fn render_block(block: &Block, frame: &Frame, width: f32, id: &str, contained: bool, window: &mut Window, cx: &mut App) -> AnyElement {
    let style = &block.style;
    let Widths { left, right, padding, borders, box_width, outer, inner } = widths(block, frame, width);
    let border_width = |index: usize| borders[index].map_or(0., |(w, _)| w);
    // A positioned box is the containing block of the absolutely positioned boxes inside it.
    let holds = contained || style.position != Position::Static;
    let centered = style.margin[1] == Len::Auto && style.margin[3] == Len::Auto && box_width.is_some();
    let lit = frame.highlight.is_some_and(|active| block.ids.contains(&active));
    let content: AnyElement = match &block.content {
        Content::Text(inlines) => paragraph(block, inlines, frame, inner, id, window, cx),
        Content::Blocks(children) => stack(children, frame, inner, id, holds, window, cx).into_any_element(),
        Content::Rule => div().w_full().h_0().border_t_1().border_color(style.color.unwrap_or(rgb(0x808080).into())).into_any_element(),
        Content::Table(rows) => {
            let columns = rows.iter().map(|row| row.iter().map(|cell| cell.style.span).sum::<usize>()).max().unwrap_or(1).max(1);
            v_flex()
                .w_full()
                .gap(px(2. * frame.zoom))
                .children(rows.iter().enumerate().map(|(r, row)| {
                    h_flex().w_full().items_stretch().gap(px(2. * frame.zoom)).children(row.iter().enumerate().map(|(c, cell)| {
                        let share = cell.style.span as f32 / columns as f32;
                        div()
                            .flex_grow(share)
                            .flex_basis(relative(share))
                            .min_w_0()
                            .child(render_block(cell, frame, inner * share, &format!("{id}-{r}-{c}"), holds, window, cx))
                    }))
                }))
                .into_any_element()
        }
    };
    let marker = block.marker.as_ref().map(|marker| {
        div()
            .absolute()
            .right_full()
            .top_0()
            .pr(px(6. * frame.zoom))
            .whitespace_nowrap()
            .text_size(px(style.size * frame.zoom))
            .line_height(px(style.line() * frame.zoom))
            .text_color(style.color.unwrap_or(frame.ink))
            .font_family(frame.family(style))
            .child(marker.clone())
    });
    div()
        .relative()
        .min_w_0()
        .map(|d| match box_width {
            Some(w) => d.w(px(w)).max_w_full(),
            None => d.w_full(),
        })
        .when(centered, |d| d.mx_auto())
        .when(!centered, |d| d.ml(px(left)).mr(px(right)))
        .pt(px(padding[0]))
        .pr(px(padding[1]))
        .pb(px(padding[2]))
        .pl(px(padding[3]))
        .when_some(style.background, |d, bg| d.bg(bg))
        .when_some(borders[0], |d, (w, c)| d.border_t(px(w)).border_color(c))
        .when_some(borders[1], |d, (w, c)| d.border_r(px(w)).border_color(c))
        .when_some(borders[2], |d, (w, c)| d.border_b(px(w)).border_color(c))
        .when_some(borders[3], |d, (w, c)| d.border_l(px(w)).border_color(c))
        .when(style.hidden, |d| d.invisible())
        .text_color(style.color.unwrap_or(frame.ink))
        .font_family(frame.family(style))
        .text_size(px(style.size * frame.zoom))
        .when(style.position == Position::Relative, |d| {
            let [top, right, bottom, left] = style.inset;
            let x = if left != Len::Auto { frame.px(left, width) } else if right != Len::Auto { -frame.px(right, width) } else { 0. };
            let y = if top != Len::Auto { frame.px(top, width) } else if bottom != Len::Auto { -frame.px(bottom, width) } else { 0. };
            d.left(px(x)).top(px(y))
        })
        .when_some(block_height(block, frame, width), |d, height| d.h(px(height)))
        .children(marker)
        .child(content)
        .when(style.position != Position::Static, |d| {
            let cb = (outer - border_width(1) - border_width(3)).max(0.);
            d.children(absolutes(block).into_iter().enumerate().map(|(at, child)| render_absolute(child, frame, (cb, None), &format!("{id}-abs-{at}"), window, cx)))
        })
        .when(lit, |d| {
            d.child(div().absolute().top(px(-4.)).left(px(-4.)).right(px(-4.)).bottom(px(-4.)).border_2().border_color(narration_color()))
        })
        .into_any_element()
}

/// The chapter's top-level blocks: the body's children, and the body's box around them.
fn body_of(page: &Page) -> (Option<Arc<Style>>, Option<Arc<Style>>, Vec<Block>) {
    let Some(root) = &page.root else { return (None, None, Vec::new()) };
    let html = root.style.clone();
    let Content::Blocks(children) = &root.content else {
        return (Some(html), None, vec![root.clone()]);
    };
    match children.as_slice() {
        [body] if matches!(body.style.display, Display::Block) => match &body.content {
            Content::Blocks(blocks) => (Some(html), Some(body.style.clone()), blocks.clone()),
            _ => {
                let inner = Style {
                    display: Display::Block,
                    margin: [Len::Px(0.); 4],
                    padding: [Len::Px(0.); 4],
                    border: [None; 4],
                    background: None,
                    ..body.style.as_ref().clone()
                };
                let block = Block { style: Arc::new(inner), content: body.content.clone(), marker: None, ids: body.ids.clone() };
                (Some(html), Some(body.style.clone()), vec![block])
            }
        },
        _ => (Some(html), None, children.clone()),
    }
}

/// Every id's top-level block, for anchors and narration.
fn anchor_blocks(page: &Page, blocks: &[Block]) -> HashMap<String, usize> {
    fn walk(block: &Block, top: usize, out: &mut HashMap<usize, usize>) {
        for id in &block.ids {
            out.entry(*id).or_insert(top);
        }
        match &block.content {
            Content::Blocks(children) => children.iter().for_each(|child| walk(child, top, out)),
            Content::Table(rows) => rows.iter().flatten().for_each(|cell| walk(cell, top, out)),
            Content::Text(inlines) => {
                for inline in inlines {
                    if let Inline::Text { anchors, .. } = inline {
                        for id in anchors {
                            out.entry(*id).or_insert(top);
                        }
                    }
                }
            }
            Content::Rule => {}
        }
    }
    let mut by_id = HashMap::new();
    for (top, block) in blocks.iter().enumerate() {
        walk(block, top, &mut by_id);
    }
    by_id.into_iter().filter_map(|(id, top)| Some((page.ids.get(id)?.clone(), top))).collect()
}

/// `EpubNarration`'s state: the cue playing, the sounds opened, and whether playback failed.
#[derive(Default)]
struct Narration {
    index: usize,
    playing: bool,
    failed: bool,
    players: HashMap<usize, Player>,
    /// Sounds still opening, with what to do once they have.
    opening: HashSet<usize>,
    current: Option<usize>,
    active: Option<String>,
    ticker: Option<Task<()>>,
    reports: Vec<Task<()>>,
}

pub struct EpubView {
    book: Arc<Book>,
    size: u64,
    index: usize,
    anchor: Option<String>,
    zoom: f32,
    page: Option<Arc<Page>>,
    loading: bool,
    error: Option<String>,
    list: ListState,
    blocks: Arc<Vec<Block>>,
    body: Option<Arc<Style>>,
    html: Option<Arc<Style>>,
    anchors: HashMap<String, usize>,
    faces: Rc<Faces>,
    registered: HashSet<String>,
    sounds: Rc<HashMap<usize, Entity<AudioPreview>>>,
    videos: Rc<Vec<Option<Arc<MediaFile>>>>,
    /// Each top-level block's float group, by the float's index.
    groups: Rc<Vec<Option<usize>>>,
    rasters: Rc<Rasters>,
    narration: Narration,
    viewport: Rc<Cell<Size<Pixels>>>,
    book_id: usize,
    _load: Option<Task<()>>,
}

impl EpubView {
    pub fn new(book: Book, size: u64, cx: &mut Context<Self>) -> Self {
        let first = book.first;
        let mut this = Self {
            book: Arc::new(book),
            size,
            index: first,
            anchor: None,
            zoom: 1.,
            page: None,
            loading: true,
            error: None,
            list: ListState::new(0, ListAlignment::Top, px(1200.)),
            blocks: Arc::default(),
            body: None,
            html: None,
            anchors: HashMap::new(),
            faces: Rc::default(),
            registered: HashSet::new(),
            sounds: Rc::default(),
            videos: Rc::default(),
            groups: Rc::default(),
            rasters: Rc::default(),
            narration: Narration::default(),
            viewport: Rc::default(),
            book_id: NEXT_BOOK.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            _load: None,
        };
        this.show(first, None, cx);
        this
    }

    fn label(&self, index: usize) -> String {
        self.book
            .chapters
            .get(index)
            .and_then(|c| c.title.clone())
            .or_else(|| (index == self.index).then(|| self.page.as_ref().and_then(|p| p.title.clone())).flatten())
            .unwrap_or_else(|| t_with("Chapter {number}", &[("number", &(index + 1).to_string())]))
    }

    /// `setLocation`: another chapter loads; the same one scrolls to the anchor.
    fn show(&mut self, index: usize, anchor: Option<String>, cx: &mut Context<Self>) {
        if index == self.index && self.page.is_some() && !self.loading {
            self.anchor = anchor;
            self.reveal(cx);
            cx.notify();
            return;
        }
        self.stop_narration();
        self.index = index;
        self.anchor = anchor;
        self.loading = true;
        self.error = None;
        let book = self.book.clone();
        self._load = Some(cx.spawn(async move |this, cx| {
            let page = cx
                .background_executor()
                .spawn(async move {
                    let page = book.page(index)?;
                    let videos: Vec<Option<Arc<MediaFile>>> = page.videos.iter().map(|video| MediaFile::write(&video.bytes, &video.name)).collect();
                    Ok::<_, &'static str>((page, videos))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.index != index {
                    return;
                }
                this.loading = false;
                match page {
                    Ok((page, videos)) => {
                        this.videos = Rc::new(videos);
                        this.set_page(page, cx);
                    }
                    Err(error) => this.error = Some(error.into()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn set_page(&mut self, page: Page, cx: &mut Context<Self>) {
        let mut faces = (*self.faces).clone();
        for (family, bold, italic, bytes) in &page.fonts {
            let key = format!("{}|{bold}|{italic}", family.to_ascii_lowercase());
            let name = format!("T3 Book {} {}", self.book_id, family);
            if self.registered.insert(key)
                && let Some(renamed) = super::font::renamed(bytes, &name)
            {
                let _ = cx.text_system().add_fonts(vec![std::borrow::Cow::Owned(renamed)]);
            }
            faces.insert(family.to_ascii_lowercase(), name.into());
        }
        self.faces = Rc::new(faces);
        let mut sounds = HashMap::new();
        for (index, sound) in page.sounds.iter().enumerate() {
            if page.narration.iter().any(|cue| cue.sound == index) {
                continue;
            }
            let name = sound.name.clone();
            let bytes = sound.bytes.clone();
            sounds.insert(index, cx.new(|cx| AudioPreview::embedded(name, bytes, cx)));
        }
        self.sounds = Rc::new(sounds);
        let (html, body, blocks) = body_of(&page);
        let groups = float_groups(&blocks);
        self.anchors = anchor_blocks(&page, &blocks)
            .into_iter()
            .map(|(anchor, top)| (anchor, groups.get(top).copied().flatten().unwrap_or(top)))
            .collect();
        self.groups = Rc::new(groups);
        self.list.reset(blocks.len());
        self.blocks = Arc::new(blocks);
        self.html = html;
        self.body = body;
        self.rasters = Rc::default();
        self.page = Some(Arc::new(page));
        self.reveal(cx);
    }

    /// `goToAnchor`: the anchor's block at the top, or the page's top.
    fn reveal(&mut self, cx: &mut Context<Self>) {
        let item = self.anchor.as_ref().and_then(|anchor| self.anchors.get(anchor)).copied().unwrap_or(0);
        self.list.scroll_to(ListOffset { item_ix: item, offset_in_item: px(0.) });
        cx.notify();
    }

    fn follow(&mut self, link: Link, cx: &mut Context<Self>) {
        match link {
            Link::Web(url) => super::open_external(&url, cx),
            Link::Chapter { index, anchor } => self.show(index, anchor, cx),
        }
    }

    fn set_zoom(&mut self, zoom: f32, cx: &mut Context<Self>) {
        self.zoom = zoom;
        self.list.remeasure();
        cx.notify();
    }

    fn cues(&self) -> &[Cue] {
        self.page.as_ref().map_or(&[], |page| page.narration.as_slice())
    }

    fn stop_narration(&mut self) {
        self.narration = Narration::default();
    }

    /// `toggle`: pauses, or plays the current cue from where it stood.
    fn toggle_narration(&mut self, cx: &mut Context<Self>) {
        if self.narration.playing {
            self.narration.playing = false;
            self.narration.ticker = None;
            if let Some(player) = self.narration.current.and_then(|sound| self.narration.players.get_mut(&sound)) {
                player.pause();
            }
            cx.notify();
            return;
        }
        let Some(cue) = self.cues().get(self.narration.index).cloned() else { return };
        self.narration.failed = false;
        self.narration.playing = true;
        self.play_cue(cue, true, cx);
        cx.notify();
    }

    fn play_cue(&mut self, cue: Cue, resume: bool, cx: &mut Context<Self>) {
        let Some(sound) = self.page.as_ref().and_then(|page| page.sounds.get(cue.sound)).cloned() else {
            return self.fail_narration(cx);
        };
        if !self.narration.players.contains_key(&cue.sound) {
            if !self.narration.opening.insert(cue.sound) {
                return;
            }
            let bytes = sound.bytes.clone();
            let index = cue.sound;
            self.narration.reports.push(cx.spawn(async move |this, cx| {
                let opened = cx.background_executor().spawn(async move { Player::open_shared(bytes) }).await;
                let events = this
                    .update(cx, |this, cx| {
                        this.narration.opening.remove(&index);
                        match opened {
                            Ok((player, events)) => {
                                this.narration.players.insert(index, player);
                                if this.narration.playing
                                    && let Some(cue) = this.cues().get(this.narration.index).cloned()
                                {
                                    this.play_cue(cue, false, cx);
                                }
                                Some(events)
                            }
                            Err(_) => {
                                this.fail_narration(cx);
                                None
                            }
                        }
                    })
                    .ok()
                    .flatten();
                let Some(events) = events else { return };
                while let Ok(report) = events.recv().await {
                    let alive = this
                        .update(cx, |this, cx| match report {
                            Report::Ended => {
                                if let Some(player) = this.narration.players.get_mut(&index) {
                                    player.ended();
                                }
                                if this.narration.playing && this.narration.current == Some(index) {
                                    this.advance(cx);
                                }
                            }
                            Report::Failed => this.fail_narration(cx),
                        })
                        .is_ok();
                    if !alive {
                        return;
                    }
                }
            }));
            return;
        }
        let same = self.narration.current == Some(cue.sound);
        if let Some(previous) = self.narration.current.filter(|current| *current != cue.sound)
            && let Some(player) = self.narration.players.get_mut(&previous)
        {
            player.pause();
        }
        let Some(player) = self.narration.players.get_mut(&cue.sound) else { return };
        if !(resume && same) {
            player.pause();
            player.play_from(Duration::from_secs_f64(cue.begin));
        } else if !player.playing() {
            player.toggle();
        }
        self.narration.current = Some(cue.sound);
        self.mark(cue.anchor.clone(), cx);
        self.narration.ticker = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(NARRATION_TICK).await;
                if this.update(cx, |this, cx| this.synchronize(cx)).is_err() {
                    return;
                }
            }
        }));
    }

    /// `synchronize`: past the cue's end, on to the next.
    fn synchronize(&mut self, cx: &mut Context<Self>) {
        if !self.narration.playing {
            self.narration.ticker = None;
            return;
        }
        let Some(cue) = self.cues().get(self.narration.index).cloned() else { return };
        let elapsed = self.narration.players.get(&cue.sound).map(|p| p.elapsed().as_secs_f64());
        if let (Some(elapsed), Some(end)) = (elapsed, cue.end)
            && elapsed >= end
        {
            self.advance(cx);
        }
    }

    /// `advance`: the next cue, playing on without a seek when it continues the same sound.
    fn advance(&mut self, cx: &mut Context<Self>) {
        let previous = self.cues().get(self.narration.index).cloned();
        self.narration.index += 1;
        let Some(next) = self.cues().get(self.narration.index).cloned() else {
            return self.finish_narration(cx);
        };
        let playing = self.narration.players.get(&next.sound).is_some_and(Player::playing);
        let continues = previous.is_some_and(|previous| {
            previous.sound == next.sound && previous.end.is_some_and(|end| (next.begin - end).abs() <= 0.02)
        });
        if continues && playing {
            self.mark(next.anchor.clone(), cx);
        } else {
            self.play_cue(next, false, cx);
        }
        cx.notify();
    }

    fn finish_narration(&mut self, cx: &mut Context<Self>) {
        if let Some(player) = self.narration.current.and_then(|sound| self.narration.players.get_mut(&sound)) {
            player.pause();
        }
        self.narration.playing = false;
        self.narration.ticker = None;
        self.narration.index = 0;
        self.narration.current = None;
        self.mark(None, cx);
    }

    fn fail_narration(&mut self, cx: &mut Context<Self>) {
        self.finish_narration(cx);
        self.narration.failed = true;
        cx.notify();
    }

    /// `mark`: the cue's element outlined, and brought into view when it is out of it.
    fn mark(&mut self, anchor: Option<String>, cx: &mut Context<Self>) {
        if self.narration.active == anchor {
            return;
        }
        if let Some(item) = anchor.as_ref().and_then(|anchor| self.anchors.get(anchor)).copied()
            && (self.list.item_is_above_viewport(item) == Some(true) || self.list.item_is_below_viewport(item) == Some(true))
        {
            self.list.scroll_to_reveal_item(item);
        }
        self.narration.active = anchor;
        cx.notify();
    }

    fn render_narration(&self, cx: &mut Context<Self>) -> AnyElement {
        let playing = self.narration.playing;
        let button = crate::ui::dialog::button(
            "epub-narration",
            Some(if playing { Lucide::Pause } else { Lucide::Headphones }),
            if playing { t("Pause narration") } else { t("Read aloud") },
            crate::ui::dialog::Variant::Outline,
            cx,
        )
        .h(px(28.))
        .px(px(9.))
        .gap(px(6.))
        .on_click(cx.listener(|this, _, _, cx| this.toggle_narration(cx)));
        h_flex()
            .min_h(px(44.))
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap_2()
            .border_b_1()
            .border_color(cx.theme().border.opacity(0.6))
            .px_3()
            .py_1()
            .child(button)
            .when(self.narration.failed, |d| d.child(div().tw_xs().child(t("Could not play narration."))))
            .into_any_element()
    }

    fn frame(&self, window: &mut Window, cx: &mut Context<Self>, zoom: f32) -> Frame {
        let theme = cx.theme();
        let page = self.page.clone().unwrap_or_default();
        let dark = theme.is_dark() && !page.styled && page.fixed.is_none();
        let fallback = theme.font_family.clone();
        Frame {
            zoom,
            ink: if dark { white() } else { black() },
            link: if dark { super::epub_doc::dark_link() } else { rgb(0x0000ee).into() },
            serif: generic(window, &["Times New Roman", "Liberation Serif", "Tinos", "Nimbus Roman", "DejaVu Serif", "FreeSerif", "Noto Serif"], &fallback),
            sans: generic(window, &["Arial", "Helvetica", "Liberation Sans", "Arimo", "Nimbus Sans", "DejaVu Sans"], &fallback),
            mono: theme.mono_font_family.clone(),
            faces: self.faces.clone(),
            highlight: self.narration.active.as_ref().and_then(|anchor| page.ids.iter().position(|id| id == anchor)),
            view: cx.entity().downgrade(),
            view_id: cx.entity_id(),
            page,
            sounds: self.sounds.clone(),
            videos: self.videos.clone(),
            rasters: self.rasters.clone(),
            scale: window.scale_factor(),
        }
    }

    fn render_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(page) = self.page.clone() else { return super::loading(cx) };
        let pane = self.viewport.get();
        let (pane_w, pane_h) = (f32::from(pane.width), f32::from(pane.height));
        let dark = cx.theme().is_dark() && !page.styled && page.fixed.is_none();
        let paper: Hsla = if dark { rgb(0x121212).into() } else { white() };
        let watch = {
            let viewport = self.viewport.clone();
            let view = cx.entity().downgrade();
            canvas(
                move |bounds, window, cx| {
                    if viewport.replace(bounds.size) != bounds.size {
                        let view = view.clone();
                        window.defer(cx, move |_, cx| {
                            let _ = view.update(cx, |this, cx| {
                                this.list.remeasure();
                                cx.notify();
                            });
                        });
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full()
        };
        if let Some((fw, fh)) = page.fixed {
            let scale = if pane_w > 0. && pane_h > 0. { (pane_w / fw).min(pane_h / fh) * self.zoom } else { 0. };
            let frame = self.frame(window, cx, scale);
            let blocks = self.blocks.clone();
            let content: AnyElement = if page.image_page && blocks.len() <= 1 {
                // `html,body{width:100%;height:100%;margin:0}`: the picture fills the page.
                let element = blocks.first().and_then(|block| match &block.content {
                    Content::Text(inlines) => inlines.iter().find_map(|inline| match inline {
                        Inline::Picture(picture) => {
                            let device = (fw * scale * frame.scale).ceil() as u32;
                            let image = frame.rasters.get(picture_key(picture), device, Source::Bitmap(picture.bytes.clone()), frame.view.clone(), window, cx);
                            Some(div().size_full().when_some(image, |d, image| d.child(img(image).size_full().object_fit(ObjectFit::Fill))).into_any_element())
                        }
                        Inline::Svg { markup, .. } => Some(render_svg(markup, (fw, fh), &frame, fw * scale, window, cx)),
                        _ => None,
                    }),
                    _ => None,
                });
                element.unwrap_or_else(|| div().into_any_element())
            } else {
                let body = self.body.clone().unwrap_or_default();
                let width = fw * scale;
                let inner = width - frame.px(body.margin[1], width) - frame.px(body.margin[3], width);
                div()
                    .size_full()
                    .pt(px(frame.px(body.margin[0], width)))
                    .pl(px(frame.px(body.margin[3], width)))
                    .pr(px(frame.px(body.margin[1], width)))
                    .when_some(body.background, |d, bg| d.bg(bg))
                    .child(stack(&blocks, &frame, inner, "epub-fixed", true, window, cx))
                    .into_any_element()
            };
            // The page is the initial containing block of the boxes no positioned box holds.
            let mut positioned = Vec::new();
            absolutes_in(&self.blocks, &mut positioned);
            let page_size = (fw * scale, Some(fh * scale));
            let positioned: Vec<AnyElement> = positioned
                .into_iter()
                .enumerate()
                .map(|(at, block)| render_absolute(block, &frame, page_size, &format!("epub-fixed-abs-{at}"), window, cx))
                .collect();
            return div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(watch)
                .child(
                    div()
                        .id("epub-fixed-scroll")
                        .size_full()
                        .overflow_scroll()
                        .child(
                            div()
                                .relative()
                                .mx_auto()
                                .w(px(fw * scale))
                                .h(px(fh * scale))
                                .overflow_hidden()
                                .bg(white())
                                .debug_selector(|| "Book page".into())
                                .child(content)
                                .children(positioned),
                        ),
                )
                .into_any_element();
        }
        let zoom = self.zoom;
        let frame = Rc::new(self.frame(window, cx, zoom));
        let blocks = self.blocks.clone();
        let body = self.body.clone().unwrap_or_default();
        let html_bg = self.html.as_ref().and_then(|html| html.background);
        let background = body.background.or(html_bg).unwrap_or(paper);
        let count = blocks.len();
        let groups = self.groups.clone();
        let list = list(self.list.clone(), move |index, window, cx| {
            let Some(block) = blocks.get(index) else { return div().into_any_element() };
            // A float's group draws in the float's row; the blocks it took draw nothing.
            let group = match groups.get(index).copied().flatten() {
                Some(owner) if owner != index => return div().into_any_element(),
                Some(_) => Some(index + 1 + groups[index + 1..].iter().take_while(|owner| **owner == Some(index)).count()),
                None => None,
            };
            let width = f32::from(window.viewport_size().width).min(f32::MAX);
            let pane = frame.view.upgrade().map_or(width, |view| f32::from(view.read(cx).viewport.get().width));
            let left = frame.px(body.margin[3], pane) + frame.px(body.padding[3], pane);
            let right = frame.px(body.margin[1], pane) + frame.px(body.padding[1], pane);
            let inner = (pane - left - right).max(0.);
            let last = group.map_or(index, |end| end - 1);
            let top = match group {
                Some(_) => blocks.get(index + 1).map_or(0., |next| margins(next, &frame, inner).0),
                None => margins(block, &frame, inner).0,
            };
            let gap = if index == 0 {
                frame.px(body.margin[0], pane) + frame.px(body.padding[0], pane) + top
            } else {
                margins(&blocks[index - 1], &frame, inner).1.max(top)
            };
            let bottom = if last + 1 == count {
                margins(&blocks[last], &frame, inner).1 + frame.px(body.margin[2], pane) + frame.px(body.padding[2], pane)
            } else {
                0.
            };
            let content = match group {
                Some(end) => {
                    let id = format!("epub-{index}");
                    let place = Place { width: inner, id: &id, contained: false };
                    stack_parts(&blocks[index..end], &frame, place, (false, false), window, cx).into_any_element()
                }
                None => render_block(block, &frame, inner, &format!("epub-{index}"), false, window, cx),
            };
            div()
                .w_full()
                .pl(px(left))
                .pr(px(right))
                .pt(px(gap))
                .pb(px(bottom))
                .text_color(body.color.unwrap_or(frame.ink))
                .font_family(frame.family(&body))
                .child(content)
                .into_any_element()
        })
        .flex_1()
        .min_h_0()
        .size_full();
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .bg(background)
            .debug_selector(|| "Book page".into())
            .child(watch)
            .child(list)
            .child(crate::ui::widgets::scrollbar("epub-scrollbar", &self.list, cx))
            .into_any_element()
    }
}

impl Render for EpubView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let book = self.book.clone();
        let index = self.index;
        let rtl = book.rtl;
        let previous = (0..index).rev().find(|i| book.chapters[*i].linear);
        let next = (index + 1..book.chapters.len()).find(|i| book.chapters[*i].linear);
        let mut options: Vec<(usize, Option<String>, String)> =
            book.contents.iter().map(|c| (c.index, c.anchor.clone(), c.title.clone())).collect();
        for chapter in 0..book.chapters.len() {
            if !book.contents.iter().any(|c| c.index == chapter) {
                options.push((chapter, None, self.label(chapter)));
            }
        }
        options.sort_by_key(|(index, ..)| *index);
        let selected = options.iter().position(|(i, anchor, _)| *i == index && *anchor == self.anchor);
        let choices = options
            .iter()
            .enumerate()
            .map(|(at, (_, _, title))| crate::ui::settings::kit::choice(at.to_string(), title.clone()))
            .collect();
        let view = cx.entity().downgrade();
        let picked = options.clone();
        let picker = crate::ui::settings::kit::select(
            "epub-chapter",
            choices,
            selected.map(|at| at.to_string()).unwrap_or_default(),
            move |value, _, cx| {
                let Ok(at) = value.parse::<usize>() else { return };
                let Some((chapter, anchor, _)) = picked.get(at).cloned() else { return };
                let _ = view.update(cx, |this, cx| this.show(chapter, anchor, cx));
            },
        )
        .width(280.);
        let zoom = self.zoom;
        let size = self.size;
        let count = book.chapters.len();
        let details = {
            let args = [("page", (index + 1).to_string()), ("count", count.to_string())];
            let args = args.each_ref().map(|(name, value)| (*name, value.as_str()));
            let size = if size > 0 { format!(" · {}", crate::model::file_preview::format_size(size)) } else { String::new() };
            format!("{}{size}", t_with("Chapter {page} of {count}", &args))
        };
        let reading = super::toolbar(cx)
            .px_3()
            .child(div().flex_1().min_w_0().text_color(cx.theme().muted_foreground).child(details))
            .child(
                super::action("epub-smaller", Lucide::Minus, "Decrease reading size", None, zoom > 0.5, cx).on_click(cx.listener(
                    move |this, _, _, cx| {
                        if zoom > 0.5 {
                            this.set_zoom(zoom - 0.25, cx);
                        }
                    },
                )),
            )
            .child(div().min_w(px(40.)).text_center().child(format!("{}%", (zoom * 100.).round())))
            .child(
                super::action("epub-larger", Lucide::Plus, "Increase reading size", None, zoom < 2., cx).on_click(cx.listener(
                    move |this, _, _, cx| {
                        if zoom < 2. {
                            this.set_zoom(zoom + 0.25, cx);
                        }
                    },
                )),
            )
            .child(
                super::action("epub-reset", Lucide::RotateCcw, "Reset reading size", None, zoom != 1., cx)
                    .on_click(cx.listener(move |this, _, _, cx| this.set_zoom(1., cx))),
            );
        let body: AnyElement = match (&self.error, self.loading) {
            (Some(error), _) => super::unsupported("", Some(t(error)), cx),
            (None, true) => super::loading(cx),
            (None, false) => self.render_page(window, cx),
        };
        let narration = (!self.loading && !self.cues().is_empty()).then(|| self.render_narration(cx));
        v_flex()
            .flex_1()
            .min_h_0()
            .size_full()
            .when(book.chapters.len() > 1 || book.contents.len() > 1, |d| {
                let (back, forward) = if rtl { (Lucide::ChevronRight, Lucide::ChevronLeft) } else { (Lucide::ChevronLeft, Lucide::ChevronRight) };
                d.child(
                    h_flex()
                        .min_h(px(40.))
                        .flex_none()
                        .gap_2()
                        .border_b_1()
                        .border_color(cx.theme().border.opacity(0.6))
                        .px_3()
                        .tw_xs()
                        .when(rtl, |d| d.flex_row_reverse())
                        .child(
                            super::action("epub-previous", back, "Previous chapter", None, previous.is_some(), cx)
                                .when_some(previous, |d, previous| d.on_click(cx.listener(move |this, _, _, cx| this.show(previous, None, cx)))),
                        )
                        .child(div().min_w_0().flex_1().child(picker))
                        .child(
                            super::action("epub-next", forward, "Next chapter", None, next.is_some(), cx)
                                .when_some(next, |d, next| d.on_click(cx.listener(move |this, _, _, cx| this.show(next, None, cx)))),
                        ),
                )
            })
            .child(reading)
            .children(narration)
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::{WRAP_SPAN, float_groups};
    use crate::ui::right_panel::preview::epub_doc::{Block, Content, Float, Style};
    use std::sync::Arc;

    fn block(float: Float, clear: (bool, bool)) -> Block {
        Block { style: Arc::new(Style { float, clear, ..Style::default() }), content: Content::Text(Vec::new()), marker: None, ids: Vec::new() }
    }

    #[test]
    fn top_level_floats_take_the_blocks_they_may_wrap() {
        let plain = || block(Float::None, (false, false));
        let blocks = vec![plain(), block(Float::Left, (false, false)), plain(), plain(), block(Float::None, (true, false)), plain()];
        assert_eq!(float_groups(&blocks), [None, Some(1), Some(1), Some(1), None, None]);
        // A right float is not cleared by `clear: left`.
        let blocks = vec![block(Float::Right, (false, false)), block(Float::None, (true, false)), block(Float::None, (false, true))];
        assert_eq!(float_groups(&blocks), [Some(0), Some(0), None]);
        let long: Vec<Block> = std::iter::once(block(Float::Left, (false, false))).chain((0..20).map(|_| plain())).collect();
        let groups = float_groups(&long);
        assert_eq!(groups.iter().filter(|owner| **owner == Some(0)).count(), WRAP_SPAN + 1);
    }
}
