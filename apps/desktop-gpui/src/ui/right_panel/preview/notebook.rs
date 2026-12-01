//! `NotebookPreview` and `openNotebook`: a Jupyter notebook's cells, markdown rendered, code
//! highlighted in the notebook's language, and their saved outputs. Code is never run; HTML
//! outputs draw through the document pages' sanitized subset.

use crate::i18n::t_jsx;
use crate::model::file_preview::format_size;
use crate::ui::markdown::syntax;
use crate::ui::media::store::{Source, State, Tier};
use crate::ui::widgets::Typography;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::Value;
use std::rc::Rc;

/// `openNotebook`'s limits.
const MAX_BYTES: usize = 8 * 1024 * 1024;
const MAX_CELLS: usize = 500;
const MAX_OUTPUTS: usize = 100;
const MAX_CELL_TEXT: usize = 256_000;
/// Cells shown before "Show more cells".
const PAGE: usize = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CellKind {
    Markdown,
    Code,
    Raw,
}

#[derive(Clone, Debug)]
pub enum Output {
    Text(String),
    /// A `data:` URL of a PNG, JPEG, GIF or WebP.
    Image(String),
    /// `text/html`, parsed off the UI thread.
    Html(std::sync::Arc<super::pages::Document>),
}

impl PartialEq for Output {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Output::Text(a), Output::Text(b)) | (Output::Image(a), Output::Image(b)) => a == b,
            (Output::Html(a), Output::Html(b)) => a.text() == b.text(),
            _ => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Cell {
    pub kind: CellKind,
    pub source: String,
    pub outputs: Vec<Output>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Notebook {
    pub language: String,
    pub cells: Vec<Cell>,
}

/// `notebookText`: a string or a list of strings, joined.
fn text(value: Option<&Value>) -> Result<String, &'static str> {
    let joined = match value {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(parts)) => parts.iter().filter_map(Value::as_str).collect(),
        _ => String::new(),
    };
    if joined.len() > MAX_CELL_TEXT {
        return Err("A notebook cell is too large to preview.");
    }
    Ok(joined)
}

