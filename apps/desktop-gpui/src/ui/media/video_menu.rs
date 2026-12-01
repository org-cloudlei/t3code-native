//! `MediaActions` for a video: the menu a right-click (or Shift+F10) on the player opens, with
//! the file's paths or the link to copy, "Open in file viewer" where the caller offers it, and
//! "Save video"; and the path or link the player names while hovered.

use super::store::Source;
use crate::i18n::t;
use crate::model::toast::Toast;
use crate::state::Stores;
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::native_menu::NativeMenu;
use gpui_kit::*;
use std::cell::RefCell;
use std::rc::Rc;

/// `MediaReference`: where the video lives, as the menu copies it.
#[derive(Clone, Debug, PartialEq)]
pub enum Reference {
    File { path: String, relative: Option<String> },
    Url(String),
}

/// `onOpenFile`: shows the file in the file viewer.
pub type OpenFile = Rc<dyn Fn(&mut Window, &mut App)>;

/// `MediaActionSource` for a video.
#[derive(Clone)]
pub struct Actions {
    pub name: String,
    pub reference: Option<Reference>,
    pub open_file: Option<OpenFile>,
}

impl Actions {
    pub fn new(name: impl Into<String>, reference: Option<Reference>) -> Self {
        Self {
            name: name.into(),
            reference,
            open_file: None,
        }
    }

    /// What hovering the player shows: the path, the link, or the name.
    pub fn tooltip(&self) -> String {
        match &self.reference {
            Some(Reference::File { path, .. }) => path.clone(),
            Some(Reference::Url(url)) => url.clone(),
            None => self.name.clone(),
        }
    }

    /// `mediaFileName`: the name the saved file gets.
    fn file_name(&self) -> String {
        self.reference
            .as_ref()
            .and_then(reference_file_name)
            .or_else(|| Some(self.name.clone()).filter(|n| !n.is_empty()))
            .unwrap_or_else(|| "video".to_owned())
    }
}

/// `isWindowsAbsolutePath`.
fn windows_absolute(path: &str) -> bool {
    let bytes = path.as_bytes();
    (bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && matches!(bytes[2], b'\\' | b'/'))
        || path.starts_with("\\\\")
}

/// `absolutePathParts`: the root and segments of an absolute path.
fn path_parts(path: &str) -> Option<(bool, String, Vec<&str>)> {
    if windows_absolute(path) {
        let (root, rest) = match path.strip_prefix("\\\\") {
            Some(rest) => ("\\\\", rest),
            None => (&path[..2], &path[3..]),
        };
        return Some((true, root.to_lowercase(), rest.split(['\\', '/']).filter(|s| !s.is_empty()).collect()));
    }
    path.starts_with('/')
        .then(|| (false, "/".to_owned(), path.split('/').filter(|s| !s.is_empty()).collect()))
}

/// `mediaFileReference`: the path, and its path inside the workspace when it is in it.
pub fn file_reference(path: &str, workspace_root: Option<&str>) -> Reference {
    let relative = (|| {
        let (windows, root, target) = path_parts(path)?;
        let (workspace_windows, workspace_root, workspace) = path_parts(workspace_root?)?;
        let same = |a: &str, b: &str| if windows { a.eq_ignore_ascii_case(b) } else { a == b };
        let inside = windows == workspace_windows
            && root == workspace_root
            && target.len() > workspace.len()
            && workspace.iter().zip(&target).all(|(a, b)| same(a, b));
        inside.then(|| target[workspace.len()..].join(if windows { "\\" } else { "/" }))
    })();
    Reference::File {
        path: path.to_owned(),
        relative,
    }
}

/// `mediaUrlReference`: an `http(s)` or protocol-relative link.
pub fn url_reference(url: &str) -> Option<Reference> {
    let lower = url.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("//")) {
        return None;
    }
    let absolute = super::absolute_media_url(url);
    url::Url::parse(&absolute)
        .ok()
        .filter(|parsed| matches!(parsed.scheme(), "http" | "https"))
        .map(|_| Reference::Url(url.to_owned()))
}

