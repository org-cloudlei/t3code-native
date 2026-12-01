//! What a text file can also show rendered (`FilePreviewPanel`'s `renderedMode`): Markdown,
//! Mermaid, a CSV or TSV table, or an HTML page. Each mode remembers whether it shows rendered
//! under the web's storage key.

use crate::state::Stores;
use gpui_kit::App;
use gpui_kit::assets::IconName as Lucide;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rendered {
    Markdown,
    Mermaid,
    /// `filePreviewDelimiter`: `,` or a tab.
    Table(u8),
    Html,
}

fn lower(path: &str) -> String {
    path.to_ascii_lowercase()
}

/// `isMarkdownPreviewFile`.
pub fn is_markdown(path: &str) -> bool {
    let path = lower(path);
    [".md", ".mdx", ".markdown", ".mdown", ".mkd"]
        .iter()
        .any(|ext| path.ends_with(ext))
}

pub fn is_mermaid(path: &str) -> bool {
    let path = lower(path);
    path.ends_with(".mmd") || path.ends_with(".mermaid")
}

/// `filePreviewDelimiter` for a workspace file, which has no MIME type.
pub fn delimiter(path: &str) -> Option<u8> {
    let path = lower(path);
    if path.ends_with(".csv") {
        Some(b',')
    } else if path.ends_with(".tsv") {
        Some(b'\t')
    } else {
        None
    }
}

/// `isBrowserPreviewFile` less PDFs, which have their own viewer.
pub fn is_html(path: &str) -> bool {
    let path = lower(path);
    path.ends_with(".html") || path.ends_with(".htm")
}

/// `renderedMode`, in the web's order.
pub fn rendered_mode(path: &str) -> Option<Rendered> {
    if is_mermaid(path) {
        Some(Rendered::Mermaid)
    } else if is_markdown(path) {
        Some(Rendered::Markdown)
    } else if let Some(delimiter) = delimiter(path) {
        Some(Rendered::Table(delimiter))
    } else if is_html(path) {
        Some(Rendered::Html)
    } else {
        None
    }
}

impl Rendered {
    /// The `useLocalStorage` key and its default.
    fn key(self) -> (&'static str, bool) {
        match self {
            Rendered::Markdown => ("t3code.renderMarkdown", false),
            Rendered::Mermaid => ("t3code.renderMermaid", true),
            Rendered::Table(_) => ("t3code.renderTable", true),
            Rendered::Html => ("t3code.renderBrowserFile", true),
        }
    }

    pub fn preferred(self, cx: &App) -> bool {
        let (key, default) = self.key();
        Stores::get(cx)
            .prefs
            .read(cx)
            .prefs
            .client
            .get(key)
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(default)
    }

    pub fn set_preferred(self, rendered: bool, cx: &mut App) {
        let (key, _) = self.key();
        let stores = Stores::get(cx);
        stores.prefs.update(cx, |prefs, cx| {
            prefs.update(|p| {
                p.client.insert(key.into(), rendered.into());
            }, cx)
        });
    }

    /// `renderedToggleLabel`.
    pub fn toggle_label(self, rendered: bool) -> &'static str {
        match (self, rendered) {
            (Rendered::Mermaid, true) => "Show Mermaid source",
            (Rendered::Mermaid, false) => "Show rendered diagram",
            (Rendered::Markdown, true) => "Show markdown source",
            (Rendered::Markdown, false) => "Show rendered markdown",
            (Rendered::Table(_), true) => "Show source",
            (Rendered::Table(_), false) => "Show table",
            (Rendered::Html, true) => "Show HTML source",
            (Rendered::Html, false) => "Show rendered page",
        }
    }

    pub fn toggle_icon(self, rendered: bool) -> Lucide {
        match (self, rendered) {
            (_, true) => Lucide::CodeXml,
            (Rendered::Table(_), false) => Lucide::Table2,
            (_, false) => Lucide::Eye,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Rendered, delimiter, rendered_mode};

    #[test]
    fn modes_follow_the_web_order() {
        assert_eq!(rendered_mode("docs/README.md"), Some(Rendered::Markdown));
        assert_eq!(rendered_mode("a.MDX"), Some(Rendered::Markdown));
        assert_eq!(rendered_mode("flow.mmd"), Some(Rendered::Mermaid));
        assert_eq!(rendered_mode("data.CSV"), Some(Rendered::Table(b',')));
        assert_eq!(rendered_mode("data.tsv"), Some(Rendered::Table(b'\t')));
        assert_eq!(rendered_mode("site/index.htm"), Some(Rendered::Html));
        assert_eq!(rendered_mode("main.rs"), None);
        assert_eq!(delimiter("notes.txt"), None);
        assert_eq!(Rendered::Table(b',').toggle_label(false), "Show table");
        assert_eq!(Rendered::Html.toggle_label(true), "Show HTML source");
    }
}