/// `terminalOutputPlainText`: the text without its ANSI color codes.
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' && chars.peek() == Some(&'[') {
            chars.next();
            for c in chars.by_ref() {
                if ('@'..='~').contains(&c) {
                    break;
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

/// `notebookStreamText`: what carriage-return redraws leave on each line.
fn stream(text: &str) -> String {
    plain(text)
        .split('\n')
        .map(|line| line.rsplit('\r').find(|frame| !frame.is_empty()).unwrap_or(""))
        .collect::<Vec<_>>()
        .join("\n")
}

/// `openNotebook`.
pub fn parse(bytes: &[u8]) -> Result<Notebook, &'static str> {
    if bytes.len() > MAX_BYTES {
        return Err("This notebook is too large to preview.");
    }
    let notebook: Value = std::str::from_utf8(bytes)
        .ok()
        .and_then(|text| serde_json::from_str(text).ok())
        .ok_or("This notebook could not be read.")?;
    let cells = notebook
        .get("cells")
        .and_then(Value::as_array)
        .filter(|cells| notebook.get("nbformat").and_then(Value::as_u64) == Some(4) && cells.len() <= MAX_CELLS)
        .ok_or("This notebook format is not supported.")?;
    let metadata = notebook.get("metadata");
    let kernelspec = metadata.and_then(|m| m.get("kernelspec"));
    let explicit = [
        metadata.and_then(|m| m.pointer("/language_info/name")),
        kernelspec.and_then(|k| k.get("language")),
    ]
    .into_iter()
    .flatten()
    .filter_map(Value::as_str)
    .find(|value| !value.is_empty());
    let language = explicit
        .map(str::to_owned)
        .unwrap_or_else(|| {
            match kernelspec.and_then(|k| k.get("name")).and_then(Value::as_str) {
                Some(name) if name.eq_ignore_ascii_case("python3") => "python".into(),
                _ => String::new(),
            }
        })
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '#' | '-'))
        .take(40)
        .collect::<String>();
    let language = if language.is_empty() {
        "text".into()
    } else {
        language
    };
    let mut parsed = Vec::with_capacity(cells.len());
    for cell in cells {
        let kind = match cell.get("cell_type").and_then(Value::as_str) {
            Some("markdown") => CellKind::Markdown,
            Some("code") => CellKind::Code,
            _ => CellKind::Raw,
        };
        let mut outputs: Vec<Output> = Vec::new();
        let mut last_stream: Option<String> = None;
        for output in cell.get("outputs").and_then(Value::as_array).into_iter().flatten() {
            let kind = output.get("output_type").and_then(Value::as_str);
            // Consecutive stream records of one name join into one block.
            if kind == Some("stream") {
                let name = output.get("name").and_then(Value::as_str).unwrap_or("").to_owned();
                let chunk = text(output.get("text"))?;
                match (outputs.last_mut(), &last_stream) {
                    (Some(Output::Text(previous)), Some(last)) if *last == name => {
                        previous.push_str(&chunk);
                    }
                    _ => outputs.push(Output::Text(chunk)),
                }
                last_stream = Some(name);
                continue;
            }
            last_stream = None;
            let data = output.get("data");
            let image = ["image/png", "image/jpeg", "image/gif", "image/webp"]
                .into_iter()
                .find_map(|mime| {
                    let encoded = text(data.and_then(|d| d.get(mime))).ok()?;
                    let encoded: String = encoded.chars().filter(|c| !c.is_whitespace()).collect();
                    (!encoded.is_empty()).then(|| format!("data:{mime};base64,{encoded}"))
                });
            if let Some(image) = image {
                outputs.push(Output::Image(image));
                continue;
            }
            let html = text(data.and_then(|d| d.get("text/html")))?;
            if !html.trim().is_empty() {
                outputs.push(Output::Html(std::sync::Arc::new(super::pages::parse(&html))));
                continue;
            }
            // Jupyter writes an empty or control-only `text/plain` beside the Markdown it renders.
            let plain_blank = plain(&text(data.and_then(|d| d.get("text/plain")))?)
                .trim()
                .is_empty();
            let traceback = output.get("traceback").and_then(Value::as_array).map(|frames| {
                let frames: Vec<String> = frames.iter().filter_map(Value::as_str).map(plain).collect();
                let mut joined = String::new();
                for (index, frame) in frames.iter().enumerate() {
                    if index > 0 && !frames[index - 1].ends_with('\n') {
                        joined.push('\n');
                    }
                    joined.push_str(frame);
                }
                Value::String(joined)
            });
            let raw = text(
                output
                    .get("text")
                    .or_else(|| data.and_then(|d| d.get("text/plain")).filter(|_| !plain_blank))
                    .or_else(|| data.and_then(|d| d.get("text/markdown")))
                    .or(traceback.as_ref()),
            )?;
            let mut shown = plain(&raw);
            if shown.trim().is_empty() && kind == Some("error") {
                shown = [output.get("ename"), output.get("evalue")]
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(plain)
                    .filter(|part| !part.trim().is_empty())
                    .collect::<Vec<_>>()
                    .join(": ");
            }
            outputs.push(Output::Text(shown));
        }
        for output in &mut outputs {
            if let Output::Text(chunk) = output {
                *chunk = stream(chunk);
            }
        }
        outputs.retain(|output| match output {
            Output::Text(text) => !text.trim().is_empty(),
            Output::Image(_) | Output::Html(_) => true,
        });
        if outputs.len() > MAX_OUTPUTS {
            return Err("A notebook cell has too many outputs to preview.");
        }
        parsed.push(Cell {
            kind,
            source: text(cell.get("source"))?,
            outputs,
        });
    }
    Ok(Notebook {
        language,
        cells: parsed,
    })
}

/// `notebookCellFileName`'s extension, for the highlighter.
fn cell_language(kind: CellKind, language: &str) -> SharedString {
    if kind != CellKind::Code {
        return "text".into();
    }
    let lower = language.to_ascii_lowercase();
    match lower.as_str() {
        "python" | "python3" => "py".into(),
        "javascript" => "js".into(),
        "typescript" => "ts".into(),
        "c++" | "cpp" => "cpp".into(),
        "c#" => "cs".into(),
        "rust" => "rs".into(),
        "julia" => "jl".into(),
        "r" => "r".into(),
        "bash" | "sh" => "sh".into(),
        _ => lower.into(),
    }
}

pub struct NotebookPreview {
    notebook: Rc<Notebook>,
    size: u64,
    shown: usize,
    scroll: ScrollHandle,
}

