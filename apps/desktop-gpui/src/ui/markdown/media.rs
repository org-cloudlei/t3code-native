//! Media and the links that open things, inside a message's markdown: `ChatMarkdownImage`,
//! `ChatMarkdownVideo` and `ChatMarkdownImageFallback` (`chat/ChatMarkdownMedia.tsx`), and what a
//! click on a file, thread, citation or media link does (`MarkdownFileLink`, `MarkdownThreadLink`,
//! `ChatMarkdown`'s `a` renderer).

use crate::i18n::{t, t_ctx};
use super::Pal;
use super::links;
use super::parse::{Block, Document, Media};
use crate::state::{Route, Stores};
use crate::ui::media::{self, Item, MediaKind, Preview, Source, store};
use crate::ui::thread_menu;
use crate::ui::widgets::{Typography, lucide};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::component::native_menu::NativeMenu;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::rc::Rc;

/// `max-w-[min(100%,30rem)]` and `max-h-[30rem]`.
const MEDIA_MAX: f32 = 480.;

/// The thread a message belongs to, which its relative paths and media resolve in.
#[derive(Clone, Default, Debug, PartialEq, Eq, Hash)]
pub struct Place {
    pub thread_id: Option<String>,
    /// The thread's workspace (`cwd`).
    pub cwd: Option<String>,
    /// Where relative pictures resolve (`imageBaseDir`), when not the workspace: a Markdown
    /// file's own folder.
    pub image_base: Option<String>,
}

impl Place {
    pub fn of_thread(thread_id: Option<&str>, cx: &App) -> Self {
        let Some(thread_id) = thread_id.filter(|id| !id.is_empty()) else {
            return Self::default();
        };
        let shell = &Stores::get(cx).shell.read(cx).shell;
        let cwd = shell.thread(thread_id).and_then(|thread| {
            thread
                .worktree_path
                .clone()
                .or_else(|| shell.project(&thread.project_id).map(|p| p.workspace_root.clone()))
        });
        Self {
            thread_id: Some(thread_id.to_owned()),
            cwd: cwd.filter(|cwd| !cwd.is_empty()),
            image_base: None,
        }
    }

    /// `joinWorkspacePath` for a path written relative to the workspace.
    fn absolute(&self, path: &str) -> Option<String> {
        if path.starts_with('/') || windows_absolute(path) {
            return Some(path.to_owned());
        }
        let root = self.cwd.as_deref()?;
        let separator = if windows_absolute(root) { '\\' } else { '/' };
        let path = path.trim_start_matches("./");
        Some(format!(
            "{}{separator}{}",
            root.trim_end_matches(['/', '\\']),
            path.trim_start_matches(['/', '\\'])
        ))
    }

    /// `workspaceRelativeFilePath`: the path inside the workspace, which the Files panel opens.
    fn relative(&self, path: &str) -> Option<String> {
        let path = path.trim_start_matches("./");
        if !path.starts_with('/') && !windows_absolute(path) {
            return (!path.starts_with("../") && !path.starts_with("~/")).then(|| path.to_owned());
        }
        let root = self.cwd.as_deref()?.trim_end_matches(['/', '\\']);
        let rest = path.strip_prefix(root)?;
        rest.strip_prefix(['/', '\\']).map(str::to_owned)
    }
}

fn windows_absolute(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && matches!(bytes[2], b'/' | b'\\')
}

/// `classifyMarkdownImageSource`: where an image's bytes come from, or `None` when it may not
/// load at all.
pub fn image_source(src: &str, place: &Place) -> Option<Source> {
    let src = src.trim().trim_start_matches('<').trim_end_matches('>');
    if src.is_empty() || src.starts_with('#') || src.starts_with('?') {
        return None;
    }
    let lower = src.to_ascii_lowercase();
    if lower.starts_with("http:") || lower.starts_with("https:") || lower.starts_with("data:") || src.starts_with("//") {
        return Some(Source::Url(media::absolute_media_url(src)));
    }
    let thread_id = place.thread_id.as_deref()?;
    let target = links::file_link(src).map(|t| t.path).or_else(|| {
        let path = src.split(['?', '#']).next().unwrap_or(src);
        (!path.is_empty()).then(|| path.to_owned())
    })?;
    if target.starts_with("~/") || (target.contains(':') && !windows_absolute(&target)) {
        return None;
    }
    let relative = !target.starts_with('/') && !windows_absolute(&target);
    let path = match &place.image_base {
        Some(base) if relative => Place {
            cwd: Some(base.clone()),
            ..place.clone()
        }
        .absolute(&target)?,
        _ => place.absolute(&target)?,
    };
    let mut resource = json!({"_tag": "media-file", "threadId": thread_id, "path": path});
    if relative {
        resource["hostOnly"] = json!(true);
    }
    Some(Source::asset(resource))
}

