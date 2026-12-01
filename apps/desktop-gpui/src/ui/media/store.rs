//! Media bytes for the timeline: images an assistant's markdown points at and the images a user
//! message carries, read through the server's signed asset routes (`assets.createUrl`, then the
//! minted `/api/assets/…` URL) or straight from the web (`useAssetUrlState`, `AttachmentImage`).
//!
//! One worker thread fetches and decodes. Each picture is decoded once and shrunk there to the
//! largest size its tier draws, and kept as BGRA for the session within a byte budget.

use crate::client::ClientHandle;
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

/// Where a picture's bytes come from.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    /// An `AssetResource`, as its JSON.
    Asset(String),
    /// An `http(s)` URL, fetched as the browser would.
    Url(String),
}

impl Source {
    pub fn asset(resource: Value) -> Self {
        Source::Asset(resource.to_string())
    }
}

/// How large a picture is kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tier {
    /// Twice the timeline's largest box (`max-w-[30rem]`), so it stays sharp at 2x.
    Inline,
    /// The image viewer, up to the size it can zoom to.
    Full,
}

impl Tier {
    fn max_side(self) -> u32 {
        match self {
            Tier::Inline => 960,
            Tier::Full => 4096,
        }
    }
}

/// Why a picture cannot be shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    Unavailable,
    /// `missing-file-access`: the session may not read host files.
    MissingFileAccess,
}

#[derive(Clone)]
pub enum State {
    /// The size the server reported for it, when it has.
    Loading(Option<(u32, u32)>),
    Ready {
        image: Arc<RenderImage>,
        /// The picture's own pixel size, before shrinking.
        natural: (u32, u32),
    },
    Failed(Failure),
}

/// Kept decoded pictures, by their shrunk size.
const BUDGET_BYTES: usize = 96 * 1024 * 1024;

type Key = (Source, Tier);

pub struct Media {
    slots: HashMap<Key, State>,
    order: VecDeque<Key>,
    bytes: usize,
    waiting: HashSet<EntityId>,
    requests: async_channel::Sender<Key>,
    _results: Task<()>,
}

enum Reply {
    /// The size `assets.createUrl` reported, ahead of the bytes.
    Dimensions(Key, (u32, u32)),
    Done(Key, Result<(Arc<RenderImage>, (u32, u32)), Failure>),
}

struct Global(Entity<Media>);

impl gpui_kit::Global for Global {}