/// `mediaReferenceFileName`.
fn reference_file_name(reference: &Reference) -> Option<String> {
    match reference {
        Reference::File { path, .. } => {
            let windows = windows_absolute(path) || path.starts_with("//");
            let name = if windows { path.rsplit(['\\', '/']).next() } else { path.rsplit('/').next() };
            name.filter(|n| !n.is_empty()).map(str::to_owned)
        }
        Reference::Url(url) => {
            let parsed = url::Url::parse(&super::absolute_media_url(url)).ok()?;
            let name = parsed.path().rsplit('/').next().filter(|n| !n.is_empty())?;
            Some(
                percent_decode(name).unwrap_or_else(|| name.to_owned()),
            )
        }
    }
}

/// `safeDecodeURIComponent`: the name as is when it does not decode as UTF-8.
fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let hex = text.get(index + 1..index + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// `formatFilePathForClipboard`: a Windows host's path in its own separators.
fn clipboard_path(text: &str, host_path: &str) -> String {
    if windows_absolute(host_path) { text.replace('/', "\\") } else { text.to_owned() }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Choice {
    CopyFullPath,
    CopyRelativePath,
    CopyUrl,
    OpenFile,
    Save,
}

/// A video menu's pick, dispatched once the menu has closed.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = t3, no_json)]
struct VideoMenu {
    choice: Choice,
}

thread_local! {
    /// The video the open menu acts on.
    static OPEN: RefCell<Option<(Actions, Option<Source>)>> = const { RefCell::new(None) };
}

struct Handler;
impl Global for Handler {}

/// Opens the menu at `position` for a video playing `source`.
pub fn show(actions: &Actions, source: Option<&Source>, position: Point<Pixels>, window: &mut Window, cx: &mut App) {
    if !cx.has_global::<Handler>() {
        cx.set_global(Handler);
        cx.on_action(|action: &VideoMenu, cx: &mut App| {
            if let Some((actions, source)) = OPEN.with(|open| open.borrow_mut().take()) {
                run(action.choice, &actions, source, cx);
            }
        });
    }
    let item = |label: String, choice: Choice| MenuItem::action(label, VideoMenu { choice });
    let mut items = Vec::new();
    match &actions.reference {
        Some(Reference::File { relative, .. }) => {
            items.push(item(t("Copy full path"), Choice::CopyFullPath));
            if relative.is_some() {
                items.push(item(t("Copy relative path"), Choice::CopyRelativePath));
            }
        }
        Some(Reference::Url(_)) => items.push(item(t("Copy URL"), Choice::CopyUrl)),
        None => {}
    }
    if actions.open_file.is_some() {
        items.push(item(t("Open in file viewer"), Choice::OpenFile));
    }
    let save = item(t("Save video"), Choice::Save);
    items.push(match (save, source) {
        (MenuItem::Action { name, action, os_action, checked, .. }, None) => MenuItem::Action {
            name,
            action,
            os_action,
            checked,
            disabled: true,
        },
        (save, _) => save,
    });
    OPEN.with(|open| *open.borrow_mut() = Some((actions.clone(), source.cloned())));
    NativeMenu::from(Menu::new("").items(items)).show(position, window, cx);
}

fn run(choice: Choice, actions: &Actions, source: Option<Source>, cx: &mut App) {
    let copy = |text: String, cx: &mut App| cx.write_to_clipboard(ClipboardItem::new_string(text));
    match (choice, &actions.reference) {
        (Choice::CopyFullPath, Some(Reference::File { path, .. })) => copy(clipboard_path(path, path), cx),
        (Choice::CopyRelativePath, Some(Reference::File { path, relative: Some(relative) })) => {
            copy(clipboard_path(relative, path), cx)
        }
        (Choice::CopyUrl, Some(Reference::Url(url))) => copy(url.clone(), cx),
        (Choice::OpenFile, _) => {
            if let (Some(open), Some(window)) = (actions.open_file.clone(), cx.active_window()) {
                let _ = window.update(cx, move |_, window, cx| open(window, cx));
            }
        }
        (Choice::Save, _) => {
            if let Some(source) = source {
                save(actions.file_name(), source, cx);
            }
        }
        _ => {}
    }
}

/// `downloadMedia`: the video's bytes, then where to save them.
fn save(name: String, source: Source, cx: &mut App) {
    use crate::ui::right_panel::preview::fetch;
    let stores = Stores::get(cx);
    let progress = stores.show_toast(Toast::loading(t("Preparing video download…")), cx);
    let reply = match &source {
        Source::Url(url) => fetch::web_bytes(super::absolute_media_url(url), fetch::MAX_DOWNLOAD, cx),
        Source::Asset(resource) => match serde_json::from_str(resource) {
            Ok(resource) => fetch::bytes(resource, fetch::MAX_DOWNLOAD, cx),
            Err(_) => return stores.close_toast(progress, cx),
        },
    };
    cx.spawn(async move |cx| {
        let result = reply.recv().await.unwrap_or_else(|_| Err(t("The media action failed.")));
        cx.update(|cx| match result {
            Ok(bytes) => {
                stores.close_toast(progress, cx);
                crate::ui::right_panel::preview::save_as(name, Rc::new(bytes), cx);
            }
            Err(error) => {
                let toast = Toast::error(t("Could not save video")).description(error).stacked();
                stores.toasts.update(cx, |store, cx| store.update(progress, toast, cx));
            }
        });
    })
    .detach();
}

/// `TooltipPopup variant="code"`: the path or link in the mono face, up to 480px wide.
pub fn code_tip(label: String) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    move |window, cx| {
        let label = label.clone();
        gpui_kit::component::tooltip::Tooltip::element(move |_, cx| {
            div()
                .max_w(px(464.))
                .font_family(cx.theme().mono_font_family.clone())
                .text_size(px(11.))
                .line_height(px(17.875))
                .child(label.clone())
        })
        .build(window, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::{Actions, Reference, clipboard_path, file_reference, reference_file_name, url_reference};

    #[test]
    fn file_references_know_their_workspace_path() {
        assert_eq!(
            file_reference("/repo/media/clip.mp4", Some("/repo")),
            Reference::File { path: "/repo/media/clip.mp4".into(), relative: Some("media/clip.mp4".into()) }
        );
        assert_eq!(
            file_reference("/elsewhere/clip.mp4", Some("/repo")),
            Reference::File { path: "/elsewhere/clip.mp4".into(), relative: None }
        );
        assert_eq!(
            file_reference("C:\\Repo\\Clips\\a.mp4", Some("c:\\repo")),
            Reference::File { path: "C:\\Repo\\Clips\\a.mp4".into(), relative: Some("Clips\\a.mp4".into()) }
        );
        assert_eq!(file_reference("/repo", Some("/repo")), Reference::File { path: "/repo".into(), relative: None });
    }

    #[test]
    fn urls_and_names_follow_media_reference() {
        assert_eq!(url_reference("https://x.dev/a.mp4"), Some(Reference::Url("https://x.dev/a.mp4".into())));
        assert_eq!(url_reference("//cdn.x/a.mp4"), Some(Reference::Url("//cdn.x/a.mp4".into())));
        assert_eq!(url_reference("file:///tmp/a.mp4"), None);
        assert_eq!(reference_file_name(&Reference::Url("https://x.dev/v/My%20Clip.mp4?x=1".into())).as_deref(), Some("My Clip.mp4"));
        assert_eq!(reference_file_name(&Reference::Url("https://x.dev/".into())), None);
        let file = Reference::File { path: "C:\\v\\b.webm".into(), relative: None };
        assert_eq!(reference_file_name(&file).as_deref(), Some("b.webm"));
        assert_eq!(Actions::new("", None).file_name(), "video");
        assert_eq!(Actions::new("Clip", Some(Reference::Url("https://x.dev/".into()))).file_name(), "Clip");
    }

    #[test]
    fn windows_paths_copy_with_backslashes() {
        assert_eq!(clipboard_path("C:/v/a.mp4", "C:\\v\\a.mp4"), "C:\\v\\a.mp4");
        assert_eq!(clipboard_path("v/a.mp4", "/repo/v/a.mp4"), "v/a.mp4");
    }
}
