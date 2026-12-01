//! The pictures and videos a sent message carries (`TimelineUserMessageRow`'s media block): a
//! lone picture in its own shape, several in one rounded collage, SnapShot captures with their
//! app strip (`SnapShotAttachmentDetails`), and video frames. Each opens the image viewer.

use super::store::{self, Source, State, Tier};
use super::{Item, Kind, Preview};
use crate::ui::widgets::Typography;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};

type OnClick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// `h-48`: a lone picture's height.
const LONE_HEIGHT: f32 = 192.;
/// `min-w-24`.
const MIN_WIDTH: f32 = 96.;
/// `w-80`: the collage and a shared grid.
const GRID_WIDTH: f32 = 320.;

#[derive(Clone, Debug, PartialEq)]
pub struct Attachment {
    pub id: String,
    pub name: String,
    pub mime_type: String,
    pub video: bool,
    /// A SnapShot capture's `SnapShotSource`.
    pub snapshot: Option<Value>,
}

impl Attachment {
    fn source(&self) -> Source {
        let mut resource = json!({"_tag": "attachment", "attachmentId": self.id});
        if self.video {
            resource["fileName"] = json!(self.name);
            resource["mimeType"] = json!(self.mime_type);
        }
        Source::asset(resource)
    }

    fn item(&self) -> Item {
        Item {
            name: self.name.clone().into(),
            kind: if self.video {
                Kind::Video(Some(self.source()))
            } else {
                Kind::Image(self.source())
            },
            vector: self.mime_type.eq_ignore_ascii_case("image/svg+xml"),
            snapshot: self.snapshot.clone(),
            original_url: None,
        }
    }
}

/// `isImageAttachment` and `isVideoAttachment` over a user message's `attachments`.
pub fn of_message(item: &Value) -> Vec<Attachment> {
    let Some(attachments) = item.get("attachments").and_then(Value::as_array) else {
        return Vec::new();
    };
    attachments
        .iter()
        .filter_map(|attachment| {
            let text = |key: &str| attachment.get(key).and_then(Value::as_str).unwrap_or("");
            let mime_type = text("mimeType").to_ascii_lowercase();
            let kind = text("type");
            let video = kind == "file"
                && (mime_type.starts_with("video/")
                    || matches!(
                        super::media_kind(text("name")),
                        Some(super::MediaKind::Video)
                    ));
            let image = kind == "image" && mime_type.starts_with("image/");
            if (!image && !video) || attachment.get("downloadable") == Some(&Value::Bool(false)) && !image {
                return None;
            }
            Some(Attachment {
                id: text("id").to_owned(),
                name: text("name").to_owned(),
                mime_type,
                video,
                snapshot: attachment
                    .get("source")
                    .filter(|source| source.get("kind").and_then(Value::as_str) == Some("snap-shot"))
                    .cloned(),
            })
        })
        .filter(|attachment| !attachment.id.is_empty())
        .collect()
}

/// `preview-annotation-` images belong to their annotation's chip, not the media block.
fn regular(attachment: &Attachment) -> bool {
    attachment.video || !attachment.name.starts_with("preview-annotation-")
}

/// The block's shape, as `TimelineUserMessageRow` chooses it.
#[derive(Debug, PartialEq)]
enum Shape {
    Lone,
    Collage,
    Grid,
}

fn shape(media: &[Attachment]) -> Shape {
    let images = media.iter().filter(|a| !a.video).count();
    let videos = media.len() - images;
    if videos == 0 && images == 1 {
        Shape::Lone
    } else if videos == 0 && images > 1 && media.iter().all(|a| a.snapshot.is_none()) {
        Shape::Collage
    } else {
        Shape::Grid
    }
}

