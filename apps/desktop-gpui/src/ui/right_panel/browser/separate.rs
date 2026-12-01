//! The separate preview window (`Manager.ts`'s picture-in-picture `BrowserWindow`): an
//! always-on-top window that mirrors the tab's page. Electron streams the guest's screencast
//! into it; here the page reports when it draws something new and the window captures it then,
//! one capture at a time, so a still page costs nothing.

use super::{BrowserEvent, BrowserStore, TabKey};
use gpui_kit::*;
use std::sync::Arc;

const INITIAL: (f64, f64) = (480., 320.);
const MIN: (f64, f64) = (240., 160.);

/// `fitPictureInPictureContentSize`: the window's area kept, at the page's shape.
pub fn fit_content_size(current: (f64, f64), aspect: f64) -> (f64, f64) {
    let width = current.0.max(1.);
    let height = current.1.max(1.);
    let area = width * height;
    let mut width = (area * aspect).sqrt();
    let mut height = width / aspect;
    let scale = 1f64.max(MIN.0 / width).max(MIN.1 / height);
    width *= scale;
    height *= scale;
    (width.round(), height.round())
}

/// Opens the tab's window, or closes the one it has.
pub fn toggle(store: &mut BrowserStore, key: &TabKey, cx: &mut Context<BrowserStore>) {
    if let Some(handle) = store.separate.remove(key) {
        store.watch_frames(key, false);
        let _ = handle.update(cx, |_, window, _| window.remove_window());
        cx.notify();
        return;
    }
    let title = store
        .page(key)
        .map(|p| p.title.trim().to_owned())
        .filter(|t| !t.is_empty());
    let entity = cx.entity();
    let key = key.clone();
    // The window's first frame reads the store, which this update holds.
    cx.defer(move |cx| open(entity, key, title, cx));
}

fn open(store: Entity<BrowserStore>, key: TabKey, title: Option<String>, cx: &mut App) {
    let options = WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some(
                title
                    .map(|title| format!("Preview · {title}"))
                    .unwrap_or_else(|| "Browser preview".into())
                    .into(),
            ),
            ..Default::default()
        }),
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(INITIAL.0 as f32), px(INITIAL.1 as f32)),
            cx,
        ))),
        window_min_size: Some(size(px(MIN.0 as f32), px(MIN.1 as f32))),
        kind: WindowKind::PopUp,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Opaque,
        ..Default::default()
    };
    let opened = cx.open_window(options, |window, cx| {
        let key = key.clone();
        let store = store.clone();
        cx.new(|cx| SeparatePreview::new(store, key, window, cx))
    });
    match opened {
        Ok(handle) => store.update(cx, |store, cx| {
            store.watch_frames(&key, true);
            store.separate.insert(key.clone(), handle.into());
            // The first frame: what the page shows now.
            if let Some(id) = store.capture(&key) {
                let _ = handle.update(cx, |view, _, _| view.in_flight = Some(id));
            }
            cx.notify();
        }),
        Err(error) => store.update(cx, |store, cx| {
            store.stores.show_toast(
                crate::model::toast::Toast::error(crate::i18n::t("Unable to update popped-out preview"))
                    .error_description(error.to_string()),
                cx,
            );
        }),
    }
}

pub struct SeparatePreview {
    store: Entity<BrowserStore>,
    key: TabKey,
    image: Option<Arc<RenderImage>>,
    aspect: Option<f64>,
    in_flight: Option<u64>,
    /// The page drew again while a capture was in flight.
    dirty: bool,
    _subscriptions: Vec<Subscription>,
}

impl SeparatePreview {
    fn new(store: Entity<BrowserStore>, key: TabKey, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let release_key = key.clone();
        let subscriptions = vec![
            cx.subscribe_in(&store, window, |this, _, event, window, cx| this.store_event(event, window, cx)),
            cx.observe(&store, |this, store, cx| {
                // The tab closed: its window goes with it.
                if store.read(cx).page(&this.key).is_none() {
                    let key = this.key.clone();
                    cx.defer(move |cx| {
                        let store = super::store(cx);
                        store.update(cx, |store, cx| {
                            if store.separate.contains_key(&key) {
                                toggle(store, &key, cx);
                            }
                        });
                    });
                }
            }),
            cx.on_release(move |_, cx| {
                let key = release_key.clone();
                if cx.try_global::<super::Global_>().is_some() {
                    let store = super::store(cx);
                    store.update(cx, |store, cx| {
                        if store.separate.remove(&key).is_some() {
                            store.watch_frames(&key, false);
                            cx.notify();
                        }
                    });
                }
            }),
        ];
        Self {
            store,
            key,
            image: None,
            aspect: None,
            in_flight: None,
            dirty: false,
            _subscriptions: subscriptions,
        }
    }

    fn capture(&mut self, cx: &mut Context<Self>) {
        if self.in_flight.is_some() {
            self.dirty = true;
            return;
        }
        let key = self.key.clone();
        self.in_flight = self.store.update(cx, |store, _| store.capture(&key));
    }

    fn store_event(&mut self, event: &BrowserEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            BrowserEvent::Painted(key) if *key == self.key => self.capture(cx),
            BrowserEvent::Captured(key, id, png) if *key == self.key && Some(*id) == self.in_flight => {
                self.in_flight = None;
                let Ok(png) = png.as_ref().clone() else {
                    return;
                };
                let decode = cx.background_executor().spawn(async move { decode(&png) });
                let window_handle = window.window_handle();
                cx.spawn(async move |this, cx| {
                    let decoded = decode.await;
                    let _ = this.update(cx, |this, cx| {
                        if let Some((image, aspect)) = decoded {
                            let previous = this.image.replace(image);
                            let reshaped = this.aspect.is_none_or(|a| (a - aspect).abs() > 1e-3);
                            this.aspect = Some(aspect);
                            let _ = cx.update_window(window_handle, |_, window, cx| {
                                if let Some(previous) = previous {
                                    cx.drop_image(previous, Some(window));
                                }
                                if reshaped {
                                    let current = window.viewport_size();
                                    let (width, height) = fit_content_size(
                                        (f64::from(f32::from(current.width)), f64::from(f32::from(current.height))),
                                        aspect,
                                    );
                                    window.resize(size(px(width as f32), px(height as f32)));
                                }
                            });
                            cx.notify();
                        }
                        if std::mem::take(&mut this.dirty) {
                            this.capture(cx);
                        }
                    });
                })
                .detach();
            }
            _ => {}
        }
    }
}

fn decode(png: &[u8]) -> Option<(Arc<RenderImage>, f64)> {
    let mut pixels = image::load_from_memory_with_format(png, image::ImageFormat::Png).ok()?.into_rgba8();
    let (width, height) = pixels.dimensions();
    if width == 0 || height == 0 {
        return None;
    }
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Some((
        Arc::new(RenderImage::new([image::Frame::new(pixels)])),
        f64::from(width) / f64::from(height),
    ))
}

impl Render for SeparatePreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(rgb(0x111111))
            .flex()
            .items_center()
            .justify_center()
            .children(
                self.image
                    .clone()
                    .map(|image| img(image).size_full().object_fit(ObjectFit::Contain)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::fit_content_size;

    #[test]
    fn the_window_keeps_its_area_at_the_page_shape_and_its_minimum() {
        assert_eq!(fit_content_size((480., 320.), 1.5), (480., 320.));
        assert_eq!(fit_content_size((480., 320.), 16. / 9.), (523., 294.));
        assert_eq!(fit_content_size((240., 160.), 0.25), (240., 960.));
        assert_eq!(fit_content_size((0., 0.), 1.), (240., 240.));
    }
}
