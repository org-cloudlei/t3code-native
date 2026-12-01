//! The composer's attachments: `ComposerAttachButton`, `ComposerAttachmentMediaRow` and
//! `ComposerAttachmentFileList` (`ComposerAttachmentStrip.tsx`), taken in as
//! `useComposerAttachmentIntake.ts` does and uploaded as `lib/attachmentUploadQueue.ts` does:
//! `attachments.createUploadUrl`, then the bytes POSTed to the signed URL.

use super::ComposerView;
use crate::commands;
use crate::i18n::{t, t_with};
use crate::theme;
use crate::ui::file_icon::file_icon;
use crate::i18n::t_jsx_ctx;
use crate::ui::popup;
use crate::ui::widgets::{Typography, control, icon_button, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// `PROVIDER_SEND_TURN_MAX_ATTACHMENTS`.
const MAX_ATTACHMENTS: usize = 100;
/// `PROVIDER_SEND_TURN_MAX_IMAGE_BYTES`.
const MAX_IMAGE_BYTES: u64 = 10 * 1024 * 1024;
/// `PROVIDER_SEND_TURN_MAX_FILE_BYTES`.
const MAX_FILE_BYTES: u64 = 50 * 1024 * 1024;
/// Twice the 64px tile, so thumbnails stay sharp at 2x without keeping the full image.
const THUMBNAIL_PX: u32 = 128;
const MB: u64 = 1024 * 1024;

#[derive(Clone)]
pub(super) enum Source {
    Path(PathBuf),
    Bytes(Arc<[u8]>),
}

pub(super) enum Upload {
    /// `slow` once it has taken 150ms, when the web starts showing progress.
    Pending {
        slow: bool,
    },
    Ready(String),
    Failed(String),
}

pub(super) struct Attachment {
    pub(super) id: u64,
    pub(super) image: bool,
    pub(super) name: String,
    pub(super) mime_type: String,
    pub(super) size: u64,
    pub(super) thumbnail: Option<Arc<RenderImage>>,
    pub(super) source: Source,
    pub(super) upload: Upload,
    /// A SnapShot capture's id and `SnapShotSource`.
    pub(super) snapshot: Option<(String, Value)>,
}

/// An attachment as the stash keeps it: its name, and its path or its bytes.
pub(super) type Stashed = (String, Option<PathBuf>, Option<Arc<[u8]>>);

/// What a send finds in the draft's attachments.
pub(super) enum Outgoing {
    Ready(Vec<Value>),
    Uploading,
    Failed(String),
}

/// `classifyComposerAttachmentFile` by name: whether it goes to the provider as an image, and its
/// MIME type (`composerFileAttachmentMimeType`, which the browser reads from the extension).
pub(super) fn classify(name: &str) -> (bool, &'static str) {
    let extension = name
        .rfind('.')
        .filter(|&dot| dot > 0)
        .map(|dot| name[dot + 1..].to_ascii_lowercase())
        .unwrap_or_default();
    let image = |mime| (true, mime);
    let file = |mime| (false, mime);
    match extension.as_str() {
        "png" => image("image/png"),
        "jpg" | "jpeg" => image("image/jpeg"),
        "gif" => image("image/gif"),
        "webp" => image("image/webp"),
        "svg" => file("image/svg+xml"),
        "dng" => file("image/x-adobe-dng"),
        "heic" => file("image/heic"),
        "heif" => file("image/heif"),
        "bmp" => file("image/bmp"),
        "tif" | "tiff" => file("image/tiff"),
        "avi" => file("video/x-msvideo"),
        "m4v" | "mp4" => file("video/mp4"),
        "mkv" => file("video/x-matroska"),
        "mov" => file("video/quicktime"),
        "ogv" => file("video/ogg"),
        "webm" => file("video/webm"),
        "mp3" => file("audio/mpeg"),
        "wav" => file("audio/wav"),
        "pdf" => file("application/pdf"),
        "txt" | "log" => file("text/plain"),
        "md" | "markdown" => file("text/markdown"),
        "csv" => file("text/csv"),
        "tsv" => file("text/tab-separated-values"),
        "html" | "htm" => file("text/html"),
        "css" => file("text/css"),
        "js" | "mjs" | "cjs" => file("text/javascript"),
        "json" => file("application/json"),
        "xml" => file("application/xml"),
        "zip" => file("application/zip"),
        "gz" => file("application/gzip"),
        "tar" => file("application/x-tar"),
        "rtf" => file("application/rtf"),
        "epub" => file("application/epub+zip"),
        "doc" => file("application/msword"),
        "docx" => file("application/vnd.openxmlformats-officedocument.wordprocessingml.document"),
        "xls" => file("application/vnd.ms-excel"),
        "xlsx" => file("application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"),
        "ppt" => file("application/vnd.ms-powerpoint"),
        "pptx" => file("application/vnd.openxmlformats-officedocument.presentationml.presentation"),
        "odt" => file("application/vnd.oasis.opendocument.text"),
        "ods" => file("application/vnd.oasis.opendocument.spreadsheet"),
        "odp" => file("application/vnd.oasis.opendocument.presentation"),
        _ => file("application/octet-stream"),
    }
}

/// `formatAttachmentSize`.
pub(super) fn format_size(bytes: u64) -> String {
    if bytes == 0 {
        return t("0 bytes");
    }
    let kilobytes = bytes.div_ceil(1024).max(1);
    if kilobytes >= 1024 {
        t_with("{size} MB", &[("size", &format!("{:.1}", bytes as f64 / MB as f64))])
    } else {
        t_with("{size} KB", &[("size", &crate::i18n::number(kilobytes))])
    }
}

/// `fileAttachmentTooLargeMessage`.
pub(super) fn too_large(name: &str, limit: u64) -> String {
    let n = crate::i18n::number;
    let size = if limit >= MB && limit.is_multiple_of(MB) {
        t_with("{count} MB", &[("count", &n(limit / MB))])
    } else if limit >= 1024 && limit.is_multiple_of(1024) {
        t_with("{count} KB", &[("count", &n(limit / 1024))])
    } else {
        t_with("{count, plural, one {{count} byte} other {{count} bytes}}", &[("count", &n(limit))])
    };
    t_with("''{name}'' exceeds the {size} attachment limit.", &[("name", name), ("size", &size)])
}

/// A thumbnail cropped to fill the tile, in the BGRA GPUI paints.
pub(super) fn thumbnail_sized(bytes: &[u8], (width, height): (u32, u32)) -> Option<Arc<RenderImage>> {
    use image::ImageDecoder;
    let mut decoder = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?
        .into_decoder()
        .ok()?;
    let orientation = decoder.orientation().ok()?;
    let mut decoded = image::DynamicImage::from_decoder(decoder).ok()?;
    decoded.apply_orientation(orientation);
    let mut pixels = decoded
        .resize_to_fill(width, height, image::imageops::FilterType::Triangle)
        .into_rgba8();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Some(Arc::new(RenderImage::new([image::Frame::new(pixels)])))
}

fn file_name(path: &std::path::Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "file".into())
}