/// The media block of a sent message, or `None` when it carries none. `above_text` tightens the
/// corner it shares with the bubble below it.
pub fn block(
    turn_id: &str,
    attachments: &[Attachment],
    above_text: bool,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let media: Vec<Attachment> = attachments.iter().filter(|a| regular(a)).cloned().collect();
    if media.is_empty() {
        return None;
    }
    let theme = cx.theme().clone();
    let dark = theme.is_dark();
    let images: Vec<Attachment> = media.iter().filter(|a| !a.video).cloned().collect();
    // `rounded-2xl`, tightened where the bubble meets it (`rounded-br-md`).
    let outer = Round {
        br: if above_text { 6. } else { 16. },
        ..Round::all(16.)
    };
    let corner = |d: Div| outer.apply(d);
    let open = |index: usize| -> OnClick {
        let images = images.clone();
        Box::new(move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
            super::viewer::open(
                Preview {
                    items: images.iter().map(Attachment::item).collect(),
                    index,
                },
                window,
                cx,
            )
        })
    };
    let element = match shape(&media) {
        Shape::Lone => {
            let attachment = &media[0];
            let state = store::image(&attachment.source(), Tier::Inline, window, cx);
            let width = match &state {
                State::Ready { natural, .. } => Some(*natural),
                State::Loading(Some(known)) => Some(*known),
                _ => None,
            }
            .map(|(w, h)| (LONE_HEIGHT * w as f32 / h.max(1) as f32).max(MIN_WIDTH));
            let failed = matches!(state, State::Failed(_));
            corner(div())
                .id(SharedString::from(format!("user-media-{turn_id}")))
                .relative()
                .overflow_hidden()
                .bg(theme.background.opacity(0.7))
                .max_w_full()
                .h(px(LONE_HEIGHT))
                .map(|d| match width {
                    Some(width) => d.w(px(width)),
                    None if failed => d.w(px(256.)),
                    None => d.min_w(px(MIN_WIDTH)),
                })
                .cursor_pointer()
                .child(picture(&state, &attachment.name, ObjectFit::Contain, outer, cx))
                .child(outer.apply(edge(dark)))
                .on_click(open(0))
                .into_any_element()
        }
        Shape::Collage => collage(turn_id, &images, above_text, dark, open, window, cx),
        Shape::Grid => {
            let single = media.len() == 1;
            let mut grid = div().flex().flex_wrap().gap_2().w(px(GRID_WIDTH)).max_w_full();
            let mut image_index = 0;
            for (index, attachment) in media.iter().enumerate() {
                let cell = if attachment.video {
                    video_cell(turn_id, index, attachment, window, cx)
                } else if attachment.snapshot.is_some() {
                    let element = snapshot_cell(turn_id, index, attachment, above_text && single, dark, window, cx)
                        .on_click(open(image_index));
                    image_index += 1;
                    // `justify-self-end`.
                    h_flex().w_full().justify_end().child(element).into_any_element()
                } else {
                    let state = store::image(&attachment.source(), Tier::Inline, window, cx);
                    let element = div()
                        .id(SharedString::from(format!("user-media-{turn_id}-{index}")))
                        .relative()
                        .overflow_hidden()
                        .rounded(px(16.))
                        .bg(theme.background.opacity(0.7))
                        .map(|mut d| {
                            d.style().aspect_ratio = Some(4. / 3.);
                            d
                        })
                        .cursor_pointer()
                        .child(picture(&state, &attachment.name, ObjectFit::Cover, Round::all(16.), cx))
                        .child(edge(dark).rounded(px(16.)))
                        .on_click(open(image_index));
                    image_index += 1;
                    element.into_any_element()
                };
                let full = single || attachment.snapshot.is_some();
                grid = grid.child(
                    div()
                        .flex_none()
                        .when(full, |d| d.w_full())
                        .when(!full, |d| d.w(px((GRID_WIDTH - 8.) / 2.)))
                        .child(cell),
                );
            }
            grid.into_any_element()
        }
    };
    Some(element)
}

/// `MEDIA_EDGE_CLASS_NAME`: an inset hairline over the picture.
fn edge(dark: bool) -> Div {
    div()
        .absolute()
        .inset_0()
        .border_1()
        .border_color(if dark {
            white().opacity(0.12)
        } else {
            black().opacity(0.09)
        })
}

/// A cell's corner radii: GPUI clips children to a rectangle, so the picture rounds itself.
#[derive(Clone, Copy, Default)]
struct Round {
    tl: f32,
    tr: f32,
    bl: f32,
    br: f32,
}

impl Round {
    fn all(radius: f32) -> Self {
        Self {
            tl: radius,
            tr: radius,
            bl: radius,
            br: radius,
        }
    }

    fn apply<E: Styled>(self, element: E) -> E {
        element
            .rounded_tl(px(self.tl))
            .rounded_tr(px(self.tr))
            .rounded_bl(px(self.bl))
            .rounded_br(px(self.br))
    }
}

