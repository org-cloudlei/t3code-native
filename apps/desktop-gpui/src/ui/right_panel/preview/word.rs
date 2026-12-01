//! A Word document as `word-document.ts` holds it open: BetterOffice's engine session lays it out
//! once (its first pages before the first paint, the rest a step at a time between paints), builds
//! a page's display list when the page paints, and rasterizes it with the facade's tiny-skia
//! backend. The same display list gives the page's selectable text and links (`word-text.ts`), and
//! a bookmark's page and height.

use super::text_layer::PageText;
use betteroffice_docx::fonts::{FontManager, LastResortOffice};
use docx_edit as edit;
use docx_layout as layout;
use docx_parse as parse;
use docx_raster as raster;
use ooxml_text::{FontId, FontStore};
use layout::display_list::{DisplayList, DisplayPage, DocAttrs, Primitive, TableCellRef};
use layout::measure_blocks::FontRequirement;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use unicode_segmentation::UnicodeSegmentation;

/// `firstPages`: laid out before the first paint.
const FIRST_PAGES: usize = 3;
/// `stepBudget`: how long one layout step may hold back a paint that waits behind it, in ms.
const STEP_BUDGET: f64 = 24.;
/// Built pages kept either side of the page painted last.
const KEPT_AROUND: usize = 3;
/// The family layout measures a run with when it names none.
const DEFAULT_FAMILY: &str = "Calibri";

/// Where a link in the document leads (`WordLink`).
#[derive(Clone, Debug, PartialEq)]
pub enum WordLink {
    /// A web or mail address the system browser opens.
    External(String),
    /// A bookmark in the same document, such as a table of contents entry's heading.
    Internal(String),
}

/// `externalUrl`: a link address, normalized, when the host may open it.
pub fn external_url(href: &str) -> Option<String> {
    let url = url::Url::parse(href).ok()?;
    matches!(url.scheme(), "http" | "https" | "mailto").then(|| url.to_string())
}

/// `wordLink`.
pub fn word_link(href: Option<&str>) -> Option<WordLink> {
    let href = href.filter(|href| !href.is_empty())?;
    if let Some(bookmark) = href.strip_prefix('#') {
        return (!bookmark.is_empty()).then(|| WordLink::Internal(bookmark.to_owned()));
    }
    external_url(href).map(WordLink::External)
}

/// A span of the text layer that leads somewhere or names itself: its box as fractions of the
/// page, where it leads, and its tooltip.
#[derive(Clone, Debug, PartialEq)]
pub struct LinkBox {
    pub rect: [f32; 4],
    pub link: Option<WordLink>,
    pub title: Option<String>,
}

/// A page's text layer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PageWords {
    pub text: PageText,
    pub links: Vec<LinkBox>,
}

/// The fonts layout measures and the raster draws with: the facade's `FontRegistry` for a
/// document opened without application fonts.
#[derive(Default)]
struct Fonts {
    store: FontStore,
    chains: HashMap<String, Vec<FontId>>,
    embedded: HashMap<String, usize>,
    resolved: HashSet<(String, Vec<String>)>,
    views: HashMap<(FontId, String), FontId>,
    /// Faces each chain key draws its family with, as opposed to a fallback's.
    own: HashSet<(String, FontId)>,
    registrations: usize,
}

fn chain_key(family: &str, bold: bool, italic: bool) -> String {
    format!("{}|{}|{}", family.trim().to_lowercase(), u8::from(bold), u8::from(italic))
}

impl Fonts {
    fn register_bytes(&mut self, bytes: &[u8]) -> Option<FontId> {
        if bytes.len() > 32 * 1024 * 1024 || self.registrations >= 4_096 {
            return None;
        }
        if self.store.face_count() >= 256 && self.store.find_face(bytes).is_none() {
            return None;
        }
        self.store.register_slice(bytes).ok()
    }

    /// A face into `key`'s chain: an embedded one ahead of the bundled ones, in its order.
    fn insert(&mut self, key: String, id: FontId, embedded: bool) {
        if embedded {
            self.own.insert((key.clone(), id));
        }
        let chain = self.chains.entry(key.clone()).or_default();
        if !embedded && chain.contains(&id) {
            return;
        }
        if embedded {
            let at = self.embedded.entry(key).or_default();
            chain.insert(*at, id);
            *at += 1;
        } else {
            chain.push(id);
        }
        self.registrations += 1;
    }

    /// `base` measured as Word measures `family`; `base` itself when `family` has no metrics.
    fn measured_as(&mut self, base: FontId, family: &str) -> FontId {
        let owner = self.store.byte_owner(base).unwrap_or(base);
        let key = (owner, family.trim().to_lowercase());
        if let Some(view) = self.views.get(&key) {
            return *view;
        }
        let view = self.store.register_named_substitute(base, family).unwrap_or(base);
        self.views.insert(key, view);
        view
    }

