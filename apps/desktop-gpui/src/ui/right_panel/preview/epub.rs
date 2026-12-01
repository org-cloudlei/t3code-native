//! `openEpub` and `EpubViewer`: a book's spine, its table of contents from the EPUB 3 `nav` or
//! the NCX with each entry's anchor, and each chapter read when it is opened with the book's
//! own sheets and fonts, at its fixed size when the book is pre-paginated, with its media
//! overlay's narration. DRM-protected books say so.

use super::archive::{Archive, Entry};
use super::css;
use super::epub_doc::{self, Cue, Page};
use super::xml::{XmlNode, decode, find, parse, text};
use std::collections::HashMap;
use std::sync::Arc;

const MAX_CHAPTERS: usize = 4096;
const MAX_IMAGE: usize = 8 * 1024 * 1024;
const MAX_MEDIA: usize = 24 * 1024 * 1024;
const MAX_STYLE_BYTES: usize = 1024 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub struct Chapter {
    pub path: String,
    pub mime: String,
    pub linear: bool,
    pub title: Option<String>,
    /// `rendition:layout` pre-paginated, for the book or this spine item.
    pub fixed: bool,
    /// The media overlay's SMIL.
    pub narration: Option<String>,
}

/// A place in the book: a chapter and the anchor in it.
#[derive(Clone, Debug, PartialEq)]
pub struct Location {
    pub index: usize,
    pub anchor: Option<String>,
    pub title: String,
}

pub struct Book {
    archive: Archive,
    paths: HashMap<String, usize>,
    /// Manifest media types by path.
    media: HashMap<String, String>,
    /// Obfuscated fonts' algorithms by path.
    obfuscated: HashMap<String, String>,
    idpf_key: Option<[u8; 20]>,
    adobe_key: Option<[u8; 16]>,
    cover: Option<String>,
    pub chapters: Vec<Chapter>,
    pub contents: Vec<Location>,
    pub first: usize,
    /// `page-progression-direction="rtl"`.
    pub rtl: bool,
}

fn entry<'a>(archive: &'a Archive, path: &str) -> Option<&'a Entry> {
    archive.entries.iter().find(|e| !e.directory && e.path == path)
}

/// `archivePath`: `href` against the folder of `base`, without `..` escaping the book.
fn archive_path(base: &str, href: &str) -> Option<String> {
    let href = href.split(['#', '?']).next().unwrap_or(href);
    let href = percent_decode(href);
    let mut parts: Vec<&str> = if href.starts_with('/') {
        Vec::new()
    } else {
        base.rsplit_once('/').map(|(dir, _)| dir.split('/').collect()).unwrap_or_default()
    };
    for part in href.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            other => parts.push(other),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%'
            && let Some(byte) = value.get(at + 1..at + 3).and_then(|hex| u8::from_str_radix(hex, 16).ok())
        {
            out.push(byte);
            at += 3;
            continue;
        }
        out.push(bytes[at]);
        at += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| value.to_owned())
}

/// `localPath`: a path that names a file in the book, read as written or with `%` literal.
fn local_path(archive: &Archive, base: &str, href: &str) -> Option<String> {
    let href = href.trim();
    if href.contains(':') && !href.starts_with('/') && href.split(':').next().is_some_and(|scheme| !scheme.contains('/')) {
        return None;
    }
    archive_path(base, href)
        .filter(|path| entry(archive, path).is_some())
        .or_else(|| archive_path(base, &href.replace('%', "%25")).filter(|path| entry(archive, path).is_some()))
}

fn read_xml(archive: &Archive, path: &str) -> Result<XmlNode, &'static str> {
    let entry = entry(archive, path).ok_or("This document contains invalid or unsupported XML.")?;
    let bytes = archive.read(entry).map_err(|_| "This document contains invalid or unsupported XML.")?;
    parse(&decode(&bytes))
}

/// `shortTitle`.
fn short_title(value: &str) -> Option<String> {
    let title: String = value.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(120).collect();
    (!title.is_empty()).then_some(title)
}

const IDPF_OBFUSCATION: &str = "http://www.idpf.org/2008/embedding";
const ADOBE_OBFUSCATION: &str = "http://ns.adobe.com/pdf/enc#RC";