/// The picture once loaded, its name while it cannot be.
fn picture(state: &State, name: &str, fit: ObjectFit, round: Round, cx: &App) -> AnyElement {
    match state {
        State::Ready { image, .. } => round
            .apply(img(image.clone()).size_full().object_fit(fit))
            .into_any_element(),
        State::Failed(_) => div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .px_2()
            .py_3()
            .tw_2xs()
            .text_color(cx.theme().muted_foreground.opacity(0.7))
            .child(name.to_owned())
            .into_any_element(),
        State::Loading(_) => div().into_any_element(),
    }
}

#[allow(clippy::too_many_arguments)]
fn collage(
    turn_id: &str,
    images: &[Attachment],
    above_text: bool,
    dark: bool,
    open: impl Fn(usize) -> OnClick,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let background = cx.theme().background;
    let count = images.len();
    let br = if above_text { 6. } else { 16. };
    // Which of the collage's outer corners each picture holds.
    let corners = |index: usize| -> Round {
        let r = 16.;
        match count {
            2 => match index {
                0 => Round { tl: r, bl: r, ..Round::default() },
                _ => Round { tr: r, br, ..Round::default() },
            },
            3 => match index {
                0 => Round { tl: r, bl: r, ..Round::default() },
                1 => Round { tr: r, ..Round::default() },
                _ => Round { br, ..Round::default() },
            },
            _ => {
                let last_row = index + 2 >= count + (count % 2);
                let left = index.is_multiple_of(2);
                let alone = left && index + 1 == count;
                Round {
                    tl: if index == 0 { r } else { 0. },
                    tr: if index == 1 { r } else { 0. },
                    bl: if last_row && left { r } else { 0. },
                    br: if last_row && (!left || alone) { br } else { 0. },
                }
            }
        }
    };
    let cell = |index: usize, window: &mut Window, cx: &mut App| {
        let attachment = &images[index];
        let state = store::image(&attachment.source(), Tier::Inline, window, cx);
        let round = corners(index);
        round
            .apply(div())
            .id(SharedString::from(format!("user-media-{turn_id}-{index}")))
            .overflow_hidden()
            .bg(background)
            .cursor_pointer()
            .child(picture(&state, &attachment.name, ObjectFit::Cover, round, cx))
            .on_click(open(index))
    };
    // `gap-px` on `bg-black/9`: the hairlines between pictures.
    let body = match count {
        2 => h_flex()
            .h(px(192.))
            .gap_px()
            .child(cell(0, window, cx).flex_1().h_full())
            .child(cell(1, window, cx).flex_1().h_full())
            .into_any_element(),
        3 => h_flex()
            .h(px(192.))
            .gap_px()
            .child(cell(0, window, cx).flex_basis(relative(0.6)).h_full())
            .child(
                v_flex()
                    .flex_basis(relative(0.4))
                    .h_full()
                    .gap_px()
                    .child(cell(1, window, cx).flex_1().w_full())
                    .child(cell(2, window, cx).flex_1().w_full()),
            )
            .into_any_element(),
        _ => {
            let mut rows = v_flex().gap_px();
            let mut index = 0;
            while index < count {
                let last_alone = index + 1 == count;
                let row = if last_alone {
                    h_flex().h(px(96.)).child(cell(index, window, cx).flex_1().h_full())
                } else {
                    h_flex()
                        .h(px(96.))
                        .gap_px()
                        .child(cell(index, window, cx).flex_1().h_full())
                        .child(cell(index + 1, window, cx).flex_1().h_full())
                };
                rows = rows.child(row);
                index += 2;
            }
            rows.into_any_element()
        }
    };
    let outer = Round { br, ..Round::all(16.) };
    outer
        .apply(div())
        .relative()
        .w(px(GRID_WIDTH))
        .max_w_full()
        .overflow_hidden()
        .bg(if dark {
            white().opacity(0.12)
        } else {
            black().opacity(0.09)
        })
        .child(body)
        .child(outer.apply(edge(dark)))
        .into_any_element()
}