    fn load_embedded(&mut self, parts: &[(String, Vec<u8>)]) {
        let part = |path: &str| parts.iter().find(|(name, _)| name == path).map(|(_, bytes)| bytes.as_slice());
        let fonts = betteroffice_docx::fonts::embedded_font_definitions(
            "word/fontTable.xml",
            part("word/fontTable.xml").unwrap_or_default(),
            part("word/_rels/fontTable.xml.rels").unwrap_or_default(),
            part,
        );
        for font in fonts {
            if font.family.trim().is_empty() {
                continue;
            }
            if let Some(id) = self.register_bytes(&font.data) {
                self.insert(chain_key(&font.family, font.bold, font.italic), id, true);
            }
        }
    }

    fn resolve(&mut self, manager: &FontManager, requirements: &[FontRequirement]) {
        for request in requirements {
            let key = chain_key(&request.family, request.bold, request.italic);
            let resolved = (key.clone(), request.scripts.clone());
            if self.resolved.contains(&resolved) {
                continue;
            }
            let family = if request.family.trim().is_empty() { DEFAULT_FAMILY } else { request.family.as_str() };
            let (faces, glyph) = manager.resolve_with_glyph_fallback(
                family,
                request.bold,
                request.italic,
                &request.scripts,
                LastResortOffice::Word,
            );
            let primary = manager.resolves_family_face(family, request.bold, request.italic);
            let own = (!request.scripts.is_empty())
                .then(|| manager.resolve(family, request.bold, request.italic, &[], LastResortOffice::Word));
            let mut deferred = None;
            let mut scripts = Vec::new();
            for (index, face) in faces.into_iter().enumerate() {
                let Some(base) = face.load().ok().and_then(|bytes| self.register_bytes(&bytes)) else {
                    continue;
                };
                let script = own.as_ref().is_some_and(|own| {
                    !own.iter().any(|known| known.family == face.family && known.bold == face.bold && known.italic == face.italic)
                });
                if script {
                    scripts.push(base);
                    continue;
                }
                let id = self.measured_as(base, face.measure_as.as_deref().unwrap_or(family));
                if primary && index == 0 {
                    self.own.insert((key.clone(), id));
                }
                if glyph == Some(index) {
                    deferred = Some(id);
                } else {
                    self.insert(key.clone(), id, false);
                }
            }
            for id in deferred.into_iter().chain(scripts) {
                self.insert(key.clone(), id, false);
            }
            self.resolved.insert(resolved);
        }
    }

    /// Every chain as layout reads it, plus the tracked paragraph mark's face when the default
    /// family's chain starts with its own face.
    fn layout_chains(&self, requirements: &[FontRequirement]) -> BTreeMap<String, Vec<u32>> {
        let mut chains: BTreeMap<String, Vec<u32>> = self
            .chains
            .iter()
            .map(|(key, ids)| (key.clone(), ids.iter().map(|id| id.to_u32()).collect()))
            .collect();
        let key = chain_key(DEFAULT_FAMILY, false, false);
        let named = requirements.iter().any(|r| chain_key(&r.family, r.bold, r.italic) == key);
        if let Some(&head) = self.chains.get(&key).and_then(|chain| chain.first())
            && named
            && self.own.contains(&(key, head))
        {
            chains.insert(layout::display_list::PARAGRAPH_MARK_FACE.to_owned(), vec![head.to_u32()]);
        }
        chains
    }
}

/// The fonts a page's plain text runs, which drew without glyphs, need.
fn prepare_page_fonts(fonts: &mut Fonts, manager: &FontManager, page: &DisplayPage) {
    let regions = [Some(&page.primitives), page.header.as_ref().map(|h| &h.primitives), page.footer.as_ref().map(|f| &f.primitives)];
    let requests: Vec<FontRequirement> = regions
        .into_iter()
        .flatten()
        .chain(page.note_areas.iter().map(|area| &area.primitives))
        .flatten()
        .filter_map(|primitive| match primitive {
            Primitive::Text(run) => text_requirement(run),
            _ => None,
        })
        .collect();
    if !requests.is_empty() {
        fonts.resolve(manager, &requests);
    }
}