impl ComposerView {
    pub(super) fn route_attachments(&self) -> &[Attachment] {
        self.attachments
            .get(&self.route_key)
            .map_or(&[], Vec::as_slice)
    }

    fn attachment_mut(&mut self, id: u64) -> Option<&mut Attachment> {
        self.attachments
            .values_mut()
            .flat_map(|list| list.iter_mut())
            .find(|a| a.id == id)
    }

    /// `fileAttachmentStagingLimit`: the cap until the server says, then the one it advertises.
    pub(super) fn file_limit(&self, cx: &App) -> Option<u64> {
        let raw = &self.stores.view_config(cx).read(cx).config.raw;
        if raw.is_null() {
            return Some(MAX_FILE_BYTES);
        }
        raw.pointer("/environment/capabilities/fileAttachments/maxUploadBytes")
            .and_then(Value::as_u64)
            .map(|bytes| bytes.min(MAX_FILE_BYTES))
    }

    /// Dropped, pasted or picked paths: folders become links in the prompt, files attach.
    pub fn attach_paths(
        &mut self,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut files = Vec::new();
        for path in paths {
            match std::fs::metadata(&path) {
                Ok(meta) if meta.is_dir() => {
                    let link = commands::file_link(&path.to_string_lossy());
                    self.insert_at_end(&format!("{link} "), window, cx);
                }
                Ok(meta) => files.push((file_name(&path), meta.len(), Source::Path(path))),
                Err(_) => self.stores.notify_error(
                    t_with("''{name}'' is empty or could not be read.", &[("name", &file_name(&path))]),
                    cx,
                ),
            }
        }
        self.intake(files, window, cx);
        self.focus(window, cx);
    }

