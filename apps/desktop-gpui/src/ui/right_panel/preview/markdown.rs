//! A Markdown file rendered (`RenderedMarkdownSurface` → `ChunkedMarkdown`): the file is cut into
//! pieces of about a screen at top-level block starts, off the UI thread, and a virtualized list
//! parses and draws only the pieces in view. Link definitions and the footnotes a piece cites
//! travel with it, so references resolve across pieces.

use super::loading;
use crate::ui::markdown::{Place, markdown};
use gpui_kit::component::{ActiveTheme, v_flex};
use gpui_kit::*;
use ::markdown::mdast::Node;
use gpui_kit::prelude::FluentBuilder;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// `CHUNK_TARGET_CHARS` and `LARGE_MARKDOWN_CHUNK_MAX_CHARS`.
const CHUNK_TARGET: usize = 4 * 1024;
const LARGE_CHUNK: usize = 128 * 1024;

/// `maskMarkdownFrontmatter`: a leading YAML block blanked to spaces, its line breaks kept.
pub fn mask_frontmatter(text: &str) -> String {
    let body = text.strip_prefix('\u{feff}').unwrap_or(text);
    let bom = text.len() - body.len();
    let mut lines = body.split_inclusive(['\n']);
    let Some(first) = lines.next() else {
        return text.to_owned();
    };
    let is_fence = |line: &str, closers: &[&str]| {
        let line = line.trim_end_matches(['\n', '\r']);
        closers
            .iter()
            .any(|c| line.strip_prefix(c).is_some_and(|rest| rest.trim_matches([' ', '\t']).is_empty()))
    };
    if !first.ends_with('\n') || !is_fence(first, &["---"]) {
        return text.to_owned();
    }
    let mut end = bom + first.len();
    let mut closed = None;
    for line in lines {
        let start = end;
        end += line.len();
        if is_fence(line, &["---", "..."]) {
            closed = Some(start + line.trim_end_matches(['\n', '\r']).len());
            break;
        }
    }
    let Some(close) = closed else {
        return text.to_owned();
    };
    let mut masked = String::with_capacity(text.len());
    masked.extend(
        text[..close]
            .chars()
            .map(|c| if c == '\n' || c == '\r' { c.to_string() } else { " ".repeat(c.len_utf8()) }),
    );
    masked.push_str(&text[close..]);
    masked
}

fn footnote_references(node: &Node, out: &mut Vec<String>) {
    if let Node::FootnoteReference(reference) = node {
        out.push(reference.identifier.to_lowercase());
    }
    for child in node.children().into_iter().flatten() {
        footnote_references(child, out);
    }
}

fn opens_wrapper(html: &str) -> i32 {
    let lower = html.to_ascii_lowercase();
    let count = |needle: &str| lower.matches(needle).count() as i32;
    count("<details") + count("<table") - count("</details") - count("</table")
}

/// `splitMarkdown`: the file's pieces, each ready to render on its own, with where each starts.
pub fn split(text: &str) -> Vec<(usize, String)> {
    let text = mask_frontmatter(text);
    if text.len() <= CHUNK_TARGET {
        return vec![(0, text)];
    }
    let Ok(root) = ::markdown::to_mdast(&text, &::markdown::ParseOptions::gfm()) else {
        return vec![(0, text)];
    };
    let nodes = root.children().map(Vec::as_slice).unwrap_or_default();
    let span = |node: &Node| node.position().map(|p| (p.start.offset, p.end.offset));
    let mut definitions = String::new();
    let mut footnotes: HashMap<String, String> = HashMap::new();
    for node in nodes {
        match (node, span(node)) {
            (Node::Definition(_), Some((start, end))) => {
                definitions.push_str(&text[start..end]);
                definitions.push('\n');
            }
            (Node::FootnoteDefinition(def), Some((start, end))) => {
                footnotes
                    .entry(def.identifier.to_lowercase())
                    .or_insert_with(|| text[start..end].to_owned());
            }
            _ => {}
        }
    }
    let mut cuts = vec![0usize];
    let mut chunk_start = 0usize;
    let mut open = 0i32;
    for node in nodes {
        let Some((start, _)) = span(node) else { continue };
        let cuttable = matches!(node, Node::Heading(_) | Node::Paragraph(_));
        if cuttable && open <= 0 && start - chunk_start >= CHUNK_TARGET && text[..start].ends_with('\n') {
            cuts.push(start);
            chunk_start = start;
        }
        if let Node::Html(html) = node {
            open = (open + opens_wrapper(&html.value)).max(0);
        }
    }
    cuts.push(text.len());
    cuts.windows(2)
        .map(|window| {
            let (start, end) = (window[0], window[1]);
            let mut piece = text[start..end].trim_end_matches(['\n', '\r']).to_owned();
            if piece.len() > LARGE_CHUNK {
                return (start, piece);
            }
            let mut cited = Vec::new();
            let mut defined = HashSet::new();
            for node in nodes {
                let Some((node_start, _)) = span(node) else { continue };
                if node_start < start || node_start >= end {
                    continue;
                }
                match node {
                    Node::FootnoteDefinition(def) => {
                        defined.insert(def.identifier.to_lowercase());
                    }
                    other => footnote_references(other, &mut cited),
                }
            }
            let mut seen = HashSet::new();
            let carried: Vec<&String> = cited
                .iter()
                .filter(|id| !defined.contains(*id) && seen.insert((*id).clone()))
                .filter_map(|id| footnotes.get(id))
                .collect();
            if !definitions.is_empty() {
                piece.push_str("\n\n");
                piece.push_str(&definitions);
            }
            for footnote in carried {
                piece.push_str("\n\n");
                piece.push_str(footnote);
            }
            (start, piece)
        })
        .collect()
}