fn text_requirement(run: &layout::display_list::TextRunPrimitive) -> Option<FontRequirement> {
    let (style, family) = run.font.split_once("px")?;
    let family = family.trim().split(',').next().unwrap_or_default().trim_matches(['\'', '"']);
    let bold = style
        .split_whitespace()
        .any(|word| matches!(word, "bold" | "bolder") || word.parse::<u16>().is_ok_and(|weight| weight >= 600));
    let italic = style.split_whitespace().any(|word| matches!(word, "italic" | "oblique"));
    let own = ooxml_text::paragraph_scripts_with_han_fallback([run.text.as_str()], false);
    let scripts = match run.scripts.as_deref().filter(|scripts| !scripts.is_empty()) {
        None => own,
        Some(paragraph) => {
            let regional = paragraph.iter().any(|script| matches!(script.as_str(), "cjk-jp" | "cjk-kr" | "cjk-tc"));
            let mut scripts = paragraph.clone();
            for script in own {
                if !(regional && script == "cjk-sc") && !scripts.contains(&script) {
                    scripts.push(script);
                }
            }
            scripts
        }
    };
    Some(FontRequirement {
        key: chain_key(family, bold, italic),
        family: family.to_owned(),
        bold,
        italic,
        scripts,
        characters: Default::default(),
    })
}

/// The package fields a region layout request reads.
fn layout_package(package: &parse::s9::S9PackageWire) -> Result<Value, String> {
    let notes = |notes: Option<&Vec<parse::notes::Note>>| -> Vec<Value> {
        notes.into_iter().flatten().map(|note| json!({"id": note.id, "noteType": note.note_type})).collect()
    };
    let mut document = serde_json::Map::new();
    if let Some(sections) = &package.document.sections {
        document.insert("sections".into(), value(sections)?);
    }
    if let Some(properties) = &package.document.final_section_properties {
        document.insert("finalSectionProperties".into(), value(properties)?);
    }
    let mut out = json!({
        "document": document,
        "theme": value(&package.theme)?,
        "settings": value(&package.settings)?,
        "footnotes": notes(package.footnotes.as_ref()),
        "endnotes": notes(package.endnotes.as_ref()),
    });
    if let Some(styles) = &package.styles {
        out["styles"] = value(styles)?;
    }
    Ok(out)
}

fn value(value: &impl serde::Serialize) -> Result<Value, String> {
    serde_json::to_value(value).map_err(|error| error.to_string())
}

/// An open document, owned by the thread that paints it.
pub struct Word {
    engine: edit::EngineSession,
    fonts: Fonts,
    manager: FontManager,
    glyphs: raster::GlyphCache,
    images: raster::ImageCache,
    no_images: raster::ImageMap,
    input: String,
    chains: BTreeMap<String, Vec<u32>>,
    /// Every page's geometry, built or not.
    pages: Vec<DisplayPage>,
    /// Built pages, each a list of its one page.
    built: HashMap<usize, DisplayList>,
    loading: bool,
    begun: bool,
    /// The running average milliseconds a body block takes to lay out.
    cost: f64,
}

#[derive(serde::Deserialize)]
struct Reply {
    #[serde(default)]
    provisional: bool,
}

impl Word {
    pub fn open(bytes: &[u8]) -> Result<Self, String> {
        let options = betteroffice_docx::OpenOptions::default();
        let manager = FontManager::new(&options.font_source, options.font_loading).map_err(|e| e.to_string())?;
        let (envelope, parts) = parse::parse_docx_s9_wire_parts_with_limits(
            bytes,
            parse::S9ParseOptions { source_ordinals: true, ..Default::default() },
            &betteroffice_docx::ParseLimits::default(),
        )
        .map_err(|e| e.to_string())?;
        let package = layout_package(&envelope.document.package)?;
        let mut fonts = Fonts::default();
        fonts.load_embedded(&parts);
        let engine = edit::EngineSession::new(1);
        edit::seed_from_parsed_docx(engine.doc(), envelope, parts, bytes)?;
        let mut request = edit::layout_request::region_layout_request(&package, 24.0);
        request["measurement"] = edit::layout_request::measurement(&package);
        let requirements: Vec<Value> = serde_json::from_str(&engine.layout_font_requirements_json(&request.to_string())?)
            .map_err(|e| e.to_string())?;
        let requirements: Vec<FontRequirement> = requirements
            .iter()
            .map(|value| FontRequirement {
                key: value["key"].as_str().unwrap_or_default().to_owned(),
                family: value["family"].as_str().unwrap_or(DEFAULT_FAMILY).to_owned(),
                bold: value["bold"].as_bool().unwrap_or(false),
                italic: value["italic"].as_bool().unwrap_or(false),
                scripts: value["scripts"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|script| script.as_str().map(str::to_owned))
                    .collect(),
                characters: Default::default(),
            })
            .collect();
        fonts.resolve(&manager, &requirements);
        let chains = fonts.layout_chains(&requirements);
        request["measurement"]["fontChains"] = json!(chains);
        let input = request.to_string();
        let reply = layout::with_measure_font_store(&mut fonts.store, || {
            engine.layout_document_with_regions_prefix_retained_json(&input, FIRST_PAGES)
        })?;
        let loading = serde_json::from_str::<Reply>(&reply).is_ok_and(|reply| reply.provisional);
        let mut word = Word {
            engine,
            fonts,
            manager,
            glyphs: Default::default(),
            images: Default::default(),
            no_images: Default::default(),
            input,
            chains,
            pages: Vec::new(),
            built: HashMap::new(),
            loading,
            begun: false,
            cost: 3.,
        };
        word.list_pages()?;
        if word.pages.is_empty() {
            return Err("The document produced no pages".into());
        }
        Ok(word)
    }

