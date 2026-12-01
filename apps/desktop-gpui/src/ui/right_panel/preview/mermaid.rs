//! A Mermaid file drawn (`MermaidViewer`): the chat's diagram renderer, with sources that could
//! reach for resources or configuration refused before layout. A click expands the diagram.

use crate::ui::markdown::{
    DiagramPalette, DiagramSlot, diagram_key, diagram_layout, diagram_raster, retry_diagram,
};
use crate::ui::widgets::Typography;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

/// `MermaidViewer`'s lexical refusal: config blocks, frontmatter, markup, styles, node metadata
/// and URLs, matched case-insensitively.
pub fn refused(source: &str) -> bool {
    let lower = source.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let after_space = |mut at: usize| {
        while bytes.get(at).is_some_and(|b| b.is_ascii_whitespace()) {
            at += 1;
        }
        bytes.get(at).copied()
    };
    if lower.lines().any(|line| line.trim_start().starts_with("---")) {
        return true;
    }
    for (at, &byte) in bytes.iter().enumerate() {
        let rest = &lower[at..];
        let refused = match byte {
            b'%' => rest.starts_with("%%") && after_space(at + 2) == Some(b'{'),
            b'<' => match bytes.get(at + 1) {
                Some(b'!' | b'?') => true,
                Some(b'/') => bytes.get(at + 2).is_some_and(u8::is_ascii_alphabetic),
                Some(next) => next.is_ascii_alphabetic(),
                None => false,
            },
            b'@' => after_space(at + 1) == Some(b'{') || rest.starts_with("@import"),
            b'i' => {
                let boundary = at == 0 || !(bytes[at - 1].is_ascii_alphanumeric() || bytes[at - 1] == b'_');
                boundary
                    && ["img", "image"].iter().any(|word| {
                        rest.starts_with(word) && after_space(at + word.len()) == Some(b':')
                    })
            }
            b'u' => rest.starts_with("url") && after_space(at + 3) == Some(b'('),
            b'h' | b'd' | b'b' | b'f' => ["http:", "https:", "data:", "blob:", "file:"]
                .iter()
                .any(|scheme| rest.starts_with(scheme)),
            _ => false,
        };
        if refused {
            return true;
        }
    }
    false
}

pub struct MermaidPreview {
    source: String,
    scroll: ScrollHandle,
}

impl MermaidPreview {
    pub fn new(source: String) -> Self {
        Self {
            source,
            scroll: ScrollHandle::new(),
        }
    }
}

impl Render for MermaidPreview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        if refused(&self.source) {
            return div()
                .p_6()
                .tw_xs()
                .text_color(theme.muted_foreground)
                .child(crate::i18n::t_jsx(
                    "This diagram contains resource URLs, markup, node metadata, or custom configuration. Show Mermaid source to inspect it safely.",
                ))
                .into_any_element();
        }
        let view = cx.entity_id();
        let source = self.source.clone();
        let body: AnyElement = match diagram_layout(&source, view, window, cx) {
            DiagramSlot::Pending => super::loading(cx),
            DiagramSlot::Failed(failure) => {
                let retry = source.clone();
                let accent = theme.accent;
                v_flex()
                    .child(
                        h_flex()
                            .justify_between()
                            .gap_2()
                            .child(div().tw_xs().text_color(theme.danger).child(crate::i18n::t_text(
                                "Unable to render diagram: {1}",
                                &[&failure.message.split_whitespace().collect::<Vec<_>>().join(" ")],
                                None,
                            )))
                            .when(failure.load, |d| {
                                d.child(
                                    div()
                                        .id("mermaid-file-retry")
                                        .h(px(24.))
                                        .px(px(7.))
                                        .flex()
                                        .items_center()
                                        .rounded(px(8.))
                                        .tw_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .cursor_pointer()
                                        .hover(move |s| s.bg(accent))
                                        .child(crate::i18n::t_jsx("Retry"))
                                        .on_click(move |_, _, cx| {
                                            retry_diagram(&retry, cx);
                                            cx.notify(view);
                                        }),
                                )
                            }),
                    )
                    .child(
                        div()
                            .mt_2()
                            .font_family(theme.mono_font_family.clone())
                            .tw_xs()
                            .child(source.clone()),
                    )
                    .into_any_element()
            }
            DiagramSlot::Ready(layout) => {
                let key = diagram_key(&source);
                let scale = window.scale_factor();
                let raster = diagram_raster(
                    &layout,
                    key,
                    DiagramPalette::new(cx),
                    (layout.width * scale).round() as u32,
                    (layout.height * scale).round() as u32,
                    view,
                    window,
                    cx,
                );
                let aspect = layout.width.max(1.) / layout.height.max(1.);
                let expand = layout.clone();
                div()
                    .id("mermaid-file-diagram")
                    .debug_selector(|| "Mermaid diagram".into())
                    .w_full()
                    .flex()
                    .justify_center()
                    .rounded(px(6.))
                    .cursor(CursorStyle::PointingHand)
                    .child(
                        div()
                            .w(px(layout.width))
                            .max_w_full()
                            .map(|mut d| {
                                d.style().aspect_ratio = Some(aspect);
                                d
                            })
                            .when_some(raster, |d, raster| d.child(img(raster).size_full())),
                    )
                    .on_click(move |_, window, cx| {
                        crate::ui::media::viewer::open(
                            crate::ui::media::Preview {
                                items: vec![crate::ui::media::Item {
                                    name: crate::i18n::t("Mermaid diagram").into(),
                                    kind: crate::ui::media::Kind::Diagram(expand.clone(), key),
                                    vector: true,
                                    snapshot: None,
                                    original_url: None,
                                }],
                                index: 0,
                            },
                            window,
                            cx,
                        )
                    })
                    .into_any_element()
            }
        };
        div()
            .id("mermaid-file")
            .flex_1()
            .min_h_0()
            .size_full()
            .overflow_scroll()
            .track_scroll(&self.scroll)
            .p_6()
            .child(body)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::refused;

    #[test]
    fn resource_and_config_syntax_is_refused() {
        assert!(!refused("flowchart LR\n  A --> B\n  B --> C[Done]"));
        assert!(!refused("sequenceDiagram\n  Alice->>Bob: Hi"));
        assert!(refused("%%{init: {'theme': 'dark'}}%%\nflowchart LR"));
        assert!(refused("---\ntitle: x\n---\nflowchart LR"));
        assert!(refused("flowchart LR\n A[<b>bold</b>]"));
        assert!(refused("flowchart LR\n A@{ img: 'x.png' }"));
        assert!(refused("flowchart LR\n click A \"https://example.com\""));
        assert!(refused("classDef x fill:url(#g)"));
        assert!(!refused("flowchart LR\n mimage --> B"));
        assert!(refused("flowchart LR\n A --> B\n style A IMAGE: x"));
    }
}
