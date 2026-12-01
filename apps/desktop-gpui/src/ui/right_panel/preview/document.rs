//! `WorkspaceDocumentPreview`: a document in a file tab shows inside `AttachmentFilePreview`'s
//! frame, "File › name" with its own Save, and the viewer its kind has: archives, notebooks,
//! fonts, Office, OpenDocument, rich text and EPUB files, and SQLite databases.

use super::archive::{self, ArchivePreview};
use super::font::FontPreview;
use super::notebook::{self, NotebookPreview};
use super::office::{self, OfficePreview};
use super::odf_crypto::Locked;
use super::pages::DocumentPagesView;
use super::{Target, action, failure, fetch, loading, unsupported};
use crate::model::file_preview::{Kind, Office};
use crate::ui::widgets::{Typography, lucide};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::*;
use std::rc::Rc;
use std::sync::Arc;

enum Body {
    Loading,
    Failed(String),
    Archive(Entity<ArchivePreview>),
    Notebook(Entity<NotebookPreview>),
    Font(Entity<FontPreview>),
    Office(Entity<OfficePreview>),
    Pages(Entity<super::pages::DocumentPagesView>),
    Sqlite(Entity<super::sqlite::SqlitePreview>),
    Sheets(Entity<super::odf::SheetsView>),
    Book(Entity<super::epub::EpubView>),
    /// `FilePasswordPrompt`.
    Password { incorrect: bool },
    Unsupported,
}

pub struct DocumentPreview {
    target: Target,
    kind: Kind,
    body: Body,
    /// The password the last attempt used, which the next read retries with.
    password: Option<String>,
    prompt: super::PasswordField,
    _load: Option<Task<()>>,
}

fn archive_failure(error: archive::OpenError) -> Locked {
    match error {
        archive::OpenError::Password { incorrect } => Locked::Password { incorrect },
        archive::OpenError::Message(message) => Locked::Message(message),
    }
}