    /// Every page's geometry from the retained layout, none of them built.
    fn list_pages(&mut self) -> Result<(), String> {
        let (engine, chains) = (&self.engine, &self.chains);
        let (list, _) = layout::with_measure_font_store(&mut self.fonts.store, || engine.retained_page_display_list(chains, usize::MAX))?;
        self.pages = list.pages;
        self.built.clear();
        Ok(())
    }

    /// Each page's size in CSS pixels.
    pub fn sizes(&self) -> Vec<(f32, f32)> {
        self.pages
            .iter()
            .map(|page| (page.width.as_f64().unwrap_or(816.) as f32, page.height.as_f64().unwrap_or(1056.) as f32))
            .collect()
    }

    /// Whether the rest of the document is still to lay out.
    pub fn loading(&self) -> bool {
        self.loading
    }

    /// Lays out about `STEP_BUDGET` milliseconds more of the body; once the whole document is laid
    /// out, its pages replace the first ones.
    pub fn step(&mut self) -> Result<(), String> {
        if !self.loading {
            return Ok(());
        }
        let (engine, input) = (&self.engine, self.input.as_str());
        let progress = if !self.begun {
            self.begun = true;
            layout::with_measure_font_store(&mut self.fonts.store, || engine.begin_region_layout(input))
        } else {
            let blocks = (STEP_BUDGET / self.cost).round().clamp(1., 8192.) as usize;
            let started = std::time::Instant::now();
            let progress = layout::with_measure_font_store(&mut self.fonts.store, || engine.resume_region_layout(blocks));
            let spent = started.elapsed().as_secs_f64() * 1000.;
            self.cost = self.cost * 0.7 + (spent / blocks as f64) * 0.3;
            progress
        };
        let done = match progress {
            Ok(progress) => progress.layout_json.is_some(),
            // A font a page painted with since the pass began abandons it: finish in one pass.
            Err(_) => {
                layout::with_measure_font_store(&mut self.fonts.store, || engine.layout_document_with_regions_retained(input))?;
                true
            }
        };
        if done {
            self.loading = false;
            self.list_pages()?;
        }
        Ok(())
    }

    /// Builds a page's content when it is not built.
    fn build(&mut self, index: usize) -> Option<()> {
        if self.built.contains_key(&index) {
            return Some(());
        }
        if index >= self.pages.len() {
            return None;
        }
        let (engine, chains) = (&self.engine, &self.chains);
        let (mut list, _) =
            layout::with_measure_font_store(&mut self.fonts.store, || engine.retained_page_display_list(chains, index)).ok()?;
        if index >= list.pages.len() {
            return None;
        }
        let page = list.pages.swap_remove(index);
        self.built.insert(index, DisplayList { contract_version: list.contract_version, pages: vec![page] });
        Some(())
    }

    /// Paints a page at `scale` page pixels per CSS pixel: its PNG and its text layer.
    pub fn paint(&mut self, index: usize, scale: f32) -> Option<(Vec<u8>, PageWords)> {
        // Released first, so the page builds in the memory they free.
        self.built.retain(|page, _| page.abs_diff(index) <= KEPT_AROUND);
        self.build(index)?;
        let list = self.built.get(&index)?;
        let page = list.pages.first()?;
        prepare_page_fonts(&mut self.fonts, &self.manager, page);
        let resources = raster::RenderResources::new(&self.fonts.store, &self.fonts.chains, &self.no_images);
        let painted = raster::render_page_cached_scaled(list, 0, &resources, &mut self.glyphs, &mut self.images, scale).ok()?;
        Some((painted.bytes, page_words(page)))
    }

    /// Where a bookmark sits in the pages laid out so far: its page and the height on it, in
    /// page pixels.
    pub fn bookmark(&mut self, name: &str) -> Option<(usize, f32)> {
        match self.bookmark_position(name) {
            Some(position) => self.position_target(position),
            // Word's reserved bookmark for the start of the document.
            None => (name == "_top").then_some((0, 0.)),
        }
    }