/// `mediaTime`: a SMIL clock value in seconds.
pub fn media_time(value: Option<&str>) -> Option<f64> {
    let time = value?.trim();
    let time = time.strip_prefix("npt=").unwrap_or(time);
    if time.is_empty() {
        return None;
    }
    let parts: Vec<&str> = time.split(':').collect();
    let seconds = if parts.len() >= 2 && parts.len() <= 3 {
        let number = |text: &str| text.parse::<f64>().ok();
        let (hours, minutes, seconds) = match parts.as_slice() {
            [m, s] => (0., number(m)?, number(s)?),
            [h, m, s] => (number(h)?, number(m)?, number(s)?),
            _ => return None,
        };
        if minutes >= 60. || seconds >= 60. || parts.iter().any(|p| p.starts_with('-')) {
            return None;
        }
        hours * 3600. + minutes * 60. + seconds
    } else {
        let split = time.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(time.len());
        let (number, unit) = time.split_at(split);
        let number: f64 = number.parse().ok()?;
        number
            * match unit {
                "h" => 3600.,
                "min" | "m" => 60.,
                "ms" => 0.001,
                "" | "s" => 1.,
                _ => return None,
            }
    };
    (seconds.is_finite() && seconds >= 0.).then_some(seconds)
}

/// `openEpub`: the package, the spine's readable chapters and the table of contents.
pub fn open(archive: Archive) -> Result<Book, &'static str> {
    let drm = "This ebook requires a reader that supports its DRM.";
    if entry(&archive, "META-INF/license.lcpl").is_some() {
        return Err(drm);
    }
    let mut obfuscated = HashMap::new();
    if let Ok(encryption) = read_xml(&archive, "META-INF/encryption.xml") {
        let ns = "{http://www.w3.org/2001/04/xmlenc#}";
        for data in find(&encryption, &format!("{ns}EncryptedData"), None) {
            let Some(algorithm) = find(data, &format!("{ns}EncryptionMethod"), None)
                .first()
                .and_then(|m| m.attr("Algorithm"))
                .map(str::to_owned)
            else {
                continue;
            };
            if algorithm != IDPF_OBFUSCATION && algorithm != ADOBE_OBFUSCATION {
                return Err(drm);
            }
            let uri = find(data, &format!("{ns}CipherReference"), None).first().and_then(|r| r.attr("URI")).map(str::to_owned);
            if let Some(path) = uri.and_then(|uri| local_path(&archive, "", &uri)) {
                obfuscated.insert(path, algorithm);
            }
        }
    }
    let no_package = "This EPUB has no readable package.";
    let container = read_xml(&archive, "META-INF/container.xml").map_err(|_| no_package)?;
    let full_path = find(&container, "rootfile", None).first().and_then(|r| r.attr("full-path")).unwrap_or("").to_owned();
    let rootfile = local_path(&archive, "", &full_path).ok_or(no_package)?;
    let package = read_xml(&archive, &rootfile)?;
    let spine = find(&package, "spine", None).first().copied();
    let refs = spine.map(|s| find(s, "itemref", None)).unwrap_or_default();
    let count = "This EPUB has no chapters or too many chapters to preview.";
    if refs.is_empty() || refs.len() > MAX_CHAPTERS {
        return Err(count);
    }
    let manifest: Vec<&XmlNode> = find(&package, "item", None);
    let item = |id: &str| manifest.iter().find(|item| item.attr("id") == Some(id)).copied();
    let mut media = HashMap::new();
    for item in &manifest {
        if let (Some(path), Some(mime)) = (local_path(&archive, &rootfile, item.attr("href").unwrap_or("")), item.attr("media-type")) {
            media.insert(path, mime.to_owned());
        }
    }
    let readable = |mime: &str| {
        matches!(
            mime,
            "application/xhtml+xml" | "text/html" | "image/svg+xml" | "image/png" | "image/jpeg" | "image/gif" | "image/webp"
        )
    };
    let source = |id: &str| -> Option<(String, String, Option<String>)> {
        let mut seen = Vec::new();
        let mut current = Some(id.to_owned());
        while let Some(id) = current {
            if seen.contains(&id) {
                break;
            }
            let found = item(&id)?;
            if let (Some(path), Some(mime)) = (local_path(&archive, &rootfile, found.attr("href").unwrap_or("")), found.attr("media-type"))
                && readable(mime)
            {
                let narration = found
                    .attr("media-overlay")
                    .and_then(item)
                    .filter(|overlay| overlay.attr("media-type") == Some("application/smil+xml"))
                    .and_then(|overlay| local_path(&archive, &rootfile, overlay.attr("href").unwrap_or("")));
                return Some((path, mime.to_owned(), narration));
            }
            seen.push(id);
            current = found.attr("fallback").map(str::to_owned);
        }
        None
    };
    let layout = find(&package, "meta", None)
        .into_iter()
        .find(|meta| meta.attr("property") == Some("rendition:layout"))
        .map(|meta| text(meta).trim() == "pre-paginated")
        .unwrap_or(false);
    let mut chapters: Vec<Chapter> = refs
        .iter()
        .filter_map(|reference| {
            let (path, mime, narration) = source(reference.attr("idref")?)?;
            let properties: Vec<&str> = reference.attr("properties").unwrap_or("").split_whitespace().collect();
            Some(Chapter {
                path,
                mime,
                linear: reference.attr("linear") != Some("no"),
                title: None,
                fixed: !properties.contains(&"rendition:layout-reflowable")
                    && (layout || properties.contains(&"rendition:layout-pre-paginated")),
                narration,
            })
        })
        .collect();
    if chapters.is_empty() {
        return Err("This EPUB has no readable chapters or image pages.");
    }
    let cover = find(&package, "guide", None)
        .first()
        .and_then(|guide| find(guide, "reference", None).into_iter().find(|r| r.attr("type") == Some("cover")))
        .and_then(|reference| local_path(&archive, &rootfile, reference.attr("href").unwrap_or("")));
    let mut contents: Vec<Location> = Vec::new();
    let mut titles: Vec<Option<String>> = vec![None; chapters.len()];
    {
        let index_of = |path: &str| chapters.iter().position(|c| c.path == path);
        let mut add = |base: &str, href: Option<&str>, label: Option<&XmlNode>, contents: &mut Vec<Location>| {
            let (Some(href), Some(label)) = (href, label) else { return };
            let Some((index, anchor)) = resolve_chapter(&archive, base, href, &index_of) else { return };
            let Some(title) = short_title(&text(label)) else { return };
            if contents.len() < MAX_CHAPTERS && !contents.iter().any(|c| c.index == index && c.anchor == anchor) {
                contents.push(Location { index, anchor, title: title.clone() });
            }
            if titles[index].is_none() {
                titles[index] = Some(title);
            }
        };
        let nav = manifest
            .iter()
            .find(|item| item.attr("properties").is_some_and(|p| p.split_whitespace().any(|p| p == "nav")))
            .copied();
        let ncx = spine.and_then(|s| s.attr("toc")).and_then(item);
        for (index, candidate) in [nav, ncx].into_iter().enumerate() {
            let Some(path) = candidate.and_then(|c| local_path(&archive, &rootfile, c.attr("href").unwrap_or(""))) else {
                continue;
            };
            let Ok(root) = read_xml(&archive, &path) else { continue };
            if index == 0 {
                let toc = find(&root, "nav", None)
                    .into_iter()
                    .find(|nav| nav.attr("epub:type").is_some_and(|t| t.split_whitespace().any(|t| t == "toc")));
                if let Some(toc) = toc {
                    for link in find(toc, "a", None) {
                        add(&path, link.attr("href"), Some(link), &mut contents);
                    }
                }
            } else if let Some(map) = find(&root, "navMap", None).first() {
                fn walk<'a>(node: &'a XmlNode, out: &mut Vec<(Option<&'a str>, Option<&'a XmlNode>)>) {
                    if node.name == "navPoint" {
                        out.push((
                            node.children.iter().find(|c| c.name == "content").and_then(|c| c.attr("src")),
                            node.children.iter().find(|c| c.name == "navLabel"),
                        ));
                    }
                    for child in &node.children {
                        walk(child, out);
                    }
                }
                let mut points = Vec::new();
                walk(map, &mut points);
                for (href, label) in points {
                    add(&path, href, label, &mut contents);
                }
            }
            if !contents.is_empty() {
                break;
            }
        }
    }
    for (chapter, title) in chapters.iter_mut().zip(titles) {
        chapter.title = title;
    }
    contents.sort_by_key(|c| c.index);
    let first = chapters.iter().position(|c| c.linear).unwrap_or(0);
    let identifier = package
        .children
        .iter()
        .find(|node| node.name == "package")
        .or(Some(&package))
        .and_then(|pkg| {
            let unique = pkg.attr("unique-identifier")?;
            find(pkg, "identifier", None).into_iter().find(|node| node.attr("id") == Some(unique)).map(text)
        })
        .map(|id| id.chars().filter(|c| !matches!(c, '\t' | '\n' | '\r' | ' ')).collect::<String>())
        .unwrap_or_default();
    let idpf_key = (!identifier.is_empty()).then(|| {
        use sha1::Digest;
        let digest = sha1::Sha1::digest(identifier.as_bytes());
        let mut key = [0u8; 20];
        key.copy_from_slice(&digest);
        key
    });
    let adobe_key = {
        let uuid = identifier.strip_prefix("urn:uuid:").unwrap_or(&identifier).replace('-', "");
        (uuid.len() == 32 && uuid.chars().all(|c| c.is_ascii_hexdigit())).then(|| {
            let mut key = [0u8; 16];
            for (at, byte) in key.iter_mut().enumerate() {
                *byte = u8::from_str_radix(&uuid[at * 2..at * 2 + 2], 16).unwrap_or(0);
            }
            key
        })
    };
    let rtl = spine.and_then(|s| s.attr("page-progression-direction")) == Some("rtl");
    let paths = archive.entries.iter().enumerate().filter(|(_, e)| !e.directory).map(|(at, e)| (e.path.clone(), at)).collect();
    Ok(Book {
        archive,
        paths,
        media,
        obfuscated,
        idpf_key,
        adobe_key,
        cover,
        chapters,
        contents,
        first,
        rtl,
    })
}

