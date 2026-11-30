//! `WorkspaceDocumentPreview`: a document in a file tab shows inside `AttachmentFilePreview`'s
//! frame, "File › name" with its own Save, and the viewer its kind has: archives, notebooks and
//! fonts here; spreadsheets, word processing, slides, EPUB and SQLite say they have no preview.

use super::archive::{self, ArchivePreview};
use super::font::FontPreview;
use super::notebook::{self, NotebookPreview};
use super::{Target, action, failure, fetch, loading, unsupported};
use crate::model::file_preview::{Kind, Office};
use crate::ui::widgets::{Typography, lucide};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::*;
use std::rc::Rc;

enum Body {
    Loading,
    Failed(String),
    Archive(Entity<ArchivePreview>),
    Notebook(Entity<NotebookPreview>),
    Font(Entity<FontPreview>),
    Unsupported,
}

pub struct DocumentPreview {
    target: Target,
    kind: Kind,
    body: Body,
    _load: Option<Task<()>>,
}

impl DocumentPreview {
    /// `binary` is a file `projects.readFile` called binary, which has no viewer of its own.
    pub fn new(target: Target, kind: Kind, binary: bool, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            target,
            kind: if binary { Kind::Text } else { kind },
            body: Body::Loading,
            _load: None,
        };
        this.load(cx);
        this
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.body = Body::Loading;
        match self.kind {
            Kind::Font => {
                let target = self.target.clone();
                self.body = Body::Font(cx.new(|cx| FontPreview::new(target, cx)));
            }
            Kind::Archive | Kind::Office(Office::Ipynb) => {
                let limit = if self.kind == Kind::Archive {
                    archive::MAX_BYTES
                } else {
                    // `openNotebook` refuses past 8 MB itself; this only bounds the read.
                    16 * 1024 * 1024
                };
                let reply = fetch::bytes(self.target.resource(false, false), limit, cx);
                let kind = self.kind;
                let name = self.target.name();
                self._load = Some(cx.spawn(async move |this, cx| {
                    let result = reply.recv().await;
                    let _ = this.update(cx, |this, cx| {
                        this.body = match result {
                            Ok(Ok(bytes)) if kind == Kind::Archive => {
                                Body::Archive(cx.new(|_| ArchivePreview::new(name.clone(), bytes)))
                            }
                            Ok(Ok(bytes)) => match notebook::parse(&bytes) {
                                Ok(parsed) => {
                                    let size = bytes.len() as u64;
                                    Body::Notebook(cx.new(|_| NotebookPreview::new(parsed, size)))
                                }
                                Err(message) => Body::Failed(message.into()),
                            },
                            Ok(Err(error)) => Body::Failed(error),
                            Err(_) => return,
                        };
                        cx.notify();
                    });
                }));
            }
            _ => self.body = Body::Unsupported,
        }
        cx.notify();
    }
}

impl Render for DocumentPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let name = self.target.name();
        let target = self.target.clone();
        // `FILE_SURFACE_SUBHEADER_CLASS` inline: 28px, 12px under it.
        let header = h_flex()
            .h(px(28.))
            .mb_3()
            .flex_none()
            .px_3()
            .gap_2()
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .tw_xs()
                    .child(
                        div()
                            .flex_none()
                            .px(px(2.))
                            .text_color(theme.muted_foreground)
                            .child("File"),
                    )
                    .child(
                        lucide(Lucide::ChevronRight)
                            .size(px(14.))
                            .mx_1()
                            .flex_none()
                            .text_color(theme.muted_foreground.opacity(0.6)),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .px(px(2.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.foreground)
                            .child(name.clone()),
                    ),
            )
            .child(
                action("document-save", Lucide::Download, "Save file", None, true, cx)
                    .on_click(move |_, _, cx| super::download(&target, cx)),
            );
        let body: AnyElement = match &self.body {
            Body::Loading => loading(cx),
            Body::Failed(message) => {
                let view = cx.entity().downgrade();
                failure(
                    message.clone(),
                    Some(Rc::new(move |cx: &mut App| {
                        let _ = view.update(cx, |this, cx| this.load(cx));
                    })),
                    cx,
                )
            }
            Body::Archive(view) => view.clone().into_any_element(),
            Body::Notebook(view) => view.clone().into_any_element(),
            Body::Font(view) => view.clone().into_any_element(),
            Body::Unsupported => unsupported(&name, None, cx),
        };
        v_flex()
            .size_full()
            .min_h_0()
            .overflow_hidden()
            .bg(theme.background)
            .child(header)
            .child(div().flex_1().min_h_0().flex().flex_col().child(body))
    }
}
