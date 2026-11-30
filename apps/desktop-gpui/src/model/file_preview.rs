//! What a file tab shows for a path (`FilePreviewPanel`'s `isVideo`/`isImage`/`isDocument`…
//! and `@t3tools/shared/filePreview`): media and documents read their bytes through the asset
//! routes; everything else reads as text through `projects.readFile`.

/// `officePreviewKind`'s documents, which include notebooks and EPUB.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Office {
    Docx,
    Xlsx,
    Pptx,
    Odt,
    Ods,
    Odp,
    Rtf,
    Epub,
    Ipynb,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Video,
    Audio,
    Image,
    Pdf,
    /// `binaryPreviewKind`.
    Archive,
    Sqlite,
    Font,
    Office(Office),
    Text,
}

impl Kind {
    /// `isDocument`: previewed from its bytes inside an attachment frame (`WorkspaceDocumentPreview`).
    pub fn is_document(self) -> bool {
        matches!(
            self,
            Kind::Archive | Kind::Sqlite | Kind::Font | Kind::Office(_)
        )
    }

    /// Read through `projects.readFile` (text, and the binary check of anything unknown).
    pub fn reads_text(self) -> bool {
        self == Kind::Text
    }
}

fn extension(path: &str) -> String {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    name.rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .unwrap_or_default()
}

/// The kind a workspace file tab shows, in `FilePreviewPanel`'s order.
pub fn kind(path: &str) -> Kind {
    let ext = extension(path);
    let lower = path.to_ascii_lowercase();
    match ext.as_str() {
        "avi" | "m4v" | "mkv" | "mov" | "mp4" | "ogv" | "webm" => return Kind::Video,
        "mp3" | "wav" | "ogg" | "oga" | "flac" | "aac" | "m4a" | "opus" | "aiff" | "weba" => {
            return Kind::Audio;
        }
        _ => {}
    }
    if [
        ".avif", ".bmp", ".gif", ".ico", ".heic", ".heif", ".jpeg", ".jpg", ".png", ".svg",
        ".tif", ".tiff", ".webp",
    ]
    .iter()
    .any(|e| lower.ends_with(e))
    {
        return Kind::Image;
    }
    match ext.as_str() {
        "pdf" => Kind::Pdf,
        "zip" | "jar" | "tar" | "gz" | "tgz" => Kind::Archive,
        "sqlite" | "sqlite3" | "db" => Kind::Sqlite,
        "ttf" | "otf" | "woff" | "woff2" => Kind::Font,
        "docx" => Kind::Office(Office::Docx),
        "xlsx" => Kind::Office(Office::Xlsx),
        "pptx" => Kind::Office(Office::Pptx),
        "odt" => Kind::Office(Office::Odt),
        "ods" => Kind::Office(Office::Ods),
        "odp" => Kind::Office(Office::Odp),
        "rtf" => Kind::Office(Office::Rtf),
        "epub" => Kind::Office(Office::Epub),
        "ipynb" => Kind::Office(Office::Ipynb),
        _ => Kind::Text,
    }
}

/// `formatAttachmentSize`: whole kilobytes, rounded up, or megabytes to one place.
pub fn format_size(bytes: u64) -> String {
    if bytes == 0 {
        return "0 bytes".into();
    }
    let kilobytes = bytes.div_ceil(1024).max(1);
    if kilobytes >= 1024 {
        format!("{:.1} MB", bytes as f64 / (1024. * 1024.))
    } else {
        format!("{kilobytes} KB")
    }
}

/// `Intl.NumberFormat` grouping for byte counts and row numbers.
pub fn group_digits(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{Kind, Office, format_size, group_digits, kind};

    #[test]
    fn kinds_follow_the_web_order() {
        assert_eq!(kind("clip.webm"), Kind::Video);
        assert_eq!(kind("a/b/Logo.SVG"), Kind::Image);
        assert_eq!(kind("song.mp3"), Kind::Audio);
        assert_eq!(kind("docs/spec.pdf"), Kind::Pdf);
        assert_eq!(kind("data.db"), Kind::Sqlite);
        assert_eq!(kind("dist.tgz"), Kind::Archive);
        assert_eq!(kind("fonts/Inter.woff2"), Kind::Font);
        assert_eq!(kind("nb/analysis.ipynb"), Kind::Office(Office::Ipynb));
        assert_eq!(kind("src/main.rs"), Kind::Text);
        assert_eq!(kind("Makefile"), Kind::Text);
        assert!(kind("x.xlsx").is_document());
        assert!(!kind("x.png").is_document());
    }

    #[test]
    fn sizes_read_like_the_web() {
        assert_eq!(format_size(0), "0 bytes");
        assert_eq!(format_size(512), "1 KB");
        assert_eq!(format_size(1536), "2 KB");
        assert_eq!(format_size(20 * 1024 * 1024), "20.0 MB");
        assert_eq!(group_digits(1234567), "1,234,567");
        assert_eq!(group_digits(999), "999");
    }
}