/// A link's chapter and decoded anchor, when it leads into the book.
fn resolve_chapter(
    archive: &Archive,
    base: &str,
    href: &str,
    index_of: &dyn Fn(&str) -> Option<usize>,
) -> Option<(usize, Option<String>)> {
    let href = href.trim();
    let (path, fragment) = match href.split_once('#') {
        Some((path, fragment)) => (path, Some(fragment)),
        None => (href, None),
    };
    let target = if path.is_empty() { Some(base.to_owned()) } else { local_path(archive, base, path) };
    let index = index_of(&target?)?;
    let anchor = fragment.filter(|f| !f.is_empty()).map(|f| {
        let decoded = percent_decode(f);
        if decoded.contains('\u{fffd}') { f.to_owned() } else { decoded }
    });
    Some((index, anchor))
}

fn extension(path: &str) -> String {
    path.rsplit('.').next().unwrap_or("").to_ascii_lowercase()
}

impl Book {
    fn file(&self, path: &str) -> Option<&Entry> {
        self.paths.get(path).and_then(|at| self.archive.entries.get(*at))
    }

    fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.archive.read(self.file(path)?).ok()
    }

    fn read_text(&self, path: &str) -> Option<String> {
        self.read(path).filter(|bytes| bytes.len() <= 8 * 1024 * 1024).map(|bytes| decode(&bytes))
    }

    /// `addStyle`: a sheet and the sheets it imports first, with its fonts' sources resolved.
    fn add_style(&self, css_text: &str, base: &str, query: &str, depth: usize, budget: &mut usize, out: &mut Vec<css::Sheet>) {
        *budget += css_text.len();
        if depth >= 8 || *budget > MAX_STYLE_BYTES || out.len() >= 64 {
            return;
        }
        if !query.is_empty() && !css::media_matches(query) {
            return;
        }
        let mut rest = css_text.trim_start_matches('\u{feff}');
        loop {
            let trimmed = rest.trim_start();
            let lower = trimmed.to_ascii_lowercase();
            if lower.starts_with("@charset") {
                rest = trimmed.split_once(';').map_or("", |(_, after)| after);
                continue;
            }
            if !lower.starts_with("@import") {
                break;
            }
            let Some((statement, after)) = trimmed.split_once(';') else { break };
            rest = after;
            let statement = &statement["@import".len()..];
            let target = css::urls(statement).into_iter().next().or_else(|| {
                let quoted = statement.trim();
                let quote = quoted.chars().next().filter(|c| *c == '"' || *c == '\'')?;
                quoted[1..].split(quote).next().map(str::to_owned)
            });
            let condition = statement.rsplit(['"', '\'', ')']).next().unwrap_or("").trim();
            if let Some(path) = target.and_then(|t| local_path(&self.archive, base, &t))
                && let Some(imported) = self.read_text(&path)
            {
                self.add_style(&imported, &path, condition, depth + 1, budget, out);
            }
        }
        let mut sheet = css::parse(rest);
        for face in &mut sheet.fonts {
            face.sources = face.sources.iter().filter_map(|source| local_path(&self.archive, base, source)).collect();
        }
        if !sheet.rules.is_empty() || !sheet.fonts.is_empty() {
            out.push(sheet);
        }
    }

    /// A font's bytes, de-obfuscated when the book obfuscated it.
    fn font(&self, path: &str) -> Option<Vec<u8>> {
        let mut bytes = self.read(path)?;
        if bytes.len() > MAX_MEDIA {
            return None;
        }
        if let Some(algorithm) = self.obfuscated.get(path) {
            let (key, length): (&[u8], usize) = if algorithm == IDPF_OBFUSCATION {
                (self.idpf_key.as_ref()?, 1040)
            } else {
                (self.adobe_key.as_ref()?, 1024)
            };
            for at in 0..bytes.len().min(length) {
                bytes[at] ^= key[at % key.len()];
            }
        }
        Some(bytes)
    }

    /// The chapter's source as a tree: XML, or HTML's recovery for tag soup.
    fn chapter_root(&self, chapter: &Chapter) -> Result<XmlNode, &'static str> {
        let source = self.read_text(&chapter.path).ok_or("This document contains invalid or unsupported XML.")?;
        if chapter.mime != "text/html" {
            match parse(&source) {
                Ok(root) => return Ok(root),
                Err(error) if chapter.mime != "application/xhtml+xml" => return Err(error),
                Err(_) => {}
            }
        }
        if source.len() > 2 * 1024 * 1024 {
            return Err("This document contains invalid or unsupported XML.");
        }
        Ok(super::xml::html_tree(&source))
    }

    /// `page`: a chapter for the reading frame.
    pub fn page(&self, index: usize) -> Result<Page, &'static str> {
        let chapter = self.chapters.get(index).ok_or("This EPUB has no readable chapters or image pages.")?;
        let mut page = if chapter.mime.starts_with("image/") && chapter.mime != "image/svg+xml" {
            let bytes = self.read(&chapter.path).filter(|b| b.len() <= MAX_IMAGE).ok_or("This EPUB has no readable chapters or image pages.")?;
            let size = epub_doc::image_size(&bytes).ok_or("This EPUB has no readable chapters or image pages.")?;
            let root = XmlNode {
                name: "html".into(),
                children: vec![XmlNode {
                    name: "body".into(),
                    children: vec![XmlNode { name: "img".into(), attrs: vec![("src".into(), chapter.path.rsplit('/').next().unwrap_or("").to_owned())], ..XmlNode::default() }],
                    ..XmlNode::default()
                }],
                ..XmlNode::default()
            };
            let wrapper = XmlNode { name: "root".into(), children: vec![root], ..XmlNode::default() };
            let mut page = epub_doc::build(&wrapper, &chapter.path, Vec::new(), self);
            page.image_page = true;
            page.fixed = Some(size);
            page
        } else {
            let root = self.chapter_root(chapter)?;
            let mut sheets = Vec::new();
            let mut budget = 0;
            let svg = chapter.mime == "image/svg+xml";
            if svg {
                for instruction in &root.children {
                    if instruction.name == "?xml-stylesheet"
                        && let Some(path) = instruction.attr("href").and_then(|href| local_path(&self.archive, &chapter.path, href))
                        && let Some(css_text) = self.read_text(&path)
                    {
                        self.add_style(&css_text, &path, instruction.attr("media").unwrap_or(""), 0, &mut budget, &mut sheets);
                    }
                }
            }
            let html = root.children.iter().find(|node| epub_doc::tag(node) == "html");
            let head = html.and_then(|html| html.children.iter().find(|node| node.name == "head"));
            let body = html.and_then(|html| html.children.iter().find(|node| node.name == "body"));
            if let Some(head) = head {
                for node in &head.children {
                    let rel: Vec<String> = node.attr("rel").unwrap_or("").to_ascii_lowercase().split_whitespace().map(str::to_owned).collect();
                    if node.name == "link" && rel.iter().any(|r| r == "stylesheet") && !rel.iter().any(|r| r == "alternate") {
                        if let Some(path) = local_path(&self.archive, &chapter.path, node.attr("href").unwrap_or(""))
                            && let Some(css_text) = self.read_text(&path)
                        {
                            self.add_style(&css_text, &path, node.attr("media").unwrap_or(""), 0, &mut budget, &mut sheets);
                        }
                    } else if node.name == "style" {
                        self.add_style(&text(node), &chapter.path, node.attr("media").unwrap_or(""), 0, &mut budget, &mut sheets);
                    }
                }
            }
            if let Some(body) = body {
                for node in find(body, "style", None) {
                    self.add_style(&text(node), &chapter.path, node.attr("media").unwrap_or(""), 0, &mut budget, &mut sheets);
                }
            }
            let fonts: Vec<(String, bool, bool, Arc<Vec<u8>>)> = sheets
                .iter()
                .flat_map(|sheet| sheet.fonts.iter())
                .filter_map(|face| {
                    let bytes = face.sources.iter().find_map(|path| self.font(path))?;
                    Some((face.family.clone(), face.bold, face.italic, Arc::new(bytes)))
                })
                .collect();
            let title = head
                .map(|head| find(head, "title", None))
                .unwrap_or_default()
                .into_iter()
                .chain(find(body.unwrap_or(&root), "h1", None))
                .find_map(|heading| short_title(&text(heading)));
            let mut page = epub_doc::build(&root, &chapter.path, sheets, self);
            page.fonts = fonts;
            page.title = title;
            if svg {
                let svg_root = root.children.iter().find(|node| epub_doc::tag(node) == "svg");
                page.fixed = svg_root.and_then(svg_viewport);
                page.image_page = true;
            } else {
                let cover = Some(&chapter.path) == self.cover.as_ref()
                    || body.and_then(|b| b.attr("epub:type")).is_some_and(|t| t.split_whitespace().any(|t| t == "cover"));
                let authored = chapter.fixed.then(|| viewport(&root)).flatten();
                let cover_svg = (cover && authored.is_none())
                    .then(|| body.and_then(|body| find(body, "svg:svg", None).into_iter().next()))
                    .flatten()
                    .and_then(svg_viewport);
                page.fixed = authored.or(cover_svg);
            }
            page
        };
        page.narration = self.narration(chapter, &mut page);
        Ok(page)
    }

    /// The media overlay's cues for this chapter, with their sounds.
    fn narration(&self, chapter: &Chapter, page: &mut Page) -> Vec<Cue> {
        let Some(overlay_path) = &chapter.narration else { return Vec::new() };
        let Ok(overlay) = read_xml(&self.archive, overlay_path) else { return Vec::new() };
        let mut sounds: HashMap<String, usize> = HashMap::new();
        let mut cues = Vec::new();
        let index_of = |path: &str| self.chapters.iter().position(|c| c.path == path);
        for par in find(&overlay, "smil:par", None).into_iter().take(4096) {
            let audio = par.children.iter().find(|c| c.name == "smil:audio");
            let target = par.children.iter().find(|c| c.name == "smil:text").and_then(|t| t.attr("src"));
            let (Some(audio), Some(target)) = (audio, target) else { continue };
            let text_path = target.split('#').next().unwrap_or("");
            if local_path(&self.archive, overlay_path, text_path).as_deref() != Some(chapter.path.as_str()) {
                continue;
            }
            let begin = media_time(audio.attr("clipBegin")).unwrap_or(0.);
            let end = media_time(audio.attr("clipEnd"));
            if end.is_some_and(|end| end <= begin) {
                continue;
            }
            let Some(path) = local_path(&self.archive, overlay_path, audio.attr("src").unwrap_or("")) else { continue };
            let sound = match sounds.get(&path) {
                Some(sound) => *sound,
                None => {
                    let Some(bytes) = self.read(&path).filter(|b| b.len() <= MAX_MEDIA) else { continue };
                    page.sounds.push(epub_doc::Sound {
                        bytes: Arc::new(bytes),
                        name: path.rsplit('/').next().unwrap_or("narration").to_owned(),
                    });
                    sounds.insert(path, page.sounds.len() - 1);
                    page.sounds.len() - 1
                }
            };
            let anchor = resolve_chapter(&self.archive, overlay_path, target, &index_of).and_then(|(_, anchor)| anchor);
            cues.push(Cue { sound, begin, end, anchor });
        }
        cues
    }
}

