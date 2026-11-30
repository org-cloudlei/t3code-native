//! `PullRequestActorAvatar`: a host account's picture, its login's initial until it arrives or
//! when it cannot. Pictures are fetched on one worker thread, decoded and shrunk there once, and
//! kept as small BGRA images for the session.

use crate::ui::pages;
use gpui_kit::*;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

/// Twice the largest avatar the panels draw (the timeline's 28px marker).
const PIXELS: u32 = 56;
/// About 3MB of decoded pictures.
const KEEP: usize = 256;

enum Slot {
    Loading,
    Ready(Arc<RenderImage>),
    Failed,
}

pub struct Avatars {
    slots: HashMap<String, Slot>,
    /// Views that drew a picture still loading, painted again when any lands.
    waiting: std::collections::HashSet<EntityId>,
    order: VecDeque<String>,
    requests: async_channel::Sender<String>,
    _results: Task<()>,
}

struct Global(Entity<Avatars>);

impl gpui_kit::Global for Global {}

fn store(cx: &mut App) -> Entity<Avatars> {
    if let Some(global) = cx.try_global::<Global>() {
        return global.0.clone();
    }
    let (requests, inbox) = async_channel::unbounded::<String>();
    let (done, results) = async_channel::unbounded::<(String, Option<Arc<RenderImage>>)>();
    let _ = std::thread::Builder::new()
        .name("avatars".into())
        .spawn(move || fetch_loop(inbox, done));
    let entity = cx.new(|cx: &mut Context<Avatars>| Avatars {
        slots: HashMap::new(),
        waiting: Default::default(),
        order: VecDeque::new(),
        requests,
        _results: cx.spawn(async move |this, cx| {
            while let Ok((url, image)) = results.recv().await {
                let _ = this.update(cx, |this, cx| {
                    this.slots
                        .insert(url, image.map_or(Slot::Failed, Slot::Ready));
                    let waiting = std::mem::take(&mut this.waiting);
                    cx.defer(move |cx| {
                        for view in waiting {
                            App::notify(cx, view);
                        }
                    });
                });
            }
        }),
    });
    cx.set_global(Global(entity.clone()));
    entity
}

impl Avatars {
    fn request(&mut self, url: &str) {
        if self.slots.contains_key(url) {
            return;
        }
        if self.order.len() >= KEEP
            && let Some(oldest) = self.order.pop_front()
        {
            self.slots.remove(&oldest);
        }
        self.slots.insert(url.to_owned(), Slot::Loading);
        self.order.push_back(url.to_owned());
        let _ = self.requests.try_send(url.to_owned());
    }
}

/// GitHub serves any size; asking for the drawn one saves the download.
fn sized(url: &str) -> String {
    if url.contains("avatars.githubusercontent.com") && !url.contains("s=") {
        let joiner = if url.contains('?') { '&' } else { '?' };
        format!("{url}{joiner}s={PIXELS}")
    } else {
        url.to_owned()
    }
}

fn fetch_loop(
    inbox: async_channel::Receiver<String>,
    done: async_channel::Sender<(String, Option<Arc<RenderImage>>)>,
) {
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return;
    };
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .unwrap_or_default();
    runtime.block_on(async move {
        while let Ok(url) = inbox.recv().await {
            let client = client.clone();
            let done = done.clone();
            tokio::spawn(async move {
                let bytes = match client.get(sized(&url)).send().await {
                    Ok(response) if response.status().is_success() => {
                        response.bytes().await.ok()
                    }
                    _ => None,
                };
                let image = bytes.and_then(|bytes| decode(&bytes));
                let _ = done.send((url, image)).await;
            });
        }
    });
}

fn decode(bytes: &[u8]) -> Option<Arc<RenderImage>> {
    let decoded = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?
        .decode()
        .ok()?;
    let mut pixels = decoded
        .resize_to_fill(PIXELS, PIXELS, image::imageops::FilterType::Triangle)
        .into_rgba8();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Some(Arc::new(RenderImage::new([image::Frame::new(pixels)])))
}

/// The avatar, `size` across: the picture once loaded, the initial on a muted disc before.
/// Asks for the picture the first time a URL is drawn.
pub fn avatar(login: &str, url: Option<&str>, size: f32, window: &mut Window, cx: &mut App) -> AnyElement {
    let url = url.filter(|u| u.starts_with("http"));
    let Some(url) = url else {
        return pages::avatar(login, size, cx).into_any_element();
    };
    let store = store(cx);
    let image = match store.read(cx).slots.get(url) {
        Some(Slot::Ready(image)) => Some(image.clone()),
        Some(Slot::Failed) => return pages::avatar(login, size, cx).into_any_element(),
        _ => None,
    };
    if image.is_none() {
        // Drawing must not update what is being drawn; ask once this frame is done.
        let (url, view) = (url.to_owned(), window.current_view());
        window.defer(cx, move |_, cx| {
            store.update(cx, |this, _| {
                this.request(&url);
                this.waiting.insert(view);
            })
        });
    }
    match image {
        Some(image) => img(image)
            .size(px(size))
            .flex_none()
            .rounded_full()
            .into_any_element(),
        None => pages::avatar(login, size, cx).into_any_element(),
    }
}