fn store(cx: &mut App) -> Entity<Media> {
    if let Some(global) = cx.try_global::<Global>() {
        return global.0.clone();
    }
    let client = crate::state::Stores::get(cx).client.clone();
    let (requests, inbox) = async_channel::unbounded::<Key>();
    let (done, results) = async_channel::unbounded::<Reply>();
    let _ = std::thread::Builder::new()
        .name("media".into())
        .spawn(move || fetch_loop(client, inbox, done));
    let entity = cx.new(|cx: &mut Context<Media>| Media {
        slots: HashMap::new(),
        order: VecDeque::new(),
        bytes: 0,
        waiting: HashSet::new(),
        requests,
        _results: cx.spawn(async move |this, cx| {
            while let Ok(reply) = results.recv().await {
                let _ = this.update(cx, |this, cx| {
                    match reply {
                        Reply::Dimensions(key, size) => {
                            if let Some(State::Loading(known)) = this.slots.get_mut(&key) {
                                *known = Some(size);
                            }
                        }
                        Reply::Done(key, result) => this.land(key, result),
                    }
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

fn image_bytes(image: &RenderImage) -> usize {
    let size = image.size(0);
    (size.width.0.max(0) as usize) * (size.height.0.max(0) as usize) * 4
}

impl Media {
    fn land(&mut self, key: Key, result: Result<(Arc<RenderImage>, (u32, u32)), Failure>) {
        if !self.slots.contains_key(&key) {
            return;
        }
        let state = match result {
            Ok((image, natural)) => {
                self.bytes += image_bytes(&image);
                State::Ready { image, natural }
            }
            Err(failure) => State::Failed(failure),
        };
        self.slots.insert(key, state);
        while self.bytes > BUDGET_BYTES && self.order.len() > 1 {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some(State::Ready { image, .. }) = self.slots.remove(&oldest) {
                self.bytes = self.bytes.saturating_sub(image_bytes(&image));
            }
        }
    }

    fn request(&mut self, key: Key) {
        if self.slots.contains_key(&key) {
            return;
        }
        self.slots.insert(key.clone(), State::Loading(None));
        self.order.push_back(key.clone());
        let _ = self.requests.try_send(key);
    }
}

/// The picture's state, asking for it the first time a frame draws it. `window`'s view is drawn
/// again when it changes.
pub fn image(source: &Source, tier: Tier, window: &mut Window, cx: &mut App) -> State {
    let store = store(cx);
    let key = (source.clone(), tier);
    let state = store.read(cx).slots.get(&key).cloned();
    let view = window.current_view();
    if !matches!(state, Some(State::Ready { .. } | State::Failed(_))) {
        // Drawing must not update what is being drawn; ask once this frame is done.
        window.defer(cx, move |_, cx| {
            store.update(cx, |this, _| {
                this.request(key);
                this.waiting.insert(view);
            })
        });
    }
    state.unwrap_or(State::Loading(None))
}

/// The URL a picture opens at outside the app: its own, or a freshly minted asset URL.
pub async fn open_url(source: &Source, client: &ClientHandle) -> Option<String> {
    open_url_with_revision(source, client).await.map(|(url, _)| url)
}

/// [`open_url`] with the file's revision, which servers that know it report for workspace
/// files (`fileRevision`).
pub async fn open_url_with_revision(source: &Source, client: &ClientHandle) -> Option<(String, Option<String>)> {
    match source {
        Source::Url(url) => Some((url.clone(), None)),
        Source::Asset(resource) => {
            let resource: Value = serde_json::from_str(resource).ok()?;
            let minted = mint(client, &resource).await.ok()?;
            Some((minted.url, minted.revision))
        }
    }
}

struct Minted {
    url: String,
    dimensions: Option<(u32, u32)>,
    revision: Option<String>,
}

async fn mint(client: &ClientHandle, resource: &Value) -> Result<Minted, Failure> {
    let reply = client
        .call_with_reply("assets.createUrl", json!({ "resource": resource }))
        .recv()
        .await;
    let value = match reply {
        Ok(Ok(value)) => value,
        Ok(Err(error)) => {
            // `AssetFileAccessRequiredError`: this connection cannot read host files.
            return Err(if error.contains("file access") || error.contains("filesystem:read") {
                Failure::MissingFileAccess
            } else {
                Failure::Unavailable
            });
        }
        Err(_) => return Err(Failure::Unavailable),
    };
    let relative = value
        .get("relativeUrl")
        .and_then(Value::as_str)
        .filter(|url| url.starts_with("/api/assets/"))
        .ok_or(Failure::Unavailable)?;
    let base = crate::backend::http_base().ok_or(Failure::Unavailable)?;
    let dimensions = value.get("imageDimensions").and_then(|d| {
        Some((
            d.get("width")?.as_u64()? as u32,
            d.get("height")?.as_u64()? as u32,
        ))
    });
    Ok(Minted {
        url: format!("{}{relative}", base.trim_end_matches('/')),
        dimensions,
        revision: value.get("fileRevision").and_then(Value::as_str).map(str::to_owned),
    })
}

fn fetch_loop(
    client: ClientHandle,
    inbox: async_channel::Receiver<Key>,
    done: async_channel::Sender<Reply>,
) {
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return;
    };
    let http = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .unwrap_or_default();
    // The server's own asset routes skip the environment's proxy, as `client::server_http` does.
    let server = reqwest::Client::builder()
        .no_proxy()
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .unwrap_or_default();
    runtime.block_on(async move {
        while let Ok(key) = inbox.recv().await {
            let (web, server, client, done) =
                (http.clone(), server.clone(), client.clone(), done.clone());
            tokio::spawn(async move {
                let result = async {
                    let (url, http) = match &key.0 {
                        Source::Url(url) => (url.clone(), web),
                        Source::Asset(resource) => {
                            let resource: Value =
                                serde_json::from_str(resource).map_err(|_| Failure::Unavailable)?;
                            let minted = mint(&client, &resource).await?;
                            if let Some(size) = minted.dimensions {
                                let _ = done.send(Reply::Dimensions(key.clone(), size)).await;
                            }
                            (minted.url, server)
                        }
                    };
                    let bytes = if url.starts_with("data:") {
                        data_url(&url).ok_or(Failure::Unavailable)?.into()
                    } else {
                        match http.get(&url).send().await {
                            Ok(response) if response.status().is_success() => {
                                response.bytes().await.map_err(|_| Failure::Unavailable)?
                            }
                            _ => return Err(Failure::Unavailable),
                        }
                    };
                    let tier = key.1;
                    tokio::task::spawn_blocking(move || decode(&bytes, tier.max_side()))
                        .await
                        .ok()
                        .flatten()
                        .ok_or(Failure::Unavailable)
                }
                .await;
                let _ = done.send(Reply::Done(key, result)).await;
            });
        }
    });
}

/// A `data:` URL's bytes (`data:image/png;base64,…`).
fn data_url(url: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    let (meta, payload) = url.strip_prefix("data:")?.split_once(',')?;
    if meta.ends_with(";base64") {
        base64::engine::general_purpose::STANDARD
            .decode(payload.trim())
            .ok()
    } else {
        Some(payload.as_bytes().to_vec())
    }
}

/// The picture shrunk to fit `max_side`, in the BGRA GPUI paints, and its own size.
pub fn decode(bytes: &[u8], max_side: u32) -> Option<(Arc<RenderImage>, (u32, u32))> {
    if looks_like_svg(bytes) {
        return super::super::markdown::rasterize_svg_image(bytes, max_side);
    }
    let decoded = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?
        .decode()
        .ok()?;
    let natural = (decoded.width(), decoded.height());
    let decoded = if natural.0 > max_side || natural.1 > max_side {
        decoded.resize(max_side, max_side, image::imageops::FilterType::Triangle)
    } else {
        decoded
    };
    let mut pixels = decoded.into_rgba8();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Some((
        Arc::new(RenderImage::new([image::Frame::new(pixels)])),
        natural,
    ))
}

fn looks_like_svg(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(512)];
    let text = String::from_utf8_lossy(head);
    let text = text.trim_start_matches('\u{feff}').trim_start();
    text.starts_with("<svg") || (text.starts_with("<?xml") && text.contains("<svg"))
}

#[cfg(test)]
mod tests {
    use super::{decode, looks_like_svg};

    #[test]
    fn pictures_shrink_to_their_tier_and_keep_their_size() {
        let mut png = Vec::new();
        image::RgbaImage::from_pixel(2000, 1000, image::Rgba([10, 20, 30, 255]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let (image, natural) = decode(&png, 960).unwrap();
        assert_eq!(natural, (2000, 1000));
        let size = image.size(0);
        assert_eq!((size.width.0, size.height.0), (960, 480));
        // BGRA.
        assert_eq!(&image.as_bytes(0).unwrap()[..4], &[30, 20, 10, 255]);
    }

    #[test]
    fn svg_is_recognized_by_its_markup() {
        assert!(looks_like_svg(b"<?xml version=\"1.0\"?>\n<svg xmlns=\"\"></svg>"));
        assert!(looks_like_svg(b"  <svg></svg>"));
        assert!(!looks_like_svg(b"\x89PNG"));
    }
}