/// `authoredImageSizeStyle` folded with the picture's own size: the box's width and its aspect,
/// at most 30rem either way.
fn box_size(natural: Option<(f32, f32)>, authored: (Option<f32>, Option<f32>)) -> Option<(f32, f32)> {
    let (width, height) = match (authored, natural) {
        ((Some(w), Some(h)), _) => (w, h),
        ((Some(w), None), Some((nw, nh))) => (w.min(nw), w.min(nw) * nh / nw.max(1.)),
        ((None, Some(h)), Some((nw, nh))) => (h.min(nh) * nw / nh.max(1.), h.min(nh)),
        (_, Some(size)) => size,
        _ => return None,
    };
    let (width, height) = (width.max(1.), height.max(1.));
    let shown = width.min(MEDIA_MAX).min(MEDIA_MAX * width / height);
    Some((shown, width / height))
}

/// The images of a message in reading order, which its viewer pages through
/// (`markdownImageGallery`).
fn gallery(doc: &Document, place: &Place) -> Vec<(usize, Item)> {
    fn walk(blocks: &[Block], place: &Place, out: &mut Vec<(usize, Item)>) {
        for block in blocks {
            match block {
                Block::Media(media) => {
                    let kind = media::media_kind(&media.src);
                    if matches!(kind, Some(MediaKind::Video | MediaKind::Audio)) {
                        continue;
                    }
                    if let Some(source) = image_source(&media.src, place) {
                        out.push((media.index, item_for(media, source)));
                    }
                }
                Block::Quote(children) | Block::Alert(_, children) => walk(children, place, out),
                Block::Details(details) => walk(&details.blocks, place, out),
                Block::List(list) | Block::Footnotes(list) => {
                    for item in &list.items {
                        walk(&item.blocks, place, out);
                    }
                }
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    walk(&doc.blocks, place, &mut out);
    out
}

fn item_for(media: &Media, source: Source) -> Item {
    let name = media.alt.trim();
    let original_url = match &source {
        Source::Url(url) if media::web_url(url) => Some(url.clone()),
        _ => None,
    };
    Item {
        name: if name.is_empty() {
            t_ctx("image", "fallback name of an image without alt text").into()
        } else {
            name.to_owned().into()
        },
        vector: media::is_vector(&media.src),
        kind: media::Kind::Image(source),
        snapshot: None,
        original_url,
    }
}

/// Opens the message's images in the viewer at `index`.
fn open_gallery(doc: &Document, place: &Place, index: usize, window: &mut Window, cx: &mut App) {
    let items = gallery(doc, place);
    let at = items.iter().position(|(i, _)| *i == index).unwrap_or(0);
    media::viewer::open(
        Preview {
            items: items.into_iter().map(|(_, item)| item).collect(),
            index: at,
        },
        window,
        cx,
    );
}

/// `ChatMarkdownMediaUnavailableLabel`.
fn unavailable_label(kind: MediaKind, alt: &str, detail: Option<&str>) -> String {
    let label = match kind {
        MediaKind::Audio => t("Audio unavailable"),
        MediaKind::Video => t("Video unavailable"),
        MediaKind::Image => t("Image unavailable"),
    };
    let detail = detail.map(t);
    [Some(label.as_str()), Some(alt).filter(|a| !a.is_empty()), detail.as_deref()]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ")
}

/// `ChatMarkdownImageFallback`: the inline note a missing picture leaves.
fn fallback(kind: MediaKind, alt: &str, detail: Option<&str>, pal: &Pal) -> AnyElement {
    h_flex()
        .flex_none()
        .rounded(px(6.))
        .border_1()
        .border_color(pal.border.opacity(0.4))
        .bg(pal.muted_bg.opacity(0.4))
        .px_2()
        .py_1()
        .gap(px(6.))
        .tw_xs()
        .text_color(pal.muted)
        .child(lucide(Lucide::TriangleAlert).size(px(14.)).flex_none())
        .child(unavailable_label(kind, alt, detail))
        .into_any_element()
}

const MISSING_ACCESS: &str = "This connection cannot read host files. Pair again with a new link to view it.";

/// A markdown image, video or audio file.
pub(super) fn render(
    media: &Media,
    doc: &Rc<Document>,
    place: &Place,
    pal: &Pal,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let kind = media::media_kind(&media.src).unwrap_or(MediaKind::Image);
    let source = image_source(&media.src, place);
    let alt = media.alt.to_string();
    let Some(source) = source else {
        // A host path with no media extension reads as a file link.
        if kind == MediaKind::Image
            && media::media_kind(&media.src).is_none()
            && let Some(target) = links::file_link(&media.src)
        {
            return file_chip(&target, &media.src, place, cx);
        }
        return fallback(kind, &alt, None, pal);
    };
    match kind {
        MediaKind::Audio => audio(&alt, &media.src, &source, place, window, cx),
        MediaKind::Video => video(media, &source, pal, cx),
        MediaKind::Image => image(media, doc, place, source, pal, window, cx),
    }
}

fn image(
    media: &Media,
    doc: &Rc<Document>,
    place: &Place,
    source: Source,
    pal: &Pal,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let framed = matches!(source, Source::Asset(_));
    let state = store::image(&source, store::Tier::Inline, window, cx);
    let authored = (media.width, media.height);
    let alt = media.alt.to_string();
    let index = media.index;
    let border = pal.border.opacity(0.4);
    let frame = move |d: Div| d.rounded(px(8.)).border_1().border_color(border).overflow_hidden();
    let framed_stateful = move |d: Stateful<Div>| {
        d.rounded(px(8.)).border_1().border_color(border).overflow_hidden()
    };
    match state {
        store::State::Ready { image, natural } => {
            let natural = (natural.0 as f32, natural.1 as f32);
            let (width, aspect) = box_size(Some(natural), authored).unwrap_or((natural.0, 1.));
            let doc = doc.clone();
            let place = place.clone();
            div()
                .id(("md-media", index))
                .flex_none()
                .w(px(width))
                .max_w_full()
                .when(framed, framed_stateful)
                .map(|mut d| {
                    d.style().aspect_ratio = Some(aspect);
                    d
                })
                .cursor_pointer()
                .child(img(image).size_full())
                .on_click(move |_, window, cx| open_gallery(&doc, &place, index, window, cx))
                .into_any_element()
        }
        store::State::Loading(known) if media.standalone => {
            let known = known.map(|(w, h)| (w as f32, h as f32));
            let sized = box_size(known, authored);
            frame(div().flex_none())
                .bg(pal.muted_bg.opacity(0.6))
                .map(|mut d| {
                    match sized {
                        Some((width, aspect)) => {
                            d = d.w(px(width));
                            d.style().aspect_ratio = Some(aspect);
                        }
                        None => {
                            d = d.w_full().max_w(px(MEDIA_MAX));
                            d.style().aspect_ratio = Some(16. / 9.);
                        }
                    }
                    d
                })
                .max_w_full()
                .into_any_element()
        }
        store::State::Loading(_) => div().into_any_element(),
        store::State::Failed(failure) => {
            let detail = (failure == store::Failure::MissingFileAccess).then_some(MISSING_ACCESS);
            if !media.standalone {
                return fallback(MediaKind::Image, &alt, detail, pal);
            }
            frame(div().flex_none())
                .w_full()
                .max_w(px(MEDIA_MAX))
                .bg(pal.muted_bg.opacity(0.6))
                .map(|mut d| {
                    d.style().aspect_ratio = Some(16. / 9.);
                    d
                })
                .flex()
                .items_center()
                .justify_center()
                .p_2()
                .child(
                    h_flex()
                        .gap(px(6.))
                        .tw_xs()
                        .text_color(pal.muted)
                        .child(lucide(Lucide::TriangleAlert).size(px(14.)).flex_none())
                        .child(unavailable_label(MediaKind::Image, &alt, detail)),
                )
                .into_any_element()
        }
    }
}

/// `ChatMarkdownVideo`. GPUI has no video element, so the frame offers the file outside the app.
fn video(media: &Media, source: &Source, pal: &Pal, cx: &App) -> AnyElement {
    let original = match source {
        Source::Url(url) if media::web_url(url) => Some(url.clone()),
        _ => None,
    };
    let item = Item {
        name: media.alt.clone(),
        kind: media::Kind::Video(Some(source.clone())),
        vector: false,
        snapshot: None,
        original_url: original,
    };
    v_flex()
        .id(("md-video", media.index))
        .flex_none()
        .w_full()
        .max_w(px(MEDIA_MAX))
        .map(|mut d| {
            d.style().aspect_ratio = Some(16. / 9.);
            d
        })
        .rounded(px(8.))
        .border_1()
        .border_color(pal.border.opacity(0.4))
        .bg(black())
        .items_center()
        .justify_center()
        .gap_3()
        .child(
            div()
                .size(px(32.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(white().opacity(0.15))
                .child(svg().path("app-icons/PlayFilled.svg").size(px(16.)).text_color(white())),
        )
        .children(media::viewer::open_media_link(&item, cx))
        .into_any_element()
}

/// An audio file (`InlineAudioPreview`): a chip that plays it in place, and previews a workspace
/// file in the panel.
fn audio(alt: &str, src: &str, source: &Source, place: &Place, window: &mut Window, cx: &mut App) -> AnyElement {
    let name = src
        .split(['?', '#'])
        .next()
        .unwrap_or(src)
        .rsplit(['/', '\\'])
        .next()
        .filter(|n| !n.is_empty())
        .unwrap_or(if alt.is_empty() { "Audio" } else { alt })
        .to_owned();
    let open: Option<media::audio_chip::OpenFile> = match source {
        Source::Asset(_) => place.relative(src).map(|path| {
            Rc::new(move |cx: &mut App| {
                let stores = Stores::get(cx);
                crate::ui::right_panel::open_file(&stores, &path, cx);
            }) as media::audio_chip::OpenFile
        }),
        Source::Url(_) => None,
    };
    div()
        .min_w_0()
        .max_w_full()
        .flex()
        .tw_sm()
        .child(media::audio_chip::chip(&name, source.clone(), open, window, cx))
        .into_any_element()
}

/// A file chip outside a text flow (an image whose source is not media).
fn file_chip(target: &links::FileTarget, href: &str, place: &Place, cx: &App) -> AnyElement {
    let icon = crate::ui::composer::chip::ChipIcon::File(target.path.clone());
    let href = href.to_owned();
    let place = place.clone();
    div()
        .id(SharedString::from(format!("md-file-{href}")))
        .flex_none()
        .cursor_pointer()
        .child(crate::ui::composer::chip::render(&icon, target.label().into(), false, cx))
        .on_click(move |_, window, cx| open_link(&href, &place, window, cx))
        .into_any_element()
}

/// `MarkdownLinkFavicon`: a source control host's mark, else the site's favicon once it loads,
/// else a globe.
pub fn favicon(host: &str, link: Hsla, window: &mut Window, cx: &mut App) -> AnyElement {
    let brand = match host.to_ascii_lowercase().as_str() {
        "github.com" | "www.github.com" | "gist.github.com" => Some("app-icons/GitHub.svg"),
        "gitlab.com" | "www.gitlab.com" => Some("app-icons/GitLab.svg"),
        _ => None,
    };
    if let Some(path) = brand {
        return svg().path(path).size(px(14.)).text_color(link).into_any_element();
    }
    if public_host(host) {
        let url = format!(
            "https://www.google.com/s2/favicons?domain={}&sz=32",
            url::form_urlencoded::byte_serialize(host.as_bytes()).collect::<String>()
        );
        if let store::State::Ready { image, .. } =
            store::image(&Source::Url(url), store::Tier::Inline, window, cx)
        {
            return img(image).size(px(14.)).rounded(px(2.)).into_any_element();
        }
    }
    lucide(Lucide::Globe)
        .size(px(14.))
        .text_color(link)
        .into_any_element()
}

/// `isPublicFaviconHost`: a name on the public web, not a machine on this network.
fn public_host(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if host.parse::<std::net::IpAddr>().is_ok() || host.starts_with('[') {
        return false;
    }
    host.contains('.')
        && !["localhost", ".local", ".localhost", ".internal", ".lan", ".home.arpa", ".test"]
            .iter()
            .any(|suffix| host == suffix.trim_start_matches('.') || host.ends_with(suffix))
}

/// What a click on a markdown link does.
pub fn open_link(url: &str, place: &Place, window: &mut Window, cx: &mut App) {
    if let Some(citation) = links::citation(url) {
        crate::ui::citation::reveal(&citation, window, cx);
        return;
    }
    if let Some(thread) = links::thread_link(url) {
        let stores = Stores::get(cx);
        if stores.shell.read(cx).shell.thread(&thread.thread_id).is_some() {
            stores.navigate(Route::Thread(thread.thread_id), cx);
        } else {
            stores.show_toast(
                crate::state::Toast::error(crate::i18n::t_jsx("Thread unavailable"))
                    .description("This thread is not on a connected environment."),
                cx,
            );
        }
        return;
    }
    if links::web(url) {
        // A link to a picture or a video opens it in the viewer.
        if matches!(media::media_kind(url), Some(MediaKind::Image)) && media::web_url(url) {
            media::viewer::open(
                Preview {
                    items: vec![Item {
                        original_url: Some(url.to_owned()),
                        vector: media::is_vector(url),
                        ..Item::image(
                            url.rsplit('/').next().unwrap_or("image").to_owned(),
                            Source::Url(url.to_owned()),
                        )
                    }],
                    index: 0,
                },
                window,
                cx,
            );
            return;
        }
        cx.open_url(url);
        return;
    }
    let target = links::file_link(url).or_else(|| links::inline_code_file(url));
    if let Some(target) = target {
        open_file(&target, place, window, cx);
    }
}

/// `MarkdownFileLink`'s primary action: the Files panel for a workspace file, the viewer for
/// media, else the editor.
fn open_file(target: &links::FileTarget, place: &Place, window: &mut Window, cx: &mut App) {
    let stores = Stores::get(cx);
    if matches!(media::media_kind(&target.path), Some(MediaKind::Image))
        && let Some(source) = image_source(&target.path, place)
    {
        let name = target.path.rsplit(['/', '\\']).next().unwrap_or(&target.path).to_owned();
        media::viewer::open(
            Preview {
                items: vec![Item {
                    vector: media::is_vector(&target.path),
                    ..Item::image(name, source)
                }],
                index: 0,
            },
            window,
            cx,
        );
        return;
    }
    if place.thread_id.is_some()
        && let Some(relative) = place.relative(&target.path)
    {
        crate::ui::right_panel::open_file(&stores, &relative, cx);
        return;
    }
    open_in_editor(target, place, cx);
}

fn available_editors(cx: &App) -> Vec<String> {
    Stores::get(cx)
        .config
        .read(cx)
        .config
        .raw
        .get("availableEditors")
        .and_then(Value::as_array)
        .map(|e| e.iter().filter_map(Value::as_str).map(str::to_owned).collect())
        .unwrap_or_default()
}

fn open_in_editor(target: &links::FileTarget, place: &Place, cx: &mut App) {
    let stores = Stores::get(cx);
    let last = stores.prefs.read(cx).prefs.last_editor.clone();
    let available = available_editors(cx);
    let Some(editor) = crate::ui::details::preferred_editor(last.as_deref(), &available) else {
        return;
    };
    let Some(path) = place.absolute(&target.path) else {
        return;
    };
    let path = links::FileTarget {
        path,
        line: target.line,
        column: target.column,
    }
    .with_position();
    stores
        .client
        .call("shell.openInEditor", json!({"cwd": path, "editor": editor}));
}

/// What the file link menu does (`showFileContextMenu`).
#[derive(Clone, Debug, PartialEq)]
pub enum FileChoice {
    Preview,
    Open,
    Reveal,
    CopyRelative,
    CopyFull,
}

/// A file link menu's pick, dispatched once the menu has closed.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = t3, no_json)]
pub struct FileLinkMenu {
    pub choice: FileChoice,
    pub path: String,
    pub line: Option<u32>,
    pub column: Option<u32>,
    pub thread_id: Option<String>,
    pub cwd: Option<String>,
}

struct MenuHandler;

impl Global for MenuHandler {}

/// The menu a right-click on a file link opens, where the pointer is.
pub fn show_file_menu(url: &str, place: &Place, position: Point<Pixels>, window: &mut Window, cx: &mut App) {
    let Some(target) = links::file_link(url).or_else(|| links::inline_code_file(url)) else {
        return;
    };
    if !cx.has_global::<MenuHandler>() {
        cx.set_global(MenuHandler);
        cx.on_action(|action: &FileLinkMenu, cx: &mut App| {
            let target = links::FileTarget {
                path: action.path.clone(),
                line: action.line,
                column: action.column,
            };
            let place = Place {
                thread_id: action.thread_id.clone(),
                cwd: action.cwd.clone(),
                image_base: None,
            };
            run_file_choice(&action.choice, &target, &place, cx);
        });
    }
    let action = |choice: FileChoice| FileLinkMenu {
        choice,
        path: target.path.clone(),
        line: target.line,
        column: target.column,
        thread_id: place.thread_id.clone(),
        cwd: place.cwd.clone(),
    };
    let mut items: Vec<MenuItem> = Vec::new();
    if matches!(media::media_kind(&target.path), Some(MediaKind::Image)) && place.thread_id.is_some() {
        items.push(MenuItem::action(t("Preview media"), action(FileChoice::Preview)));
    }
    let last = Stores::get(cx).prefs.read(cx).prefs.last_editor.clone();
    let local = crate::backend::http_base().is_some();
    if local
        && let Some(editor) = crate::ui::details::preferred_editor(last.as_deref(), &available_editors(cx))
    {
        items.push(MenuItem::action(
            crate::i18n::t_with("Open in {editor}", &[("editor", &crate::ui::details::editor_name(editor))]),
            action(FileChoice::Open),
        ));
    }
    if local {
        let reveal = if cfg!(target_os = "macos") {
            t("Reveal in Finder")
        } else if cfg!(target_os = "windows") {
            t("Reveal in File Explorer")
        } else {
            t("Reveal in Files")
        };
        items.push(MenuItem::action(reveal, action(FileChoice::Reveal)));
    }
    if place.relative(&target.path).is_some() {
        items.push(MenuItem::action(t("Copy relative path"), action(FileChoice::CopyRelative)));
    }
    items.push(MenuItem::action(t("Copy full path"), action(FileChoice::CopyFull)));
    let _ = thread_menu::entries;
    NativeMenu::from(Menu::new("").items(items)).show(position, window, cx);
}

fn run_file_choice(choice: &FileChoice, target: &links::FileTarget, place: &Place, cx: &mut App) {
    let position = &target.with_position()[target.path.len()..];
    match choice {
        FileChoice::Preview => {
            if let Some(window) = cx.active_window() {
                let target = target.clone();
                let place = place.clone();
                let _ = window.update(cx, move |_, window, cx| open_file(&target, &place, window, cx));
            }
        }
        FileChoice::Open => open_in_editor(target, place, cx),
        FileChoice::Reveal => {
            if let Some(path) = place.absolute(&target.path) {
                cx.reveal_path(std::path::Path::new(&path));
            }
        }
        FileChoice::CopyRelative => {
            if let Some(relative) = place.relative(&target.path) {
                cx.write_to_clipboard(ClipboardItem::new_string(format!("{relative}{position}")));
            }
        }
        FileChoice::CopyFull => {
            let full = place.absolute(&target.path).unwrap_or_else(|| target.path.clone());
            cx.write_to_clipboard(ClipboardItem::new_string(format!("{full}{position}")));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Place, box_size, image_source};
    use crate::ui::media::Source;

    fn place() -> Place {
        Place {
            thread_id: Some("t1".into()),
            cwd: Some("/work/app".into()),
            image_base: None,
        }
    }

    #[test]
    fn relative_images_read_through_the_host() {
        let Some(Source::Asset(resource)) = image_source("shots/a.png", &place()) else {
            panic!()
        };
        let resource: serde_json::Value = serde_json::from_str(&resource).unwrap();
        assert_eq!(resource["_tag"], "media-file");
        assert_eq!(resource["path"], "/work/app/shots/a.png");
        assert_eq!(resource["hostOnly"], true);
        assert_eq!(
            image_source("https://x.dev/a.png", &place()),
            Some(Source::Url("https://x.dev/a.png".into()))
        );
        assert_eq!(image_source("~/a.png", &place()), None);
        assert_eq!(image_source("a.png", &Place::default()), None);
    }

    #[test]
    fn boxes_fit_thirty_rem_and_keep_their_aspect() {
        assert_eq!(box_size(Some((2000., 1000.)), (None, None)), Some((480., 2.)));
        assert_eq!(box_size(Some((400., 1600.)), (None, None)), Some((120., 0.25)));
        assert_eq!(box_size(Some((100., 50.)), (None, None)), Some((100., 2.)));
        assert_eq!(box_size(None, (Some(200.), Some(100.))), Some((200., 2.)));
        assert_eq!(box_size(None, (None, None)), None);
    }

    #[test]
    fn workspace_paths_open_relative_to_it() {
        let place = place();
        assert_eq!(place.relative("/work/app/src/a.ts").as_deref(), Some("src/a.ts"));
        assert_eq!(place.relative("./src/a.ts").as_deref(), Some("src/a.ts"));
        assert_eq!(place.relative("/etc/hosts"), None);
    }
}