fn dimensions(width: f32, height: f32) -> Option<(f32, f32)> {
    ((1.0..=16_384.).contains(&width) && (1.0..=16_384.).contains(&height)).then_some((width, height))
}

/// A fixed-layout page's `<meta name="viewport">` size.
fn viewport(root: &XmlNode) -> Option<(f32, f32)> {
    let content = find(root, "meta", None).into_iter().find(|m| m.attr("name") == Some("viewport"))?.attr("content")?.to_owned();
    let number = |name: &str| {
        let at = content.find(name)?;
        let rest = content[at + name.len()..].trim_start().strip_prefix('=')?.trim_start();
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
        digits.parse::<f32>().ok()
    };
    dimensions(number("width")?, number("height")?)
}

fn svg_viewport(node: &XmlNode) -> Option<(f32, f32)> {
    let size = |name: &str| node.attr(name).and_then(|v| v.trim().trim_end_matches("px").parse::<f32>().ok());
    if let (Some(w), Some(h)) = (size("width"), size("height"))
        && let Some(found) = dimensions(w, h)
    {
        return Some(found);
    }
    let view: Vec<f32> = node.attr("viewBox").unwrap_or("").split([' ', ',']).filter(|p| !p.is_empty()).filter_map(|p| p.parse().ok()).collect();
    dimensions(*view.get(2)?, *view.get(3)?)
}

