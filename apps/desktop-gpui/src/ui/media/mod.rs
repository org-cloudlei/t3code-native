//! Media in the timeline: pictures in markdown and in sent messages (`chat/ChatMarkdownMedia.tsx`,
//! `media/AttachmentImage.tsx`), the image viewer they open (`chat/ExpandedImageDialog.tsx`) and
//! agent-rendered HTML pages (`chat/HtmlRenderFrame.tsx`).
//!
//! GPUI has no video element, so videos show their frame with "Open original" (or "Open in
//! browser") instead of playing in place; audio plays in place through rodio (`audio_chip`).

pub mod attachments;
pub mod audio_chip;
pub mod html_render;
pub mod store;
pub mod viewer;

use crate::ui::markdown::DiagramLayout;
use gpui_kit::SharedString;
use serde_json::Value;
use std::sync::Arc;
pub use store::Source;

/// What the viewer shows for one item.
#[derive(Clone)]
pub enum Kind {
    Image(Source),
    /// A mermaid diagram (`MermaidDiagram`'s `onExpand`), drawn at the size the viewer shows it.
    Diagram(Arc<DiagramLayout>, u64),
    /// A video, which this client opens outside the app.
    Video(Option<Source>),
}

/// `ExpandedImageItem`.
#[derive(Clone)]
pub struct Item {
    pub name: SharedString,
    pub kind: Kind,
    /// `image/svg+xml` scales up past its own size.
    pub vector: bool,
    /// A SnapShot capture's `SnapShotSource`.
    pub snapshot: Option<Value>,
    /// The page the picture came from, for "Open original".
    pub original_url: Option<String>,
}

impl Item {
    pub fn image(name: impl Into<SharedString>, source: Source) -> Self {
        Self {
            name: name.into(),
            kind: Kind::Image(source),
            vector: false,
            snapshot: None,
            original_url: None,
        }
    }
}

/// `ExpandedImagePreview`.
#[derive(Clone)]
pub struct Preview {
    pub items: Vec<Item>,
    pub index: usize,
}

/// `resolveExternalWebLinkHost`: an `http(s)` URL with a host.
pub fn web_url(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|parsed| {
        matches!(parsed.scheme(), "http" | "https") && parsed.host_str().is_some()
    })
}

/// `resolveProtocolRelativeMediaUrl`: `//host/x` as `https://host/x`.
pub fn absolute_media_url(url: &str) -> String {
    match url.strip_prefix("//") {
        Some(rest) => format!("https://{rest}"),
        None => url.to_owned(),
    }
}

/// What a path or URL's extension says it plays as (`mediaKindFromPath`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKind {
    Image,
    Video,
    Audio,
}

pub fn media_kind(path: &str) -> Option<MediaKind> {
    let path = path.split(['?', '#']).next().unwrap_or(path);
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let extension = name.rsplit_once('.')?.1.to_ascii_lowercase();
    match extension.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "avif" | "bmp" | "svg" | "ico" | "heic"
        | "heif" | "tif" | "tiff" => Some(MediaKind::Image),
        "mp4" | "m4v" | "mov" | "webm" | "ogv" | "mkv" | "avi" => Some(MediaKind::Video),
        "mp3" | "wav" | "ogg" | "oga" | "m4a" | "aac" | "flac" | "opus" => Some(MediaKind::Audio),
        _ => None,
    }
}

/// `mediaMimeType` for an image path.
pub fn is_vector(path: &str) -> bool {
    path.split(['?', '#'])
        .next()
        .is_some_and(|p| p.to_ascii_lowercase().ends_with(".svg"))
}

#[cfg(test)]
mod tests {
    use super::{MediaKind, absolute_media_url, media_kind, web_url};

    #[test]
    fn media_kinds_follow_the_extension() {
        assert_eq!(media_kind("shots/a.PNG?x=1"), Some(MediaKind::Image));
        assert_eq!(media_kind("https://x.dev/clip.mp4#t=2"), Some(MediaKind::Video));
        assert_eq!(media_kind("voice.m4a"), Some(MediaKind::Audio));
        assert_eq!(media_kind("README"), None);
    }

    #[test]
    fn web_urls_need_a_host() {
        assert!(web_url("https://example.com/a.png"));
        assert!(!web_url("file:///tmp/a.png"));
        assert!(!web_url("data:image/png;base64,AA"));
        assert_eq!(absolute_media_url("//cdn.x/a.png"), "https://cdn.x/a.png");
    }
}