/// A SnapShot capture: the picture at most 12rem tall, with its app strip.
fn snapshot_cell(
    turn_id: &str,
    index: usize,
    attachment: &Attachment,
    above_text: bool,
    dark: bool,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let state = store::image(&attachment.source(), Tier::Inline, window, cx);
    let size = match &state {
        State::Ready { natural, .. } => Some(*natural),
        State::Loading(known) => *known,
        State::Failed(_) => None,
    };
    let (width, height) = size
        .map(|(w, h)| {
            let scale = (LONE_HEIGHT / h.max(1) as f32).min(1.);
            ((w as f32 * scale).max(MIN_WIDTH), h as f32 * scale)
        })
        .unwrap_or((MIN_WIDTH, 64.));
    let source = attachment.snapshot.clone().unwrap_or(Value::Null);
    let round = Round {
        br: if above_text { 6. } else { 16. },
        ..Round::all(16.)
    };
    round
        .apply(div())
        .id(SharedString::from(format!("user-media-{turn_id}-{index}")))
        .relative()
        .overflow_hidden()
        .bg(cx.theme().background.opacity(0.7))
        .w(px(width))
        .max_w_full()
        .h(px(height.max(64.)))
        .cursor_pointer()
        .child(picture(&state, &attachment.name, ObjectFit::Contain, round, cx))
        .child(snapshot_strip(&source, round, window, cx))
        .child(round.apply(edge(dark)))
}

/// `SnapShotAttachmentDetails`: the app's icon, name and window over a dark fade.
fn snapshot_strip(source: &Value, round: Round, window: &mut Window, cx: &mut App) -> AnyElement {
    let text = |key: &str| source.get(key).and_then(Value::as_str).unwrap_or("").trim().to_owned();
    let app = text("appName");
    let title = text("windowTitle");
    let icon_url = text("appIconDataUrl");
    let icon: AnyElement = match (!icon_url.is_empty())
        .then(|| store::image(&Source::Url(icon_url.clone()), Tier::Inline, window, cx))
    {
        Some(State::Ready { image, .. }) => img(image)
            .size(px(28.))
            .flex_none()
            .rounded(px(6.))
            .into_any_element(),
        _ => div()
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
    let includes_accessibility = source.get("accessibility").is_some()
        || source
            .get("accessibleText")
            .and_then(Value::as_str)
            .is_some_and(|text| !text.trim().is_empty());
    Round {
        tl: 0.,
        tr: 0.,
        ..round
    }
    .apply(h_flex())
        .absolute()
        .left_0()
        .right_0()
        .bottom_0()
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
        .child(icon)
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
                                .size(px(20.))
                                .flex_none()
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(4.))
                                .bg(black().opacity(0.7))
                                .child(
                                    svg()
                                        .path(if includes_accessibility {
                                            "icons/text.svg"
                                        } else {
                                            "icons/image.svg"
                                        })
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
                        .child(if title.is_empty() {
                            crate::i18n::t("Captured window")
                        } else {
                            title
                        }),
                ),
        )
        .into_any_element()
}

/// `UserVideoAttachment`: the video's first frame, muted and without controls, and a play
/// button that opens it in the viewer.
fn video_cell(turn_id: &str, index: usize, attachment: &Attachment, window: &mut Window, cx: &mut App) -> AnyElement {
    use super::video::{self, Layout, Options};
    let item = attachment.item();
    let key = SharedString::from(format!("user-video-player-{turn_id}-{index}"));
    let player = video::player(key, attachment.source(), attachment.name.clone(), Options::new(Layout::Thumbnail), window, cx);
    let border = cx.theme().border.opacity(0.8);
    div()
        .relative()
        .w_full()
        .map(|mut d| {
            d.style().aspect_ratio = Some(4. / 3.);
            d
        })
        .overflow_hidden()
        .rounded(px(8.))
        .border_1()
        .border_color(border)
        .bg(black())
        .child(
            video::thumbnail(player, &attachment.name, move |window, cx| {
                super::viewer::open(
                    Preview {
                        items: vec![item.clone()],
                        index: 0,
                    },
                    window,
                    cx,
                )
            }),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{Shape, of_message, shape};
    use serde_json::json;

    #[test]
    fn images_and_videos_make_the_block() {
        let item = json!({"attachments": [
            {"type": "image", "id": "a1", "name": "shot.png", "mimeType": "image/png", "sizeBytes": 10},
            {"type": "file", "id": "a2", "name": "clip.mp4", "mimeType": "video/mp4", "sizeBytes": 10},
            {"type": "file", "id": "a3", "name": "notes.md", "mimeType": "text/markdown", "sizeBytes": 10},
        ]});
        let media = of_message(&item);
        assert_eq!(media.len(), 2);
        assert!(media[1].video);
        assert_eq!(shape(&media), Shape::Grid);
        assert_eq!(shape(&media[..1]), Shape::Lone);
        let two = [media[0].clone(), media[0].clone()];
        assert_eq!(shape(&two), Shape::Collage);
    }
}