impl epub_doc::Source for Book {
    fn bytes(&self, path: &str) -> Option<Arc<Vec<u8>>> {
        let ext = extension(path);
        let mime = self.media.get(path).cloned().unwrap_or_default();
        let image = mime.starts_with("image/") || matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg");
        let sound = mime.starts_with("audio/") || mime.starts_with("video/") || matches!(ext.as_str(), "mp3" | "m4a" | "ogg" | "opus" | "wav" | "mp4" | "webm" | "ogv");
        if !image && !sound {
            return None;
        }
        let bytes = self.read(path)?;
        let limit = if image { MAX_IMAGE } else { MAX_MEDIA };
        (bytes.len() <= limit).then(|| Arc::new(bytes))
    }

    fn resolve(&self, base: &str, href: &str) -> Option<String> {
        local_path(&self.archive, base, href)
    }

    fn chapter(&self, base: &str, href: &str) -> Option<(usize, Option<String>)> {
        let index_of = |path: &str| self.chapters.iter().position(|c| c.path == path);
        resolve_chapter(&self.archive, base, href, &index_of)
    }

    fn media_type(&self, path: &str) -> Option<String> {
        self.media.get(path).cloned().or_else(|| {
            Some(match extension(path).as_str() {
                "png" => "image/png",
                "jpg" | "jpeg" => "image/jpeg",
                "gif" => "image/gif",
                "webp" => "image/webp",
                "svg" => "image/svg+xml",
                _ => return None,
            }
            .to_owned())
        })
    }
}

