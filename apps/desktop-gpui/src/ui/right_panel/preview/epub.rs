//! `openEpub` and `EpubViewer`: a book's spine, its table of contents from the EPUB 3 `nav` or
//! the NCX, and each chapter read when it is opened, through the document pages' HTML subset
//! with its pictures from the book. DRM-protected books say so.

use super::archive::{Archive, Entry};
use super::pages::{Document, PagesView, parse as parse_html};
use super::xml::{XmlNode, decode, escape, find, parse, text};
use crate::i18n::t_with;
use crate::ui::widgets::Typography;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::sync::Arc;

const MAX_CHAPTERS: usize = 4096;
const MAX_IMAGE: usize = 4 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub struct Chapter {
    pub path: String,
    pub mime: String,
    pub linear: bool,
    pub title: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Location {
    pub index: usize,
    pub title: String,
}

pub struct Book {
    archive: Archive,
    pub chapters: Vec<Chapter>,
    pub contents: Vec<Location>,
    pub first: usize,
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
            && let Some(byte) = value
                .get(at + 1..at + 3)
                .and_then(|hex| u8::from_str_radix(hex, 16).ok())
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

fn local_path(archive: &Archive, base: &str, href: &str) -> Option<String> {
    archive_path(base, href.trim()).filter(|path| entry(archive, path).is_some())
}

fn read_xml(archive: &Archive, path: &str) -> Result<XmlNode, &'static str> {
    let entry = entry(archive, path).ok_or("This document contains invalid or unsupported XML.")?;
    let bytes = archive
        .read(entry)
        .map_err(|_| "This document contains invalid or unsupported XML.")?;
    parse(&decode(&bytes))
}

/// `shortTitle`.
fn short_title(value: &str) -> Option<String> {
    let title: String = value.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(120).collect();
    (!title.is_empty()).then_some(title)
}

const IDPF_OBFUSCATION: &str = "http://www.idpf.org/2008/embedding";
const ADOBE_OBFUSCATION: &str = "http://ns.adobe.com/pdf/enc#RC";

/// `openEpub`: the package, the spine's readable chapters and the table of contents.
pub fn open(archive: Archive) -> Result<Book, &'static str> {
    let drm = "This ebook requires a reader that supports its DRM.";
    if entry(&archive, "META-INF/license.lcpl").is_some() {
        return Err(drm);
    }
    if let Ok(encryption) = read_xml(&archive, "META-INF/encryption.xml") {
        let ns = "{http://www.w3.org/2001/04/xmlenc#}";
        for data in find(&encryption, &format!("{ns}EncryptedData"), None) {
            let algorithm = find(data, &format!("{ns}EncryptionMethod"), None)
                .first()
                .and_then(|m| m.attr("Algorithm"))
                .map(str::to_owned);
            if let Some(algorithm) = algorithm
                && algorithm != IDPF_OBFUSCATION
                && algorithm != ADOBE_OBFUSCATION
            {
                return Err(drm);
            }
        }
    }
    let no_package = "This EPUB has no readable package.";
    let container = read_xml(&archive, "META-INF/container.xml").map_err(|_| no_package)?;
    let full_path = find(&container, "rootfile", None)
        .first()
        .and_then(|r| r.attr("full-path"))
        .unwrap_or("")
        .to_owned();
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
    let readable = |mime: &str| {
        matches!(
            mime,
            "application/xhtml+xml" | "text/html" | "image/svg+xml" | "image/png" | "image/jpeg" | "image/gif" | "image/webp"
        )
    };
    let source = |id: &str| -> Option<(String, String)> {
        let mut seen = Vec::new();
        let mut current = Some(id.to_owned());
        while let Some(id) = current {
            if seen.contains(&id) {
                break;
            }
            let found = item(&id)?;
            if let (Some(path), Some(mime)) = (
                local_path(&archive, &rootfile, found.attr("href").unwrap_or("")),
                found.attr("media-type"),
            ) && readable(mime)
            {
                return Some((path, mime.to_owned()));
            }
            seen.push(id);
            current = found.attr("fallback").map(str::to_owned);
        }
        None
    };
    let mut chapters: Vec<Chapter> = refs
        .iter()
        .filter_map(|reference| {
            let (path, mime) = source(reference.attr("idref")?)?;
            Some(Chapter {
                path,
                mime,
                linear: reference.attr("linear") != Some("no"),
                title: None,
            })
        })
        .collect();
    if chapters.is_empty() {
        return Err("This EPUB has no readable chapters or image pages.");
    }
    let index_of = |path: &str| chapters.iter().position(|c| c.path == path);
    let mut contents: Vec<Location> = Vec::new();
    let mut titles: Vec<Option<String>> = vec![None; chapters.len()];
    let mut add = |base: &str, href: Option<&str>, label: Option<&XmlNode>, contents: &mut Vec<Location>| {
        let (Some(href), Some(label)) = (href, label) else { return };
        let path = href.split('#').next().unwrap_or("");
        let target = if path.is_empty() { Some(base.to_owned()) } else { local_path(&archive, base, path) };
        let (Some(index), Some(title)) = (target.as_deref().and_then(index_of), short_title(&text(label))) else {
            return;
        };
        if contents.len() < MAX_CHAPTERS && !contents.iter().any(|c| c.index == index && c.title == title) {
            contents.push(Location { index, title: title.clone() });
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
            let toc = find(&root, "nav", None).into_iter().find(|nav| {
                nav.attr("epub:type").is_some_and(|t| t.split_whitespace().any(|t| t == "toc"))
            });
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
    for (chapter, title) in chapters.iter_mut().zip(titles) {
        chapter.title = title;
    }
    contents.sort_by_key(|c| c.index);
    let first = chapters.iter().position(|c| c.linear).unwrap_or(0);
    Ok(Book {
        archive,
        chapters,
        contents,
        first,
    })
}

impl Book {
    /// A chapter as document pages' HTML: the body's markup with pictures from the book.
    pub fn chapter(&self, index: usize) -> Result<Document, &'static str> {
        let chapter = self.chapters.get(index).ok_or("This EPUB has no readable chapters or image pages.")?;
        if chapter.mime.starts_with("image/") && chapter.mime != "image/svg+xml" {
            let src = self.image(&chapter.path, "");
            return Ok(if src.is_empty() {
                Document::default()
            } else {
                parse_html(&format!("<p><img src=\"{src}\"></p>"))
            });
        }
        let entry = entry(&self.archive, &chapter.path).ok_or("This EPUB has no readable chapters or image pages.")?;
        let bytes = self
            .archive
            .read(entry)
            .map_err(|_| "This document contains invalid or unsupported XML.")?;
        let source = decode(&bytes);
        let root = match parse(&source) {
            Ok(root) => root,
            // Legacy books ship tag soup in XHTML items; the HTML parser reads those.
            Err(_) if source.len() <= 2 * 1024 * 1024 => return Ok(parse_html(&source)),
            Err(error) => return Err(error),
        };
        let body = find(&root, "body", None).first().copied().unwrap_or(&root);
        let mut html = String::new();
        self.markup(body, &chapter.path, &mut html);
        Ok(parse_html(&html))
    }

    fn image(&self, path: &str, base: &str) -> String {
        use base64::Engine;
        let Some(path) = (if base.is_empty() { Some(path.to_owned()) } else { local_path(&self.archive, base, path) }) else {
            return String::new();
        };
        let mime = match path.rsplit('.').next().map(str::to_ascii_lowercase).as_deref() {
            Some("png") => "png",
            Some("jpg" | "jpeg") => "jpeg",
            Some("gif") => "gif",
            Some("webp") => "webp",
            _ => return String::new(),
        };
        let Some(found) = entry(&self.archive, &path) else { return String::new() };
        match self.archive.read(found) {
            Ok(bytes) if bytes.len() <= MAX_IMAGE => format!(
                "data:image/{mime};base64,{}",
                base64::engine::general_purpose::STANDARD.encode(bytes)
            ),
            _ => String::new(),
        }
    }

    fn markup(&self, node: &XmlNode, base: &str, out: &mut String) {
        if node.name == "#text" {
            out.push_str(&escape(&node.text));
            return;
        }
        let name = node.name.rsplit(':').next().unwrap_or(&node.name);
        let name = name.rsplit('}').next().unwrap_or(name);
        if matches!(name, "head" | "script" | "style" | "iframe" | "embed" | "foreignObject" | "template" | "noscript") {
            return;
        }
        if name == "img" || name == "image" {
            let href = node
                .attr("src")
                .or_else(|| node.attr("xlink:href"))
                .or_else(|| node.attr("href"))
                .unwrap_or("");
            let src = self.image(href, base);
            if !src.is_empty() {
                out.push_str(&format!("<img src=\"{src}\" alt=\"{}\">", escape(node.attr("alt").unwrap_or(""))));
            }
            return;
        }
        let kept: Vec<String> = ["colspan", "rowspan", "start", "value", "type"]
            .iter()
            .filter_map(|attr| node.attr(attr).map(|value| format!(" {attr}=\"{}\"", escape(value))))
            .collect();
        out.push_str(&format!("<{name}{}>", kept.concat()));
        for child in &node.children {
            self.markup(child, base, out);
        }
        out.push_str(&format!("</{name}>"));
    }
}

/// `EpubViewer`: chapter navigation over the contents and the chapters left out of them, and
/// the chapter at the reading size.
pub struct EpubView {
    book: Arc<Book>,
    size: u64,
    index: usize,
    pages: Entity<PagesView>,
    loading: bool,
    error: Option<String>,
    _load: Option<Task<()>>,
}

impl EpubView {
    pub fn new(book: Book, size: u64, cx: &mut Context<Self>) -> Self {
        let first = book.first;
        let pages = cx.new(|_| PagesView::new(Arc::new(Document::default()), Box::new(String::new)));
        let mut this = Self {
            book: Arc::new(book),
            size,
            index: first,
            pages,
            loading: true,
            error: None,
            _load: None,
        };
        this.show(first, cx);
        this
    }

    fn label(&self, index: usize) -> String {
        self.book
            .chapters
            .get(index)
            .and_then(|c| c.title.clone())
            .unwrap_or_else(|| t_with("Chapter {number}", &[("number", &(index + 1).to_string())]))
    }

    fn show(&mut self, index: usize, cx: &mut Context<Self>) {
        self.index = index;
        let (count, size) = (self.book.chapters.len(), self.size);
        self.pages.update(cx, |pages, cx| {
            pages.set_details(
                Box::new(move || {
                    let args = [("page", (index + 1).to_string()), ("count", count.to_string())];
                    let args = args.each_ref().map(|(name, value)| (*name, value.as_str()));
                    let size = if size > 0 {
                        format!(" · {}", crate::model::file_preview::format_size(size))
                    } else {
                        String::new()
                    };
                    format!("{}{size}", t_with("Chapter {page} of {count}", &args))
                }),
                cx,
            )
        });
        self.loading = true;
        self.error = None;
        let book = self.book.clone();
        self._load = Some(cx.spawn(async move |this, cx| {
            let chapter = cx.background_executor().spawn(async move { book.chapter(index) }).await;
            let _ = this.update(cx, |this, cx| {
                if this.index != index {
                    return;
                }
                this.loading = false;
                match chapter {
                    Ok(document) => {
                        let document = Arc::new(document);
                        this.pages.update(cx, |pages, cx| pages.set_document(document, cx));
                    }
                    Err(error) => this.error = Some(error.into()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl Render for EpubView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let book = self.book.clone();
        let index = self.index;
        let previous = (0..index).rev().find(|i| book.chapters[*i].linear);
        let next = (index + 1..book.chapters.len()).find(|i| book.chapters[*i].linear);
        let mut options: Vec<(usize, String)> = book.contents.iter().map(|c| (c.index, c.title.clone())).collect();
        for chapter in 0..book.chapters.len() {
            if !book.contents.iter().any(|c| c.index == chapter) {
                options.push((chapter, self.label(chapter)));
            }
        }
        options.sort_by_key(|(index, _)| *index);
        let selected = options
            .iter()
            .position(|(i, _)| *i == index)
            .map(|at| at.to_string())
            .unwrap_or_default();
        let choices = options
            .iter()
            .enumerate()
            .map(|(at, (_, title))| crate::ui::settings::kit::choice(at.to_string(), title.clone()))
            .collect();
        let view = cx.entity().downgrade();
        let picker = crate::ui::settings::kit::select("epub-chapter", choices, selected, move |value, _, cx| {
            let Ok(at) = value.parse::<usize>() else { return };
            let Some((chapter, _)) = options.get(at).cloned() else { return };
            let _ = view.update(cx, |this, cx| this.show(chapter, cx));
        })
        .width(280.);
        let body: AnyElement = match (&self.error, self.loading) {
            (Some(error), _) => super::failure(error.clone(), None, cx),
            (None, true) => super::loading(cx),
            (None, false) => self.pages.clone().into_any_element(),
        };
        v_flex()
            .flex_1()
            .min_h_0()
            .size_full()
            .when(book.chapters.len() > 1 || book.contents.len() > 1, |d| {
                d.child(
                    h_flex()
                        .min_h(px(40.))
                        .flex_none()
                        .gap_2()
                        .border_b_1()
                        .border_color(cx.theme().border.opacity(0.6))
                        .px_3()
                        .tw_xs()
                        .child(
                            super::action("epub-previous", Lucide::ChevronLeft, "Previous chapter", None, previous.is_some(), cx)
                                .when_some(previous, |d, previous| {
                                    d.on_click(cx.listener(move |this, _, _, cx| this.show(previous, cx)))
                                }),
                        )
                        .child(div().min_w_0().flex_1().child(picker))
                        .child(
                            super::action("epub-next", Lucide::ChevronRight, "Next chapter", None, next.is_some(), cx)
                                .when_some(next, |d, next| d.on_click(cx.listener(move |this, _, _, cx| this.show(next, cx)))),
                        ),
                )
            })
            .child(body)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::{archive_path, open};
    use crate::ui::right_panel::preview::archive::Archive;

    pub(crate) fn epub() -> Vec<u8> {
        let container = r#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#;
        let opf = r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id"><metadata/><manifest><item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/><item id="c1" href="text/one.xhtml" media-type="application/xhtml+xml"/><item id="c2" href="text/two.xhtml" media-type="application/xhtml+xml"/><item id="cover" href="images/cover.css" media-type="text/css"/></manifest><spine><itemref idref="c1"/><itemref idref="c2" linear="no"/></spine></package>"#;
        let nav = r#"<?xml version="1.0"?><html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops"><body><nav epub:type="toc"><ol><li><a href="text/one.xhtml">The   Beginning</a></li></ol></nav></body></html>"#;
        let one = r#"<?xml version="1.0"?><!DOCTYPE html><html xmlns="http://www.w3.org/1999/xhtml"><head><title>x</title><style>p{color:red}</style></head><body><h1>Chapter One</h1><p>It was a <em>dark</em> night.</p><script>alert(1)</script></body></html>"#;
        let two = r#"<html><body><p>Tag soup<br>second</body></html>"#;
        crate::ui::right_panel::preview::archive::tests::zip(&[
            ("mimetype", b"application/epub+zip"),
            ("META-INF/container.xml", container.as_bytes()),
            ("OEBPS/content.opf", opf.as_bytes()),
            ("OEBPS/nav.xhtml", nav.as_bytes()),
            ("OEBPS/text/one.xhtml", one.as_bytes()),
            ("OEBPS/text/two.xhtml", two.as_bytes()),
        ])
    }

    #[test]
    fn books_open_with_their_contents_and_chapters() {
        let book = open(Archive::open("a.zip", epub(), None).unwrap()).unwrap();
        assert_eq!(book.chapters.len(), 2);
        assert!(!book.chapters[1].linear);
        assert_eq!(book.contents.len(), 1);
        assert_eq!(book.contents[0].title, "The Beginning");
        assert_eq!(book.chapters[0].title.as_deref(), Some("The Beginning"));
        let one = book.chapter(0).unwrap().text();
        assert_eq!(one, "Chapter One\nIt was a dark night.\n");
        assert!(book.chapter(1).unwrap().text().contains("Tag soup\nsecond"));
        assert_eq!(archive_path("OEBPS/text/one.xhtml", "../images/a%20b.png").as_deref(), Some("OEBPS/images/a b.png"));
        assert_eq!(archive_path("a.opf", "../../x"), None);
    }
}