impl NotebookPreview {
    pub fn new(notebook: Notebook, size: u64) -> Self {
        Self {
            notebook: Rc::new(notebook),
            size,
            shown: PAGE,
            scroll: ScrollHandle::new(),
        }
    }

    fn render_source(&self, cell: &Cell, index: usize, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let dark = theme.is_dark();
        let lang = cell_language(cell.kind, &self.notebook.language);
        let highlights = syntax::highlight(&lang, &cell.source, dark);
        let lines: Vec<(usize, usize)> = {
            let mut out = Vec::new();
            let mut start = 0;
            for (i, b) in cell.source.bytes().enumerate() {
                if b == b'\n' {
                    out.push((start, i));
                    start = i + 1;
                }
            }
            out.push((start, cell.source.len()));
            out
        };
        let digits = lines.len().to_string().len().max(2);
        let gutter = (digits as f32 * 13. * 0.6 + 17.).round();
        let rows = lines.iter().enumerate().map(|(row, (start, end))| {
            let text: SharedString = cell.source[*start..*end].trim_end_matches('\r').to_owned().into();
            let len = text.len();
            let styles: Vec<_> = highlights
                .iter()
                .filter(|(r, _)| r.end > *start && r.start < *end)
                .filter_map(|(r, style)| {
                    let s = r.start.max(*start) - start;
                    let e = (r.end.min(*end) - start).min(len);
                    (s < e).then_some((s..e, *style))
                })
                .collect();
            h_flex()
                .w_full()
                .items_start()
                .child(
                    div()
                        .w(px(gutter))
                        .flex_none()
                        .pr(px(9.))
                        .text_right()
                        .text_color(theme.muted_foreground)
                        .child((row + 1).to_string()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .pl_2()
                        .pr_3()
                        .text_color(syntax::foreground(dark))
                        .child(StyledText::new(text).with_highlights(styles)),
                )
        });
        div()
            .id(("notebook-source", index))
            .max_h(px(360.))
            .overflow_y_scroll()
            .py_2()
            .font_family(theme.mono_font_family.clone())
            .tw(13., 20.)
            .children(rows)
            .into_any_element()
    }
}

impl Render for NotebookPreview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let border = theme.border.opacity(0.6);
        let notebook = self.notebook.clone();
        let count = notebook.cells.len();
        let status = format!(
            "{} · {}{}",
            crate::i18n::t_with(
                "{count, plural, one {{formatted} cell} other {{formatted} cells}}",
                &[("count", &count.to_string()), ("formatted", &crate::model::file_preview::group_digits(count as u64))],
            ),
            notebook.language,
            if self.size > 0 {
                format!(" · {}", format_size(self.size))
            } else {
                String::new()
            }
        );
        let cells: Vec<AnyElement> = notebook
            .cells
            .iter()
            .take(self.shown)
            .enumerate()
            .map(|(index, cell)| {
                let header = match cell.kind {
                    CellKind::Code => notebook.language.clone(),
                    CellKind::Markdown => "markdown".into(),
                    CellKind::Raw => "raw".into(),
                };
                let body: Option<AnyElement> = match cell.kind {
                    CellKind::Markdown => Some(
                        div()
                            .px_4()
                            .py_3()
                            .tw_sm()
                            .child(crate::ui::markdown::markdown(
                                format!("notebook-cell:{index}"),
                                &cell.source,
                            ))
                            .into_any_element(),
                    ),
                    _ if cell.source.trim().is_empty() => None,
                    _ => Some(self.render_source(cell, index, cx)),
                };
                let outputs = cell.outputs.iter().enumerate().map(|(o, output)| {
                    let content: AnyElement = match output {
                        // A `<pre>`'s last line break draws no empty line.
                        Output::Text(text) => div()
                            .p_4()
                            .font_family(theme.mono_font_family.clone())
                            .tw_xs()
                            .child(text.strip_suffix('\n').unwrap_or(text).to_owned())
                            .into_any_element(),
                        Output::Image(url) => {
                            let state = crate::ui::media::store::image(
                                &Source::Url(url.clone()),
                                Tier::Inline,
                                window,
                                cx,
                            );
                            match state {
                                State::Ready { image, natural } => {
                                    let (w, h) = (natural.0 as f32, natural.1 as f32);
                                    let scale = (384. / h.max(1.)).min(1.);
                                    div()
                                        .p_4()
                                        .child(
                                            img(image)
                                                .max_w_full()
                                                .w(px(w * scale))
                                                .h(px(h * scale))
                                                .object_fit(ObjectFit::Contain),
                                        )
                                        .into_any_element()
                                }
                                _ => div().h(px(80.)).into_any_element(),
                            }
                        }
                        Output::Html(document) => {
                            super::pages::output(document, &super::pages::Look::new(1., cx))
                        }
                    };
                    div()
                        .id(("notebook-output", index * 1000 + o))
                        .border_t_1()
                        .border_color(border)
                        .child(content)
                });
                v_flex()
                    .min_w_0()
                    .overflow_hidden()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(border)
                    .child(
                        div()
                            .border_b_1()
                            .border_color(border)
                            .bg(theme.muted.opacity(0.3))
                            .px_3()
                            .py(px(6.))
                            .tw_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!("{header} · {}", index + 1)),
                    )
                    .children(body)
                    .children(outputs)
                    .into_any_element()
            })
            .collect();
        let remaining = count.saturating_sub(self.shown);
        v_flex()
            .size_full()
            .min_h_0()
            .child(
                div()
                    .flex_none()
                    .border_b_1()
                    .border_color(border)
                    .px_3()
                    .py_2()
                    .tw_xs()
                    .text_color(theme.muted_foreground)
                    .child(status),
            )
            .child(super::notice(t_jsx("Saved outputs only. Code is never executed."), cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("notebook-cells")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .child(
                                v_flex()
                                    .w_full()
                                    .max_w(px(896.))
                                    .mx_auto()
                                    .gap(px(20.))
                                    .px(px(20.))
                                    .py_6()
                                    .children(cells)
                                    .when(count == 0, |d| {
                                        d.child(
                                            div()
                                                .tw_sm()
                                                .text_color(theme.muted_foreground)
                                                .child(t_jsx("This notebook is empty.")),
                                        )
                                    })
                                    .when(remaining > 0, |d| {
                                        d.child(
                                            div().child(
                                                crate::ui::dialog::button(
                                                    "notebook-more",
                                                    None,
                                                    crate::i18n::t_with(
                                                        "{count, plural, one {Show more cells ({count} remaining)} other {Show more cells ({count} remaining)}}",
                                                        &[("count", &crate::i18n::number(remaining))],
                                                    ),
                                                    crate::ui::dialog::Variant::Outline,
                                                    cx,
                                                )
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.shown += PAGE;
                                                    cx.notify();
                                                })),
                                            ),
                                        )
                                    }),
                            ),
                    )
                    .child(crate::ui::widgets::scrollbar("notebook-scrollbar", &self.scroll, cx)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{CellKind, Output, parse};

    #[test]
    fn cells_and_outputs_read_like_open_notebook() {
        let notebook = parse(
            br##"{"nbformat": 4, "metadata": {"kernelspec": {"name": "python3"}},
            "cells": [
              {"cell_type": "markdown", "source": ["# Title\n", "text"]},
              {"cell_type": "code", "source": "print(1)", "outputs": [
                {"output_type": "stream", "name": "stdout", "text": ["a\n"]},
                {"output_type": "stream", "name": "stdout", "text": "b\rc\n"},
                {"output_type": "execute_result", "data": {"text/plain": "\u001b[31m42\u001b[0m"}},
                {"output_type": "display_data", "data": {"image/png": "iVBO\nRw0K"}},
                {"output_type": "error", "ename": "ValueError", "evalue": "bad", "traceback": []}
              ]}
            ]}"##,
        )
        .unwrap();
        assert_eq!(notebook.language, "python");
        assert_eq!(notebook.cells[0].kind, CellKind::Markdown);
        assert_eq!(notebook.cells[0].source, "# Title\ntext");
        let outputs = &notebook.cells[1].outputs;
        assert_eq!(outputs[0], Output::Text("a\nc\n".into()));
        assert_eq!(outputs[1], Output::Text("42".into()));
        assert_eq!(outputs[2], Output::Image("data:image/png;base64,iVBORw0K".into()));
        assert_eq!(outputs[3], Output::Text("ValueError: bad".into()));
        assert!(parse(br#"{"nbformat": 3, "cells": []}"#).is_err());
    }
}