/// A task toggled: the `[ ]` marker's offset in the file, and the state it asks for.
pub type OnTask = std::rc::Rc<dyn Fn(usize, bool, &mut App)>;

enum State {
    Splitting,
    Ready(Rc<Vec<(usize, SharedString)>>),
}

pub struct MarkdownPreview {
    id: SharedString,
    place: Place,
    state: State,
    list: ListState,
    on_task: Option<OnTask>,
    _split: Task<()>,
}

impl MarkdownPreview {
    /// `place` resolves links in the workspace and pictures beside the file; `on_task` makes
    /// task checkboxes edit the file.
    pub fn new(id: String, text: SharedString, place: Place, on_task: Option<OnTask>, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            id: id.into(),
            place,
            state: State::Splitting,
            list: ListState::new(0, ListAlignment::Top, px(800.)),
            on_task,
            _split: Task::ready(()),
        };
        this.set_text(text, cx);
        this
    }

    /// New text in the same place: an edit that keeps the pieces keeps the scroll position.
    pub fn set_text(&mut self, text: SharedString, cx: &mut Context<Self>) {
        self._split = cx.spawn(async move |this, cx| {
            let pieces = cx
                .background_executor()
                .spawn(async move { split(&text) })
                .await;
            let _ = this.update(cx, |this, cx| {
                let same = matches!(&this.state, State::Ready(old) if old.len() == pieces.len());
                if same {
                    this.list.remeasure();
                } else {
                    this.list.reset(pieces.len());
                }
                let pieces = pieces.into_iter().map(|(start, piece)| (start, SharedString::from(piece))).collect();
                this.state = State::Ready(Rc::new(pieces));
                cx.notify();
            });
        });
    }
}

impl Render for MarkdownPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let State::Ready(pieces) = &self.state else {
            return loading(cx);
        };
        let pieces = pieces.clone();
        let id = self.id.clone();
        let place = self.place.clone();
        let mono = cx.theme().mono_font_family.clone();
        let count = pieces.len();
        let on_task = self.on_task.clone();
        let body = list(self.list.clone(), move |index, _, _| {
            let (start, piece) = &pieces[index];
            let start = *start;
            // `py-5` on the list, `pb-5` under each piece.
            let frame = div()
                .w_full()
                .when(index == 0, |d| d.pt_5())
                .pb_5()
                .when(index + 1 == count, |d| d.pb(px(40.)));
            let inner = div().mx_auto().w_full().max_w(px(896.)).px_6();
            if piece.len() > LARGE_CHUNK {
                return frame
                    .child(
                        inner
                            .id(("md-large-piece", index))
                            .overflow_x_scroll()
                            .font_family(mono.clone())
                            .text_size(px(12.))
                            .whitespace_nowrap()
                            .children(piece.split('\n').map(|line| div().child(line.to_owned()))),
                    )
                    .into_any_element();
            }
            let mut rendered = markdown(format!("{id}:{index}"), piece).place(place.clone());
            if let Some(on_task) = &on_task {
                let on_task = on_task.clone();
                rendered = rendered.on_task(Rc::new(move |marker, checked, _, cx| {
                    on_task(start + marker, checked, cx);
                }));
            }
            frame.child(inner.child(rendered)).into_any_element()
        })
        .flex_1()
        .min_h_0()
        .size_full();
        v_flex()
            .relative()
            .flex_1()
            .min_h_0()
            .size_full()
            .child(body)
            .child(crate::ui::widgets::scrollbar("md-scrollbar", &self.list, cx))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{mask_frontmatter, split};

    #[test]
    fn frontmatter_is_blanked_in_place() {
        let text = "---\ntitle: A\n---\n# Hi";
        let masked = mask_frontmatter(text);
        assert_eq!(masked.len(), text.len());
        assert!(masked.starts_with("   \n        \n   \n# Hi"));
        assert_eq!(mask_frontmatter("--- \nno close\n"), "--- \nno close\n");
        assert_eq!(mask_frontmatter("# x\n---\n"), "# x\n---\n");
    }

    #[test]
    fn pieces_cut_at_blocks_and_carry_their_references() {
        let mut text = String::from("See [docs][d] and a note[^n].\n\n");
        for index in 0..300 {
            text.push_str(&format!("Paragraph {index} with some words in it.\n\n"));
        }
        text.push_str("```\nfenced\n\n\ncode\n```\n\n[d]: https://example.com\n\n[^n]: The note.\n");
        let pieces: Vec<String> = split(&text).into_iter().map(|(_, piece)| piece).collect();
        assert!(pieces.len() > 2, "{}", pieces.len());
        assert!(pieces[0].contains("[d]: https://example.com"));
        assert!(pieces[0].contains("[^n]: The note."));
        assert!(pieces[1].starts_with("Paragraph"));
        assert!(pieces.iter().filter(|p| p.contains("```\nfenced\n\n\ncode\n```")).count() == 1);
        assert_eq!(split("# Small\n\ntext"), vec![(0, "# Small\n\ntext".to_owned())]);
        let starts: Vec<usize> = split(&text).into_iter().map(|(start, _)| start).collect();
        assert!(text[starts[1]..].starts_with("Paragraph"));
    }

}