    /// The body position of the paragraph holding the bookmark, as the editor's projection reads
    /// it: its story's start plus the paragraph's.
    fn bookmark_position(&self, name: &str) -> Option<i64> {
        let doc = self.engine.doc();
        let edit::GeometryRead::Value(outline) = doc.geometry_position_outline("body") else {
            return None;
        };
        for (story, entry) in &outline {
            let Ok(paragraphs) = doc.paragraphs(story) else { continue };
            for paragraph in paragraphs {
                let marks = paragraph.properties.get("bookmarks").and_then(|marks| serde_json::to_value(marks).ok());
                let named = marks
                    .as_ref()
                    .and_then(Value::as_array)
                    .is_some_and(|marks| marks.iter().any(|mark| mark.get("name").and_then(Value::as_str) == Some(name)));
                if !named {
                    continue;
                }
                let id = paragraph.para_id.to_string();
                if let Some(found) = entry.paragraphs.iter().find(|outlined| outlined.para_id == id) {
                    return i64::try_from(entry.content_start + found.display_start).ok();
                }
            }
        }
        None
    }

    /// `positionTarget`: the page and height of the first body text at or after `position`. A
    /// page not built is built only when its body reaches the position.
    fn position_target(&mut self, position: i64) -> Option<(usize, f32)> {
        for index in 0..self.pages.len() {
            let reaches = self.built.contains_key(&index) || self.pages[index].position_span.is_some_and(|span| span[1] >= position);
            if !reaches || self.build(index).is_none() {
                continue;
            }
            let page = self.built.get(&index)?.pages.first()?;
            let first = page
                .primitives
                .iter()
                .filter_map(piece)
                .filter(|piece| piece.start.is_some_and(|start| start >= position))
                .min_by_key(|piece| piece.start);
            if let Some(first) = first {
                return Some((index, first.rect[1] as f32));
            }
        }
        None
    }
}

/// What separates a span from the next in copied text.
#[derive(Clone, Copy, Debug, PartialEq)]
enum After {
    Break,
    Tab,
}

/// A painted run of text (`Piece`), with each of its clusters' byte start and painted edges in
/// reading order.
#[derive(Clone, Debug)]
struct Piece {
    text: String,
    /// x, y, width, height.
    rect: [f64; 4],
    baseline: f64,
    size: f64,
    rtl: bool,
    href: Option<String>,
    title: Option<String>,
    rotation: f64,
    line: (Option<u64>, String),
    marker: bool,
    start: Option<i64>,
    end: Option<i64>,
    clusters: Vec<(usize, f64, f64)>,
}

fn number(value: &serde_json::Number) -> f64 {
    value.as_f64().unwrap_or(0.)
}

/// `fontSizePxFromShorthand`.
fn font_size_px(font: &str) -> f64 {
    let size = font.find("px").and_then(|end| {
        let digits = &font[..end];
        let start = digits.rfind(|c: char| !(c.is_ascii_digit() || c == '.')).map_or(0, |at| at + 1);
        digits[start..].parse::<f64>().ok()
    });
    size.filter(|size| size.is_finite() && *size > 0.).unwrap_or(1056. / 72.)
}

fn cell_key(cell: Option<&TableCellRef>) -> String {
    match cell {
        Some(cell) => cell.cell_id.clone().unwrap_or_else(|| format!("{},{}", cell.row, cell.col)),
        None => ",".into(),
    }
}

/// `common`: what text and glyph runs share.
fn common(attrs: &DocAttrs, rtl: Option<bool>, rotation: Option<&serde_json::Number>, text: String, rect: [f64; 4], baseline: f64, size: f64) -> Piece {
    let link = word_link(attrs.href.as_deref());
    let title = attrs.link_title.clone().or_else(|| attrs.tooltip.clone()).or_else(|| match &link {
        Some(WordLink::External(url)) => Some(url.clone()),
        _ => None,
    });
    Piece {
        text,
        rect,
        baseline,
        size,
        rtl: rtl.unwrap_or(false) || attrs.bidi_level.unwrap_or(0) % 2 == 1,
        href: link.is_some().then(|| attrs.href.clone()).flatten(),
        title,
        rotation: rotation.map_or(0., number),
        line: (attrs.line_index, cell_key(attrs.cell.as_deref())),
        marker: attrs.list_marker.unwrap_or(false),
        start: attrs.doc_start,
        end: attrs.doc_end,
        clusters: Vec::new(),
    }
}

