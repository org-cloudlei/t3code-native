//! SnapShot captures in the composer (`ComposerAttachmentStrip.tsx`'s `SnapShotAttachmentFrame`
//! and `SnapShotAttachmentDetails`): a 208×112 tile with the app strip, the invisible frame a
//! capture flies into, and the arrival fade.

use super::ComposerView;
use super::attachments::{Attachment, Source, Upload};
use crate::i18n::{t, t_with};
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::Value;
use std::sync::Arc;
use std::time::Duration;

/// `SNAP_SHOT_ATTACHMENT_FRAME_CLASS`: `h-28 w-52`.
const TILE: (f32, f32) = (208., 112.);

/// Twice the tile, so the capture stays sharp at 2x.
pub(super) const TILE_THUMBNAIL: (u32, u32) = (TILE.0 as u32 * 2, TILE.1 as u32 * 2);

pub(super) fn has_pending(view: &ComposerView, cx: &App) -> bool {
    !crate::snapshot::app::pending_for(&view.route_key, cx).is_empty()
}

/// A row holding captures scrolls sideways instead of wrapping.
pub(super) fn row_scrolls(view: &ComposerView, cx: &App) -> bool {
    has_pending(view, cx) || view.route_attachments().iter().any(|a| a.snapshot.is_some())
}

pub(super) fn media_row(scrolls: bool, images: Vec<AnyElement>) -> AnyElement {
    if scrolls {
        h_flex()
            .id("composer-media-row")
            .mb_3()
            .max_w_full()
            .gap_2()
            .pb_1()
            .overflow_x_scroll()
            .children(images)
            .into_any_element()
    } else {
        h_flex().mb_3().flex_wrap().gap_2().children(images).into_any_element()
    }
}