    /// An image made in the app, such as a preview annotation's screenshot.
    pub(super) fn attach_bytes(&mut self, name: String, bytes: Vec<u8>, window: &mut Window, cx: &mut Context<Self>) {
        let bytes: Arc<[u8]> = Arc::from(bytes);
        self.intake(vec![(name, bytes.len() as u64, Source::Bytes(bytes))], window, cx);
    }

    /// A pasted image, named as a browser names one (`image.png`).
    fn attach_image(&mut self, image: &Image, window: &mut Window, cx: &mut Context<Self>) {
        let name = format!("image.{}", image.format.extension());
        let bytes: Arc<[u8]> = Arc::from(image.bytes.as_slice());
        self.intake(
            vec![(name, bytes.len() as u64, Source::Bytes(bytes))],
            window,
            cx,
        );
    }

    /// `Textarea::on_paste`: copied files and lone images attach, text pastes as text. The input
    /// is mid-paste, so the attaching waits for it.
    pub(super) fn paste(
        &mut self,
        item: &ClipboardItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let mut paths = Vec::new();
        let mut images = Vec::new();
        let mut text = false;
        for entry in item.entries() {
            match entry {
                ClipboardEntry::ExternalPaths(external) => {
                    paths.extend(external.paths().iter().cloned())
                }
                ClipboardEntry::Image(image) => images.push(image.clone()),
                ClipboardEntry::String(string) => text |= !string.text().trim().is_empty(),
            }
        }
        if paths.is_empty() && (images.is_empty() || text) {
            // Pasted references land as chips (`importPastedComposerText`).
            if let Some(pasted) = item.text() {
                self.remember(&pasted);
            }
            return false;
        }
        let view = cx.entity().downgrade();
        window.defer(cx, move |window, cx| {
            let _ = view.update(cx, |this, cx| {
                for image in &images {
                    this.attach_image(image, window, cx);
                }
                if !paths.is_empty() {
                    this.attach_paths(paths, window, cx);
                }
            });
        });
        true
    }

    /// Validates and stages files (`addComposerAttachments`), then starts their uploads.
    fn intake(
        &mut self,
        files: Vec<(String, u64, Source)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if files.is_empty() {
            return;
        }
        let limit = self.file_limit(cx);
        let mut error = None;
        let mut added = Vec::new();
        let list = self.attachments.entry(self.route_key.clone()).or_default();
        for (name, size, source) in files {
            let (image, mime_type) = classify(&name);
            // `composerImageDedupKey`: a repeat by name, type and size, and bytes when in hand.
            if list.iter().any(|a| {
                a.name == name
                    && a.size == size
                    && a.mime_type == mime_type
                    && match (&a.source, &source) {
                        (Source::Bytes(held), Source::Bytes(new)) => held == new,
                        _ => true,
                    }
            }) {
                continue;
            }
            let rejection = if list.len() >= MAX_ATTACHMENTS {
                Some(t_with(
                    "You can attach up to {max} files per message.",
                    &[("max", &crate::i18n::number(MAX_ATTACHMENTS))],
                ))
            } else if size == 0 {
                Some(t_with("''{name}'' is empty or could not be read.", &[("name", &name)]))
            } else if image && size > MAX_IMAGE_BYTES {
                Some(too_large(&name, MAX_IMAGE_BYTES))
            } else if !image {
                match limit {
                    None => Some(t("This server does not support file attachments.")),
                    Some(limit) if size > limit => Some(too_large(&name, limit)),
                    Some(_) => None,
                }
            } else {
                None
            };
            if let Some(rejection) = rejection {
                error = Some(rejection);
                continue;
            }
            self.next_attachment += 1;
            let id = self.next_attachment;
            list.push(Attachment {
                id,
                image,
                name,
                mime_type: mime_type.to_owned(),
                size,
                thumbnail: None,
                source,
                upload: Upload::Pending { slow: false },
                snapshot: None,
            });
            added.push(id);
        }
        if let Some(error) = error {
            self.stores.notify_error(error, cx);
        }
        for id in added {
            self.start_upload(id, window, cx);
        }
        cx.notify();
    }