pub use super::epub_view::EpubView;

#[cfg(test)]
pub(crate) mod tests {
    use super::{archive_path, media_time, open};
    use crate::ui::right_panel::preview::archive::Archive;
    use crate::ui::right_panel::preview::epub_doc::{Content, Inline};

    pub(crate) fn epub() -> Vec<u8> {
        let container = r#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#;
        let opf = r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id"><metadata/><manifest><item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/><item id="c1" href="text/one.xhtml" media-type="application/xhtml+xml" media-overlay="o1"/><item id="c2" href="text/two.xhtml" media-type="application/xhtml+xml"/><item id="css" href="styles/book.css" media-type="text/css"/><item id="o1" href="text/one.smil" media-type="application/smil+xml"/><item id="a1" href="audio/one.mp3" media-type="audio/mpeg"/></manifest><spine page-progression-direction="ltr"><itemref idref="c1"/><itemref idref="c2" linear="no"/></spine></package>"#;
        let nav = r#"<?xml version="1.0"?><html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops"><body><nav epub:type="toc"><ol><li><a href="text/one.xhtml">The   Beginning</a></li><li><a href="text/one.xhtml#later">Later on</a></li></ol></nav></body></html>"#;
        let one = r#"<?xml version="1.0"?><!DOCTYPE html><html xmlns="http://www.w3.org/1999/xhtml"><head><title>x</title><link rel="stylesheet" href="../styles/book.css"/><style>p{color:red}</style></head><body><h1>Chapter One</h1><p id="s1">It was a <em>dark</em> night.</p><p id="later">See <a href="two.xhtml#end">the end</a> or <a href="https://example.com/">the web</a>.</p><script>alert(1)</script></body></html>"#;
        let two = r#"<html><body><p>Tag soup<br>second</body></html>"#;
        let css = "@import url(base.css); h1 { text-align: center }";
        let base = "body { font-family: serif }";
        let smil = r#"<?xml version="1.0"?><smil xmlns="http://www.w3.org/ns/SMIL" version="3.0"><body><par><text src="one.xhtml#s1"/><audio src="../audio/one.mp3" clipBegin="0:00:01.5" clipEnd="2.5s"/></par></body></smil>"#;
        crate::ui::right_panel::preview::archive::tests::zip(&[
            ("mimetype", b"application/epub+zip"),
            ("META-INF/container.xml", container.as_bytes()),
            ("OEBPS/content.opf", opf.as_bytes()),
            ("OEBPS/nav.xhtml", nav.as_bytes()),
            ("OEBPS/text/one.xhtml", one.as_bytes()),
            ("OEBPS/text/two.xhtml", two.as_bytes()),
            ("OEBPS/styles/book.css", css.as_bytes()),
            ("OEBPS/styles/base.css", base.as_bytes()),
            ("OEBPS/text/one.smil", smil.as_bytes()),
            ("OEBPS/audio/one.mp3", b"ID3not really audio"),
        ])
    }

