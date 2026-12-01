//! `PreviewImageContent`: the picture fitted to the pane, its size, and zoom out / in, fit and
//! actual size; a click opens it in the image viewer. Decoded once by the media store.

use super::{action, toolbar};
use crate::model::file_preview::group_digits;
use crate::ui::media::store::{self, Source, State, Tier};
use crate::ui::media::{Item, Preview};
use crate::ui::widgets::Typography;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::cell::Cell;
use std::rc::Rc;

const MIN_ZOOM: f32 = 0.05;
const MAX_ZOOM: f32 = 8.;
const STEP: f32 = 1.25;

pub struct ImagePreview {
    source: Source,
    name: SharedString,
    vector: bool,
    /// `null` fits the picture to the pane.
    zoom: Option<f32>,
    viewport: Rc<Cell<Size<Pixels>>>,
    scroll: ScrollHandle,
}

impl ImagePreview {
    pub fn new(source: Source, name: impl Into<SharedString>, vector: bool) -> Self {
        Self {
            source,
            name: name.into(),
            vector,
            zoom: None,
            viewport: Rc::default(),
            scroll: ScrollHandle::new(),
        }
    }

    fn fit(&self, natural: (u32, u32)) -> f32 {
        let viewport = self.viewport.get();
        if natural.0 == 0 || natural.1 == 0 {
            return 1.;
        }
        1f32.min((f32::from(viewport.width) - 32.).max(1.) / natural.0 as f32)
            .min((f32::from(viewport.height) - 32.).max(1.) / natural.1 as f32)
    }

    fn change_zoom(&mut self, scale: f32, factor: f32, cx: &mut Context<Self>) {
        self.zoom = Some((scale * factor).clamp(MIN_ZOOM, MAX_ZOOM));
        cx.notify();
    }
}

impl Render for ImagePreview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let state = store::image(&self.source, Tier::Full, window, cx);
        let (image, natural) = match &state {
            State::Ready { image, natural } => (Some(image.clone()), Some(*natural)),
            State::Failed(_) => {
                return v_flex()
                    .size_full()
                    .child(super::failure(crate::i18n::t_jsx("Unable to load workspace image."), None, cx))
                    .into_any_element();
            }
            State::Loading(_) => (None, None),
        };
        let scale = natural.map_or(1., |n| self.zoom.unwrap_or_else(|| self.fit(n)));
        let ready = natural.is_some();
        let label = match natural {
            Some((w, h)) => format!("{} × {}", group_digits(w.into()), group_digits(h.into())),
            None => crate::i18n::t("Loading image…"),
        };
        let bar = toolbar(cx)
            .justify_between()
            .px_3()
            .child(div().child(label))
            .child(
                h_flex()
                    .gap_1()
                    .child({
                        let enabled = ready && scale > MIN_ZOOM;
                        action("image-zoom-out", Lucide::Minus, "Zoom out", None, enabled, cx).when(
                            enabled,
                            |d| {
                                d.on_click(cx.listener(move |this, _, _, cx| {
                                    this.change_zoom(scale, 1. / STEP, cx)
                                }))
                            },
                        )
                    })
                    .child(
                        div()
                            .min_w(px(40.))
                            .text_center()
                            .child(format!("{}%", (scale * 100.).round())),
                    )
                    .child({
                        let enabled = ready && scale < MAX_ZOOM;
                        action("image-zoom-in", Lucide::Plus, "Zoom in", None, enabled, cx).when(
                            enabled,
                            |d| {
                                d.on_click(cx.listener(move |this, _, _, cx| {
                                    this.change_zoom(scale, STEP, cx)
                                }))
                            },
                        )
                    })
                    .child(
                        action(
                            "image-fit",
                            Lucide::Scan,
                            "Fit image",
                            Some(self.zoom.is_none()),
                            true,
                            cx,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.zoom = None;
                            cx.notify();
                        })),
                    )
                    .child(
                        action(
                            "image-actual",
                            Lucide::Maximize,
                            "Actual image size",
                            Some(self.zoom == Some(1.)),
                            true,
                            cx,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.zoom = Some(1.);
                            cx.notify();
                        })),
                    ),
            );
        let viewport = self.viewport.clone();
        let view = cx.entity().downgrade();
        let watch = canvas(
            move |bounds, _, cx| {
                if viewport.replace(bounds.size) != bounds.size {
                    let _ = view.update(cx, |_, cx| cx.notify());
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();
        let body: AnyElement = match (image, natural) {
            (Some(image), Some((w, h))) => {
                let (width, height) = (w as f32 * scale, h as f32 * scale);
                let size = self.viewport.get();
                let source = self.source.clone();
                let name = self.name.clone();
                let vector = self.vector;
                div()
                    .id("image-scroll")
                    .size_full()
                    .overflow_scroll()
                    .track_scroll(&self.scroll)
                    .child(
                        div()
                            .min_w(size.width)
                            .min_h(size.height)
                            .w(px(width + 32.))
                            .h(px(height + 32.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .p_4()
                            .child(
                                img(image)
                                    .id("image-zoom")
                                    .w(px(width))
                                    .h(px(height))
                                    .flex_none()
                                    .cursor(CursorStyle::PointingHand)
                                    .on_click(move |_, window, cx| {
                                        crate::ui::media::viewer::open(
                                            Preview {
                                                items: vec![Item {
                                                    vector,
                                                    ..Item::image(name.clone(), source.clone())
                                                }],
                                                index: 0,
                                            },
                                            window,
                                            cx,
                                        )
                                    }),
                            ),
                    )
                    .into_any_element()
            }
            _ => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(super::spinner(24., cx))
                .into_any_element(),
        };
        v_flex()
            .size_full()
            .min_h_0()
            .bg(theme.background)
            .tw_xs()
            .child(bar)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(watch)
                    .child(body),
            )
            .into_any_element()
    }
}