    pub(super) fn start_upload(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(attachment) = self.attachment_mut(id) else {
            return;
        };
        attachment.upload = Upload::Pending { slow: false };
        let file = !attachment.image;
        let wants_thumbnail = attachment.image && attachment.thumbnail.is_none();
        let thumbnail_size = if attachment.snapshot.is_some() {
            super::snapshot::TILE_THUMBNAIL
        } else {
            (THUMBNAIL_PX, THUMBNAIL_PX)
        };
        let name = attachment.name.clone();
        let mime_type = attachment.mime_type.clone();
        let source = attachment.source.clone();
        let client = self.stores.client.clone();
        let task = cx.spawn_in(window, async move |this, cx| {
            let read = cx
                .background_executor()
                .spawn(async move {
                    let bytes = match source {
                        Source::Path(path) => std::fs::read(path).ok()?,
                        Source::Bytes(bytes) => bytes.to_vec(),
                    };
                    let thumbnail = wants_thumbnail.then(|| thumbnail_sized(&bytes, thumbnail_size)).flatten();
                    Some((bytes, thumbnail))
                })
                .await;
            let Some((bytes, thumbnail)) = read else {
                let _ = this.update_in(cx, |this, window, cx| {
                    this.finish_upload(
                        id,
                        Err(t_with("''{name}'' is empty or could not be read.", &[("name", &name)])),
                        window,
                        cx,
                    )
                });
                return;
            };
            let size = bytes.len() as u64;
            if thumbnail.is_some() {
                let _ = this.update(cx, |this, cx| {
                    if let Some(attachment) = this.attachment_mut(id) {
                        attachment.thumbnail = thumbnail;
                        cx.notify();
                    }
                });
            }
            let minted = client
                .call_with_reply(
                    "attachments.createUploadUrl",
                    commands::attachment_upload(file, &name, &mime_type, size),
                )
                .recv()
                .await;
            let slot = match minted {
                Ok(Ok(value)) => value
                    .get("attachmentId")
                    .and_then(Value::as_str)
                    .zip(value.get("relativeUrl").and_then(Value::as_str))
                    .map(|(id, url)| (id.to_owned(), url.to_owned()))
                    .ok_or_else(|| t("Upload could not start")),
                Ok(Err(_)) => Err(t("Upload could not start")),
                Err(_) => Err(t("Not connected")),
            };
            let result = match slot {
                Ok((attachment_id, url)) => {
                    match client.upload(url, mime_type, bytes).recv().await {
                        Ok(Ok(_)) => Ok((attachment_id, size)),
                        failed => {
                            client
                                .call("attachments.delete", json!({"attachmentId": attachment_id}));
                            Err(match failed {
                                Ok(Err(reason)) => reason,
                                _ => t("Not connected"),
                            })
                        }
                    }
                }
                Err(reason) => Err(reason),
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.finish_upload(id, result, window, cx)
            });
        });
        self.uploads.insert(id, task);
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(150))
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(Attachment {
                    upload: Upload::Pending { slow },
                    ..
                }) = this.attachment_mut(id)
                {
                    *slow = true;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn finish_upload(
        &mut self,
        id: u64,
        result: Result<(String, u64), String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.uploads.remove(&id);
        let Some(attachment) = self.attachment_mut(id) else {
            if let Ok((attachment_id, _)) = result {
                self.stores
                    .client
                    .call("attachments.delete", json!({"attachmentId": attachment_id}));
            }
            return;
        };
        attachment.upload = match result {
            Ok((attachment_id, size)) => {
                attachment.size = size;
                Upload::Ready(attachment_id)
            }
            Err(reason) => Upload::Failed(reason),
        };
        self.resume_held_send(window, cx);
        cx.notify();
    }

    pub(super) fn remove_attachment(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.uploads.remove(&id);
        for list in self.attachments.values_mut() {
            if let Some(index) = list.iter().position(|a| a.id == id) {
                let attachment = list.remove(index);
                if let Upload::Ready(attachment_id) = &attachment.upload {
                    self.stores
                        .client
                        .call("attachments.delete", json!({"attachmentId": attachment_id}));
                }
                if let Some(image) = attachment.thumbnail {
                    cx.drop_image(image, Some(window));
                }
                if let Some(icon) = self.snapshot_icons.remove(&id) {
                    cx.drop_image(icon, Some(window));
                }
                break;
            }
        }
        cx.notify();
    }

    /// The uploaded records a send references (`prepareTurnAttachments`).
    /// The draft's attachments as the stash keeps them: a file by its path, an image by its bytes.
    pub(super) fn stashable_attachments(&self) -> Vec<Stashed> {
        self.route_attachments()
            .iter()
            .map(|a| match &a.source {
                Source::Path(path) => (a.name.clone(), Some(path.clone()), None),
                Source::Bytes(bytes) => (a.name.clone(), None, Some(bytes.clone())),
            })
            .collect()
    }

    /// Attaches what a stashed prompt kept, uploading it again.
    pub(super) fn restore_stashed(
        &mut self,
        files: Vec<Stashed>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let files = files
            .into_iter()
            .filter_map(|(name, path, bytes)| match (path, bytes) {
                (_, Some(bytes)) => Some((name, bytes.len() as u64, Source::Bytes(bytes))),
                (Some(path), None) => {
                    let size = std::fs::metadata(&path).ok()?.len();
                    Some((name, size, Source::Path(path)))
                }
                (None, None) => None,
            })
            .collect();
        self.intake(files, window, cx);
    }

    pub(super) fn outgoing_attachments(&self) -> Outgoing {
        let mut records = Vec::new();
        for attachment in self.route_attachments() {
            match &attachment.upload {
                Upload::Ready(attachment_id) => {
                    let mut record = commands::uploaded_attachment(
                        !attachment.image,
                        attachment_id,
                        &attachment.name,
                        &attachment.mime_type,
                        attachment.size,
                    );
                    if let Some((_, source)) = &attachment.snapshot {
                        record["source"] = source.clone();
                    }
                    records.push(record);
                }
                Upload::Pending { .. } => return Outgoing::Uploading,
                Upload::Failed(_) => {
                    return Outgoing::Failed(t_with(
                        "Attachment ''{name}'' failed to upload.",
                        &[("name", &attachment.name)],
                    ));
                }
            }
        }
        Outgoing::Ready(records)
    }

    /// Takes the draft's attachments once a send carries them.
    pub(super) fn take_attachments(
        &mut self,
        window: &mut Window,
        cx: &mut App,
    ) -> Vec<Attachment> {
        let taken = self.attachments.remove(&self.route_key).unwrap_or_default();
        for attachment in &taken {
            if let Some(image) = attachment.thumbnail.clone() {
                cx.drop_image(image, Some(window));
            }
        }
        taken
    }

    /// Gives attachments back to a draft whose send failed.
    pub(super) fn restore_attachments(&mut self, key: String, attachments: Vec<Attachment>) {
        let list = self.attachments.entry(key).or_default();
        let mut restored = attachments;
        restored.append(list);
        *list = restored;
    }

    /// A send held for uploads goes out once the last one lands (`useSubmitAfterPreparingImages`).
    fn resume_held_send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((key, secondary)) = self.send_held.clone() else {
            return;
        };
        if key != self.route_key {
            self.send_held = None;
            return;
        }
        match self.outgoing_attachments() {
            Outgoing::Uploading => {}
            Outgoing::Ready(_) => {
                self.send_held = None;
                self.submit(secondary, window, cx);
            }
            Outgoing::Failed(error) => {
                self.send_held = None;
                self.stores.notify_error(error, cx);
            }
        }
    }

    fn pick_attachments(&mut self, folder: bool, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: !folder,
            directories: folder,
            multiple: !folder,
            prompt: Some(
                if folder { "Attach folder".into() } else { t("Attach files").into() },
            ),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| this.attach_paths(paths, window, cx));
        })
        .detach();
    }

    /// `ComposerAttachButton` as the desktop app shows it: a Files / Folder menu.
    pub(super) fn render_attach_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.entity().downgrade();
        let button = control("attach", cx)
            .size(px(28.))
            .px_0()
            .justify_center()
            .child(
                lucide(Lucide::Paperclip)
                    .size(px(16.))
                    .mt(px(1.))
                    .text_color(cx.theme().muted_foreground),
            );
        Popover::new("attach-menu")
            .appearance(false)
            .anchor(Anchor::BottomLeft)
            .trigger(popup::trigger(button).tooltip(t("Attach files or a folder")))
            .content(move |_, _, cx| {
                let popover = cx.entity();
                let entry = |id: &'static str, icon: Lucide, label: String, folder: bool| {
                    let view = view.clone();
                    let popover = popover.clone();
                    popup::item(id, cx)
                        .child(
                            lucide(icon)
                                .size(px(16.))
                                .text_color(cx.theme().muted_foreground),
                        )
                        .child(label)
                        .on_click(move |_, window, cx| {
                            popover.update(cx, |p, cx| p.dismiss(window, cx));
                            let _ = view
                                .update(cx, |this, cx| this.pick_attachments(folder, window, cx));
                        })
                };
                popup::menu(cx)
                    .child(entry(
                        "attach-files",
                        Lucide::File,
                        t_jsx_ctx("Files…", "attach menu item, opens a file picker"),
                        false,
                    ))
                    .child(entry(
                        "attach-folder",
                        Lucide::Folder,
                        t_jsx_ctx("Folder…", "attach menu item, opens a folder picker"),
                        true,
                    ))
            })
            .into_any_element()
    }

    /// The media row and file list above the prompt.
    pub(super) fn render_attachments(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let attachments = self.route_attachments();
        if attachments.is_empty() && !super::snapshot::has_pending(self, cx) {
            return None;
        }
        let snapshots = super::snapshot::row_scrolls(self, cx);
        let mut images: Vec<AnyElement> = attachments
            .iter()
            .filter(|a| a.image)
            .map(|a| match &a.snapshot {
                Some(_) => self.render_snapshot_tile(a, cx),
                None => self.render_tile(a, cx),
            })
            .collect();
        images.extend(self.render_snapshot_placeholders(cx));
        let files: Vec<AnyElement> = attachments
            .iter()
            .filter(|a| !a.image)
            .map(|a| self.render_file_row(a, cx))
            .collect();
        Some(
            v_flex()
                // The editor keeps a 4px inset the strip does not.
                .mx_1()
                .when(!images.is_empty(), |v| {
                    v.child(super::snapshot::media_row(snapshots, images))
                })
                .when(!files.is_empty(), |v| {
                    v.child(v_flex().mb_3().gap_1().children(files))
                })
                .into_any_element(),
        )
    }

    pub(super) fn retry_button(
        &self,
        attachment: &Attachment,
        reason: &str,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = attachment.id;
        let label = format!("{}: {reason}", t_with("Retry upload for {name}", &[("name", &attachment.name)]));
        div()
            .id(("attachment-retry", id))
            .size(px(24.))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .rounded(px(8.))
            .cursor_pointer()
            .tooltip(tip(label))
            .child(lucide(Lucide::RefreshCw).size(px(14.)))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.start_upload(id, window, cx);
                cx.notify();
            }))
    }

    /// A 64px image tile with its remove button (`media-close`), upload status and retry.
    fn render_tile(&self, attachment: &Attachment, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let extra = theme::extra(cx);
        let id = attachment.id;
        let slow = matches!(attachment.upload, Upload::Pending { slow: true });
        let failed = match &attachment.upload {
            Upload::Failed(reason) => Some(reason.clone()),
            _ => None,
        };
        div()
            .id(("attachment", id))
            .relative()
            .size(px(64.))
            .flex_none()
            .overflow_hidden()
            .rounded(px(8.))
            .border_1()
            .border_color(theme.border.opacity(0.8))
            .bg(theme.background)
            .child(match attachment.thumbnail.clone() {
                Some(thumbnail) => img(thumbnail)
                    .size_full()
                    .object_fit(ObjectFit::Cover)
                    .into_any_element(),
                None => div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        lucide(Lucide::Image)
                            .size(px(16.))
                            .text_color(extra.secondary_label),
                    )
                    .into_any_element(),
            })
            .when(slow, |tile| {
                tile.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .px_1()
                        .bg(theme.background.opacity(0.85))
                        .text_center()
                        .tw(10., 14.)
                        .text_color(theme.foreground)
                        .child("Uploading"),
                )
            })
            .when_some(failed, |tile, reason| {
                let hover = black().opacity(0.9);
                tile.child(
                    self.retry_button(attachment, &reason, cx)
                        .absolute()
                        .left_1()
                        .bottom_1()
                        .bg(black().opacity(0.7))
                        .text_color(white().opacity(0.65))
                        .hover(move |b| b.bg(hover)),
                )
            })
            .child(
                div()
                    .id(("attachment-remove", id))
                    .absolute()
                    .top_1()
                    .right_1()
                    .size(px(24.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(8.))
                    .bg(black().opacity(0.65))
                    .border_1()
                    .border_color(white().opacity(0.2))
                    .shadow_xs()
                    .cursor_pointer()
                    .hover(|b| b.bg(black().opacity(0.8)))
                    .tooltip(tip(t_with("Remove {name}", &[("name", &attachment.name)])))
                    .child(lucide(Lucide::X).size(px(14.)).text_color(white()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.remove_attachment(id, window, cx)
                    })),
            )
            .into_any_element()
    }

    /// A file row: its type icon, name, size or status, retry and remove.
    fn render_file_row(&self, attachment: &Attachment, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let extra = theme::extra(cx);
        let id = attachment.id;
        let status = match attachment.upload {
            Upload::Pending { slow: true } => "Uploading".to_owned(),
            _ => format_size(attachment.size),
        };
        let failed = match &attachment.upload {
            Upload::Failed(reason) => Some(reason.clone()),
            _ => None,
        };
        let accent = theme.accent;
        h_flex()
            .min_w_0()
            .gap_2()
            .py_1()
            .tw_sm()
            .text_color(theme.foreground)
            .child(file_icon(&attachment.name, false, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(attachment.name.clone()),
            )
            .child(
                div()
                    .flex_none()
                    .tw_xs()
                    .text_color(extra.secondary_label)
                    .child(status),
            )
            .when_some(failed, |row, reason| {
                row.child(
                    self.retry_button(attachment, &reason, cx)
                        .text_color(extra.icon_muted)
                        .hover(move |b| b.bg(accent)),
                )
            })
            .child(
                icon_button(("attachment-remove", id), Lucide::X, 24., 14., cx)
                    .tooltip(tip(t_with("Remove {name}", &[("name", &attachment.name)])))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.remove_attachment(id, window, cx)
                    })),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_FILE_BYTES, MB, classify, format_size, too_large};

    #[test]
    fn classifies_like_the_browser() {
        assert_eq!(classify("shot.PNG"), (true, "image/png"));
        assert_eq!(classify("photo.jpeg"), (true, "image/jpeg"));
        assert_eq!(classify("logo.svg"), (false, "image/svg+xml"));
        assert_eq!(classify("notes.pdf"), (false, "application/pdf"));
        assert_eq!(classify("Makefile"), (false, "application/octet-stream"));
        assert_eq!(classify(".png"), (false, "application/octet-stream"));
    }

    #[test]
    fn sizes_and_limits_read_like_the_web() {
        assert_eq!(format_size(0), "0 bytes");
        assert_eq!(format_size(1), "1 KB");
        assert_eq!(format_size(1024 * 1023 + 512), "1.0 MB");
        assert_eq!(format_size(5 * MB + MB / 2), "5.5 MB");
        assert_eq!(
            too_large("big.zip", MAX_FILE_BYTES),
            "'big.zip' exceeds the 50 MB attachment limit."
        );
        assert_eq!(
            too_large("a", 2048),
            "'a' exceeds the 2 KB attachment limit."
        );
    }
}