/// Reports where a pending capture's tile sits so its flight can land there.
fn destination(id: String, source: Option<Value>) -> impl IntoElement {
    canvas(
        move |bounds, window, cx| crate::snapshot::app::report_destination(&id, bounds, source.clone(), window, cx),
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

fn frame(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    div()
        .id(id)
        .relative()
        .flex_none()
        .w(px(TILE.0))
        .max_w_full()
        .h(px(TILE.1))
        .overflow_hidden()
        .rounded(px(8.))
        .border_1()
        .border_color(theme.border.opacity(0.8))
        .bg(theme.background)
}

/// `SnapShotAttachmentDetails`: the app's icon, name and window over a dark fade.
fn details(source: &Value, icon: Option<Arc<RenderImage>>, lift: f32) -> Div {
    let text = |key: &str| source.get(key).and_then(Value::as_str).unwrap_or("").trim().to_owned();
    let app = text("appName");
    let title = text("windowTitle");
    let includes_accessibility = source.get("accessibility").is_some()
        || source
            .get("accessibleText")
            .and_then(Value::as_str)
            .is_some_and(|t| !t.trim().is_empty());
    let badge: AnyElement = match icon {
        Some(icon) => img(icon).size(px(28.)).flex_none().rounded(px(6.)).into_any_element(),
        None => div()
            .size(px(28.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .bg(white().opacity(0.2))
            .tw(10., 14.)
            .font_weight(FontWeight::MEDIUM)
            .text_color(white())
            .child(app.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default())
            .into_any_element(),
    };
    h_flex()
        .absolute()
        .left_0()
        .right_0()
        .bottom(px(lift))
        .min_w_0()
        .gap(px(6.))
        .px(px(10.))
        .pb_2()
        .pt_6()
        .bg(linear_gradient(
            0.,
            linear_color_stop(black().opacity(0.85), 0.),
            linear_color_stop(black().opacity(0.), 1.),
        ))
        .child(badge)
        .child(
            v_flex()
                .min_w_0()
                .flex_1()
                .child(
                    h_flex()
                        .min_w_0()
                        .gap(px(6.))
                        .child(
                            div()
                                .truncate()
                                .tw(11., 14.)
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(white())
                                .child(app),
                        )
                        // `SnapShotContentsButton`.
                        .child(
                            div()
                                .id("snapshot-contents")
                                .size(px(20.))
                                .flex_none()
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(4.))
                                .bg(black().opacity(0.7))
                                .tooltip(tip(if includes_accessibility {
                                    t("Accessibility data")
                                } else {
                                    t("No accessibility data")
                                }))
                                .child(
                                    svg()
                                        .path(if includes_accessibility { "icons/text.svg" } else { "icons/image.svg" })
                                        .size(px(12.))
                                        .text_color(white().opacity(0.65)),
                                ),
                        ),
                )
                .child(
                    div()
                        .truncate()
                        .tw(10., 14.)
                        .text_color(white().opacity(0.7))
                        .child(if title.is_empty() { t("Captured window") } else { title }),
                ),
        )
}

/// `shouldAnimateSnapShotArrival`: captured in the last ten seconds.
fn recent(source: &Value) -> bool {
    source
        .get("capturedAt")
        .and_then(Value::as_str)
        .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
        .is_some_and(|at| {
            let age = chrono::Utc::now().signed_duration_since(at).num_milliseconds();
            (0..=10_000).contains(&age)
        })
}

impl ComposerView {
    /// Adds a delivered capture to a draft (`deliverSnapShot`'s `addImage`), once per capture.
    #[allow(clippy::too_many_arguments)]
    pub fn attach_snapshot(
        &mut self,
        route_key: &str,
        capture_id: String,
        name: String,
        mime_type: String,
        bytes: Vec<u8>,
        source: Value,
        icon: Option<Arc<RenderImage>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let list = self.attachments.entry(route_key.to_owned()).or_default();
        if list
            .iter()
            .any(|a| a.snapshot.as_ref().is_some_and(|s| s.0 == capture_id))
        {
            return Ok(());
        }
        if list.len() >= crate::snapshot::app::MAX_ATTACHMENTS {
            return Err(t("Remove an attachment, then try this capture again."));
        }
        self.next_attachment += 1;
        let id = self.next_attachment;
        let bytes: Arc<[u8]> = Arc::from(bytes);
        list.push(Attachment {
            id,
            image: true,
            name,
            mime_type,
            size: bytes.len() as u64,
            thumbnail: None,
            source: Source::Bytes(bytes),
            upload: Upload::Pending { slow: false },
            snapshot: Some((capture_id, source)),
        });
        if let Some(icon) = icon {
            self.snapshot_icons.insert(id, icon);
        }
        self.start_upload(id, window, cx);
        cx.notify();
        Ok(())
    }

    pub(super) fn render_snapshot_tile(&self, attachment: &Attachment, cx: &mut Context<Self>) -> AnyElement {
        let Some((capture_id, source)) = attachment.snapshot.clone() else {
            return div().into_any_element();
        };
        let theme = cx.theme().clone();
        let extra = crate::theme::extra(cx);
        let id = attachment.id;
        let pending = crate::snapshot::app::pending_for(&self.route_key, cx)
            .into_iter()
            .any(|p| p.id == capture_id);
        let uploading = matches!(attachment.upload, Upload::Pending { slow: true });
        let failed = match &attachment.upload {
            Upload::Failed(reason) => Some(reason.clone()),
            _ => None,
        };
        let lift = if failed.is_some() {
            32.
        } else if uploading {
            16.
        } else {
            0.
        };
        let group = SharedString::from(format!("snapshot-attachment-{id}"));
        let remove_group = group.clone();
        let tile = frame(("snapshot-attachment", id), cx)
            .group(group)
            .when(pending, |tile| tile.invisible())
            .child(match attachment.thumbnail.clone() {
                Some(thumbnail) => img(thumbnail).size_full().object_fit(ObjectFit::Cover).into_any_element(),
                None => div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(lucide(Lucide::Image).size(px(16.)).text_color(extra.secondary_label))
                    .into_any_element(),
            })
            .child(details(&source, self.snapshot_icons.get(&id).cloned(), lift))
            .when(uploading, |tile| {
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
                    .id(("snapshot-attachment-remove", id))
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
                    .invisible()
                    .group_hover(remove_group, |b| b.visible())
                    .hover(|b| b.bg(black().opacity(0.8)))
                    .tooltip(tip(t_with("Remove {name}", &[("name", &attachment.name)])))
                    .child(lucide(Lucide::X).size(px(14.)).text_color(white()))
                    .on_click(cx.listener(move |this, _, window, cx| this.remove_attachment(id, window, cx))),
            )
            .when(pending, |tile| tile.child(destination(capture_id.clone(), Some(source.clone()))));
        if !pending && recent(&source) && crate::snapshot::app::animations_enabled(cx) {
            return tile
                .with_animation(
                    ("snapshot-arrival", id),
                    Animation::new(Duration::from_millis(300)).with_easing(crate::snapshot::app::ease_drawer),
                    |tile, delta| tile.opacity(delta),
                )
                .into_any_element();
        }
        tile.into_any_element()
    }

    /// Frames for captures still in flight that the draft does not hold yet.
    pub(super) fn render_snapshot_placeholders(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let held: Vec<String> = self
            .route_attachments()
            .iter()
            .filter_map(|a| a.snapshot.as_ref().map(|s| s.0.clone()))
            .collect();
        crate::snapshot::app::pending_for(&self.route_key, cx)
            .into_iter()
            .filter(|p| !held.contains(&p.id))
            .map(|p| {
                frame(SharedString::from(format!("snapshot-flight-{}", p.id)), cx)
                    .invisible()
                    .child(destination(p.id.clone(), p.source.clone()))
                    .into_any_element()
            })
            .collect()
    }
}