/// `toPiece`.
fn piece(primitive: &Primitive) -> Option<Piece> {
    match primitive {
        Primitive::GlyphRun(run) => {
            if run.text.is_empty() || run.glyphs.is_empty() || run.attrs.decorative == Some(true) {
                return None;
            }
            // Marks sit off the baseline with no advance; the first glyph that advances sits on it.
            let base = run.glyphs.iter().find(|glyph| glyph.advance != 0.).unwrap_or(&run.glyphs[0]);
            let left = run.glyphs.iter().map(|glyph| glyph.x).fold(f64::INFINITY, f64::min);
            let right = run.glyphs.iter().map(|glyph| glyph.x + glyph.advance).fold(f64::NEG_INFINITY, f64::max);
            let rect = [left, run.glyphs[0].y - run.size * 0.8, (right - left).max(0.), run.size * 1.2];
            let mut piece = common(&run.attrs, run.rtl, run.rotation_deg.as_ref(), run.text.clone(), rect, base.y, run.size);
            let mut clusters: BTreeMap<usize, (f64, f64)> = BTreeMap::new();
            for glyph in &run.glyphs {
                let at = glyph.cluster as usize;
                if at >= run.text.len() || !run.text.is_char_boundary(at) {
                    continue;
                }
                let (x0, x1) = (glyph.x.min(glyph.x + glyph.advance), glyph.x.max(glyph.x + glyph.advance));
                let entry = clusters.entry(at).or_insert((x0, x1));
                *entry = (entry.0.min(x0), entry.1.max(x1));
            }
            piece.clusters = clusters.into_iter().map(|(at, (x0, x1))| (at, x0, x1)).collect();
            Some(piece)
        }
        Primitive::Text(run) => {
            if run.text.is_empty() || run.attrs.decorative == Some(true) {
                return None;
            }
            let size = font_size_px(&run.font);
            let baseline = number(&run.baseline_y);
            let rect = [number(&run.x), baseline - size * 0.8, number(&run.width), size * 1.2];
            Some(common(&run.attrs, run.rtl, run.rotation_deg.as_ref(), run.text.clone(), rect, baseline, size))
        }
        _ => None,
    }
}

/// `separated`: neighbours on a line with a gap between them and no space on either side of it.
fn separated(previous: &Piece, next: &Piece) -> bool {
    if previous.text.ends_with(char::is_whitespace) || next.text.starts_with(char::is_whitespace) {
        return false;
    }
    // A number's painted width runs up to its text, over the tab between them.
    if previous.marker {
        return true;
    }
    let gap = (next.rect[0] - (previous.rect[0] + previous.rect[2])).max(previous.rect[0] - (next.rect[0] + next.rect[2]));
    gap > next.size * 0.35
}

/// `joins`: pieces whose text runs on.
fn joins(previous: &Piece, piece: &Piece) -> bool {
    if previous.marker || piece.marker {
        return false;
    }
    if previous.href != piece.href || previous.rtl != piece.rtl || previous.title != piece.title {
        return false;
    }
    if previous.rotation != 0. || piece.rotation != 0. || (previous.size - piece.size).abs() > 0.01 {
        return false;
    }
    if previous.end.is_none() || previous.end != piece.start {
        return false;
    }
    let gap = if piece.rtl {
        previous.rect[0] - (piece.rect[0] + piece.rect[2])
    } else {
        piece.rect[0] - (previous.rect[0] + previous.rect[2])
    };
    gap.abs() < piece.size * 0.35
}

/// `mergeLine`.
fn merge_line(line: Vec<Piece>) -> Vec<Piece> {
    let mut merged: Vec<Piece> = Vec::new();
    for piece in line {
        match merged.last_mut() {
            Some(previous) if joins(previous, &piece) => {
                let left = previous.rect[0].min(piece.rect[0]);
                let right = (previous.rect[0] + previous.rect[2]).max(piece.rect[0] + piece.rect[2]);
                let shift = previous.text.len();
                previous.clusters.extend(piece.clusters.iter().map(|(at, x0, x1)| (at + shift, *x0, *x1)));
                previous.text.push_str(&piece.text);
                previous.rect[0] = left;
                previous.rect[2] = right - left;
                previous.end = piece.end;
            }
            _ => merged.push(piece),
        }
    }
    merged
}

/// `regionText`: a region's pieces in lines, in reading order, with what follows each.
fn region_text(primitives: &[Primitive]) -> Vec<(Piece, Option<After>)> {
    let mut groups: Vec<Vec<Piece>> = Vec::new();
    for piece in primitives.iter().filter_map(piece) {
        if let Some(line) = groups.last_mut()
            && let Some(first) = line.first()
            && first.line == piece.line
            && (first.baseline - piece.baseline).abs() < first.size * 0.6
        {
            line.push(piece);
            continue;
        }
        groups.push(vec![piece]);
    }
    let lines: Vec<Vec<Piece>> = groups
        .into_iter()
        .map(|mut line| {
            // A line paints right-to-left runs in visual order; document positions restore the
            // order they are read in.
            if line.iter().all(|piece| piece.start.is_some()) {
                line.sort_by_key(|piece| piece.start);
            }
            merge_line(line)
        })
        .collect();
    let mut out = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let next = lines.get(index + 1).and_then(|line| line.first());
        let last = line.last();
        // A line that wraps inside its paragraph runs on into the next.
        let wraps = next.is_some_and(|next| last.is_some_and(|last| last.end.is_some() && next.start == last.end));
        for (at, piece) in line.iter().enumerate() {
            let after = match line.get(at + 1) {
                None => (!wraps).then_some(After::Break),
                Some(following) => separated(piece, following).then_some(After::Tab),
            };
            out.push((piece.clone(), after));
        }
    }
    out
}