impl DocumentPreview {
    /// `binary` is a file `projects.readFile` called binary, which has no viewer of its own.
    pub fn new(target: Target, kind: Kind, binary: bool, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            target,
            kind: if binary { Kind::Text } else { kind },
            body: Body::Loading,
            password: None,
            prompt: None,
            _load: None,
        };
        this.load(cx);
        this
    }

    fn unlock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(password) = super::take_password(&self.prompt, window, cx) {
            self.password = Some(password);
            self.load(cx);
        }
    }

    /// Reads the file, parses it off the UI thread and shows what `show` makes of it; a read or
    /// parse failure shows its message.
    fn parse_then<T: Send + 'static>(
        &mut self,
        limit: u64,
        parse: impl FnOnce(Vec<u8>, Option<String>) -> Result<T, Locked> + Send + 'static,
        show: impl FnOnce(T, u64, &mut Context<Self>) -> Body + 'static,
        cx: &mut Context<Self>,
    ) {
        let reply = fetch::bytes(self.target.resource(false, false), limit, cx);
        let password = self.password.clone();
        self._load = Some(cx.spawn(async move |this, cx| {
            let parsed = match reply.recv().await {
                Ok(Ok(bytes)) => {
                    let size = bytes.len() as u64;
                    let parsed = cx
                        .background_executor()
                        .spawn(async move { parse(bytes, password) })
                        .await;
                    parsed.map(|value| (value, size))
                }
                Ok(Err(error)) => {
                    let _ = this.update(cx, |this, cx| {
                        this.body = Body::Failed(error);
                        cx.notify();
                    });
                    return;
                }
                Err(_) => return,
            };
            let _ = this.update(cx, |this, cx| {
                this.body = match parsed {
                    Ok((value, size)) => show(value, size, cx),
                    Err(Locked::Message(message)) => Body::Failed(message.into()),
                    Err(Locked::Password { incorrect }) => Body::Password { incorrect },
                };
                cx.notify();
            });
        }));
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.body = Body::Loading;
        let name = self.target.name();
        match self.kind {
            Kind::Font => {
                let target = self.target.clone();
                self.body = Body::Font(cx.new(|cx| FontPreview::new(target, cx)));
            }
            Kind::Sqlite => {
                let reply = fetch::bytes(self.target.resource(false, false), archive::MAX_BYTES, cx);
                self.body = Body::Sqlite(cx.new(|cx| super::sqlite::SqlitePreview::new(reply, cx)));
            }
            Kind::Office(office @ (Office::Odt | Office::Ods | Office::Odp)) => {
                let kind = match office {
                    Office::Ods => super::odf::Kind::Sheets,
                    Office::Odp => super::odf::Kind::Slides,
                    _ => super::odf::Kind::Text,
                };
                let archive_name = format!("{name}.zip");
                self.parse_then(
                    archive::MAX_BYTES,
                    move |bytes, password| {
                        let archive = archive::Archive::open(&archive_name, bytes, None)
                            .map_err(|_| "This file is damaged or is not a valid Office document.")?;
                        let unlocked = super::odf_crypto::unlock(&archive, password.as_deref())?;
                        Ok(super::odf::open(&archive, kind, &unlocked)?)
                    },
                    move |opened, size, cx| match opened {
                        super::odf::Opened::Pages(pages) => {
                            let pages = pages.into_iter().map(|(_, page)| Arc::new(page)).collect();
                            let slides = kind == super::odf::Kind::Slides;
                            Body::Pages(cx.new(|cx| DocumentPagesView::new(pages, slides, Some(size), cx)))
                        }
                        super::odf::Opened::Sheets(sheets) => {
                            Body::Sheets(cx.new(|cx| super::odf::SheetsView::new(name, sheets, size, cx)))
                        }
                    },
                    cx,
                );
            }
            Kind::Office(Office::Epub) => self.parse_then(
                archive::MAX_BYTES,
                |bytes, password| {
                    let archive = archive::Archive::open("book.zip", bytes, password.as_deref())
                        .map_err(archive_failure)?;
                    Ok(super::epub::open(archive)?)
                },
                |book, size, cx| Body::Book(cx.new(|cx| super::epub::EpubView::new(book, size, cx))),
                cx,
            ),
            Kind::Office(Office::Rtf) => self.parse_then(
                16 * 1024 * 1024,
                |bytes, _| Ok(super::rtf::open(&bytes)?),
                |pages, size, cx| {
                    let pages = pages.into_iter().map(Arc::new).collect();
                    Body::Pages(cx.new(|cx| DocumentPagesView::new(pages, false, Some(size), cx)))
                },
                cx,
            ),
            Kind::Office(kind) if let Some(format) = office::Format::of(kind) => {
                let target = self.target.clone();
                self.body = Body::Office(cx.new(|cx| OfficePreview::new(target, format, cx)));
            }
            Kind::Archive => self.parse_then(
                archive::MAX_BYTES,
                |bytes, _| Ok(bytes),
                move |bytes, _, cx| Body::Archive(cx.new(|_| ArchivePreview::new(name, bytes))),
                cx,
            ),
            // `openNotebook` refuses past 8 MB itself; the limit only bounds the read.
            Kind::Office(Office::Ipynb) => self.parse_then(
                16 * 1024 * 1024,
                |bytes, _| Ok(notebook::parse(&bytes)?),
                |parsed, size, cx| Body::Notebook(cx.new(|_| NotebookPreview::new(parsed, size))),
                cx,
            ),
            _ => self.body = Body::Unsupported,
        }
        cx.notify();
    }
}

impl Render for DocumentPreview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let prompt = matches!(self.body, Body::Password { .. })
            .then(|| super::password_input(&mut self.prompt, Self::unlock, window, cx));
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
                            .child(crate::i18n::t_ctx("File", "label for a file opened from the workspace")),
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
            Body::Office(view) => view.clone().into_any_element(),
            Body::Pages(view) => view.clone().into_any_element(),
            Body::Sqlite(view) => view.clone().into_any_element(),
            Body::Sheets(view) => view.clone().into_any_element(),
            Body::Book(view) => view.clone().into_any_element(),
            Body::Password { incorrect } => match &prompt {
                Some(input) => super::password_prompt(
                    input,
                    *incorrect,
                    cx.listener(|this, _: &ClickEvent, window, cx| this.unlock(window, cx)),
                    cx,
                ),
                None => loading(cx),
            },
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