    fn texts(content: &Content, out: &mut String) {
        match content {
            Content::Blocks(blocks) => blocks.iter().for_each(|b| {
                texts(&b.content, out);
                out.push('\n');
            }),
            Content::Text(inlines) => {
                for inline in inlines {
                    match inline {
                        Inline::Text { text, .. } => out.push_str(text),
                        Inline::Break => out.push('\n'),
                        _ => {}
                    }
                }
            }
            Content::Table(_) | Content::Rule => {}
        }
    }

    #[test]
    fn books_open_with_their_contents_and_chapters() {
        let book = open(Archive::open("a.zip", epub(), None).unwrap()).unwrap();
        assert_eq!(book.chapters.len(), 2);
        assert!(!book.chapters[1].linear);
        assert_eq!(book.contents.len(), 2);
        assert_eq!(book.contents[0].title, "The Beginning");
        assert_eq!(book.contents[1].anchor.as_deref(), Some("later"));
        assert_eq!(book.chapters[0].title.as_deref(), Some("The Beginning"));
        assert!(!book.rtl);
        let page = book.page(0).unwrap();
        assert!(page.styled);
        assert_eq!(page.title.as_deref(), Some("x"));
        let mut text = String::new();
        texts(&page.root.as_ref().unwrap().content, &mut text);
        assert!(text.contains("Chapter One"), "{text}");
        assert!(text.contains("It was a dark night."), "{text}");
        assert!(!text.contains("alert"));
        assert_eq!(page.ids, ["s1", "later"]);
        assert_eq!(page.links.len(), 2);
        assert_eq!(page.narration.len(), 1);
        assert_eq!((page.narration[0].begin, page.narration[0].end), (1.5, Some(2.5)));
        assert_eq!(page.narration[0].anchor.as_deref(), Some("s1"));
        let mut soup = String::new();
        texts(&book.page(1).unwrap().root.unwrap().content, &mut soup);
        assert!(soup.contains("Tag soup\nsecond"), "{soup}");
        assert_eq!(archive_path("OEBPS/text/one.xhtml", "../images/a%20b.png").as_deref(), Some("OEBPS/images/a b.png"));
        assert_eq!(archive_path("a.opf", "../../x"), None);
        assert_eq!(media_time(Some("0:01:02.5")), Some(62.5));
        assert_eq!(media_time(Some("1500ms")), Some(1.5));
        assert_eq!(media_time(Some("2min")), Some(120.));
        assert_eq!(media_time(Some("x")), None);
    }
}