/// `pageText` as the window's text layer: the header, body, notes and footer in reading order,
/// each cluster a piece over its glyphs.
pub fn page_words(page: &DisplayPage) -> PageWords {
    let (width, height) = (number(&page.width).max(1.), number(&page.height).max(1.));
    let watermarks = page.watermark_primitive_count.unwrap_or(0).min(page.primitives.len());
    let mut regions: Vec<&[Primitive]> = vec![page.header.as_ref().map_or(&[][..], |h| &h.primitives)];
    regions.push(&page.primitives[watermarks..]);
    regions.extend(page.note_areas.iter().map(|area| area.primitives.as_slice()));
    regions.push(page.footer.as_ref().map_or(&[][..], |f| &f.primitives));
    let mut text = String::new();
    let mut pieces: Vec<(usize, [f32; 4])> = Vec::new();
    let mut links = Vec::new();
    let fraction = |x0: f64, y0: f64, x1: f64, y1: f64| [(x0 / width) as f32, (y0 / height) as f32, (x1 / width) as f32, (y1 / height) as f32];
    for (piece, after) in regions.into_iter().flat_map(region_text) {
        let base = text.len();
        text.push_str(&piece.text);
        let [x, y, w, h] = piece.rect;
        let bounds = if piece.rotation == 0. {
            [x, y, x + w, y + h]
        } else {
            // A rotated run turns about its painted box's centre.
            let (cx, cy) = (x + w / 2., y + h / 2.);
            let (sin, cos) = piece.rotation.to_radians().sin_cos();
            let (hw, hh) = ((w / 2. * cos).abs() + (h / 2. * sin).abs(), (w / 2. * sin).abs() + (h / 2. * cos).abs());
            [cx - hw, cy - hh, cx + hw, cy + hh]
        };
        if piece.rotation == 0. && !piece.clusters.is_empty() {
            for (index, (_, x0, x1)) in piece.clusters.iter().enumerate() {
                let end = piece.clusters.get(index + 1).map_or(piece.text.len(), |next| next.0);
                pieces.push((base + end, fraction(*x0, y, *x1, y + h)));
            }
        } else if piece.rotation == 0. {
            let graphemes: Vec<(usize, &str)> = piece.text.grapheme_indices(true).collect();
            let count = graphemes.len().max(1) as f64;
            for (index, (at, grapheme)) in graphemes.iter().enumerate() {
                let slot = if piece.rtl { count - 1. - index as f64 } else { index as f64 };
                let (x0, x1) = (x + w * slot / count, x + w * (slot + 1.) / count);
                pieces.push((base + at + grapheme.len(), fraction(x0, y, x1, y + h)));
            }
        } else {
            pieces.push((text.len(), fraction(bounds[0], bounds[1], bounds[2], bounds[3])));
        }
        match after {
            Some(After::Break) => text.push('\n'),
            Some(After::Tab) => text.push('\t'),
            None => {}
        }
        if let Some(last) = pieces.last_mut() {
            last.0 = text.len();
        }
        let link = word_link(piece.href.as_deref());
        if link.is_some() || piece.title.is_some() {
            links.push(LinkBox { rect: fraction(bounds[0], bounds[1], bounds[2], bounds[3]), link, title: piece.title.clone() });
        }
    }
    PageWords { text: PageText { text, pieces }, links }
}

#[cfg(test)]
mod tests {
    use super::{WordLink, Word, external_url, font_size_px, page_words, word_link};
    use crate::ui::right_panel::preview::archive::tests::zip;

    const TYPES: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#;
    const RELS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#;
    const DOCUMENT_RELS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rIdLink" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://example.com/report" TargetMode="External"/></Relationships>"#;

    /// A document of `body`'s paragraphs on Letter pages.
    fn docx(body: &str) -> Vec<u8> {
        let document = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body>{body}<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr></w:body></w:document>"#
        );
        zip(&[
            ("[Content_Types].xml", TYPES.as_bytes()),
            ("_rels/.rels", RELS.as_bytes()),
            ("word/document.xml", document.as_bytes()),
            ("word/_rels/document.xml.rels", DOCUMENT_RELS.as_bytes()),
        ])
    }

    fn paragraph(text: &str) -> String {
        format!("<w:p><w:r><w:t xml:space=\"preserve\">{text}</w:t></w:r></w:p>")
    }

    #[test]
    fn links_lead_out_to_safe_addresses_or_to_bookmarks() {
        assert_eq!(word_link(Some("#_Toc1")), Some(WordLink::Internal("_Toc1".into())));
        assert_eq!(word_link(Some("#")), None);
        assert_eq!(word_link(Some("https://example.com")), Some(WordLink::External("https://example.com/".into())));
        assert_eq!(word_link(Some("mailto:a@b.c")), Some(WordLink::External("mailto:a@b.c".into())));
        assert_eq!(word_link(Some("javascript:alert(1)")), None);
        assert_eq!(word_link(Some("file:///etc/passwd")), None);
        assert_eq!(word_link(None), None);
        assert_eq!(external_url("tel:123"), None);
        assert_eq!(font_size_px("bold 21.33px Calibri"), 21.33);
        assert_eq!(font_size_px("Calibri"), 1056. / 72.);
    }

    #[test]
    fn pages_paint_with_their_text_and_links() {
        let body = format!(
            "{}{}<w:p><w:r><w:t xml:space=\"preserve\">See </w:t></w:r><w:hyperlink r:id=\"rIdLink\"><w:r><w:t>the report</w:t></w:r></w:hyperlink></w:p>",
            paragraph("Quarterly report"),
            paragraph("Revenue grew in every region."),
        );
        let mut word = Word::open(&docx(&body)).expect("opens");
        assert!(!word.loading());
        let sizes = word.sizes();
        assert_eq!(sizes.len(), 1);
        assert!((sizes[0].0 - 816.).abs() < 1. && (sizes[0].1 - 1056.).abs() < 1., "{sizes:?}");
        let (png, words) = word.paint(0, 0.5).expect("paints");
        let image = image::load_from_memory(&png).expect("a picture");
        assert_eq!((image.width(), image.height()), (408, 528));
        assert_eq!(words.text.text, "Quarterly report\nRevenue grew in every region.\nSee the report\n");
        let starts: Vec<f32> = words.text.pieces.iter().map(|(_, rect)| rect[0]).collect();
        // One piece a cluster, each over its glyphs, inside the page's 1in margins.
        assert!(words.text.pieces.len() > 40, "{}", words.text.pieces.len());
        assert!(starts.iter().all(|x| *x >= 0.11 && *x < 0.9), "{starts:?}");
        let link = words.links.iter().find(|link| link.link.is_some()).expect("a link");
        assert_eq!(link.link, Some(WordLink::External("https://example.com/report".into())));
        assert_eq!(link.title.as_deref(), Some("https://example.com/report"));
        assert!(link.rect[0] > starts[0] && link.rect[1] > 0.1, "{:?}", link.rect);
    }

    #[test]
    fn bookmarks_lead_to_their_heading() {
        let mut body = String::from(
            "<w:p><w:hyperlink w:anchor=\"far\"><w:r><w:t>Go to the end</w:t></w:r></w:hyperlink></w:p>",
        );
        for line in 0..400 {
            body.push_str(&paragraph(&format!("Line {line} of the long middle part.")));
        }
        body.push_str("<w:p><w:bookmarkStart w:id=\"0\" w:name=\"far\"/><w:r><w:t>The end</w:t></w:r><w:bookmarkEnd w:id=\"0\"/></w:p>");
        let mut word = Word::open(&docx(&body)).expect("opens");
        // The first pages paint before the rest of the document is laid out.
        assert!(word.loading(), "{:?}", word.sizes());
        let first = word.sizes().len();
        assert!(first >= 3, "{first}");
        let (_, words) = word.paint(0, 0.25).expect("paints");
        assert_eq!(words.links[0].link, Some(WordLink::Internal("far".into())));
        word.step().expect("begins");
        assert!(word.paint(1, 0.25).is_some());
        while word.loading() {
            word.step().expect("lays out");
        }
        let count = word.sizes().len();
        assert!(count > first, "{count} pages");
        let (page, y) = word.bookmark("far").expect("found");
        assert_eq!(page, count - 1);
        assert!(y > 0. && y < 1056., "{y}");
        assert_eq!(word.bookmark("_top"), Some((0, 0.)));
        assert_eq!(word.bookmark("missing"), None);
        let last = page_words(&word.built[&page].pages[0]);
        assert!(last.text.text.ends_with("The end\n"), "{}", last.text.text);
    }

    #[test]
    fn damaged_files_do_not_open() {
        assert!(Word::open(b"not a zip").is_err());
    }
}
