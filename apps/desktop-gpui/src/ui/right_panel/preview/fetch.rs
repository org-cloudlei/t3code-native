//! A file's bytes through `assets.createUrl` and the minted `/api/assets/…` URL
//! (`useAssetUrlState`, `readBoundedDocument`), fetched on one worker thread with its own
//! runtime, as the timeline's media store does.

use crate::client::ClientHandle;
use gpui_kit::App;
use serde_json::{Value, json};

/// `BINARY_PREVIEW_MAX_BYTES` (`ARCHIVE_MAX_BYTES`) and the documents' read cap.
pub const MAX_DOCUMENT: u64 = 256 * 1024 * 1024;
/// A save reads the whole file.
pub const MAX_DOWNLOAD: u64 = u64::MAX;

pub type Reply = async_channel::Receiver<Result<Vec<u8>, String>>;

enum Location {
    /// An `AssetResource`, through a minted asset URL.
    Asset(Value),
    /// An `http(s)` URL, fetched as the browser would.
    Web(String),
}

struct Request {
    location: Location,
    limit: u64,
    reply: async_channel::Sender<Result<Vec<u8>, String>>,
}

struct Global_(async_channel::Sender<Request>);

impl gpui_kit::Global for Global_ {}

fn sender(cx: &mut App) -> async_channel::Sender<Request> {
    if let Some(global) = cx.try_global::<Global_>() {
        return global.0.clone();
    }
    let client = crate::state::Stores::get(cx).client.clone();
    let (requests, inbox) = async_channel::unbounded::<Request>();
    let _ = std::thread::Builder::new()
        .name("file-preview".into())
        .spawn(move || run(client, inbox));
    cx.set_global(Global_(requests.clone()));
    requests
}

/// The file's bytes, refused past `limit` (`Font previews are limited to 10 MB.`).
pub fn bytes(resource: Value, limit: u64, cx: &mut App) -> Reply {
    request(Location::Asset(resource), limit, cx)
}

/// A web URL's bytes, refused past `limit`.
pub fn web_bytes(url: String, limit: u64, cx: &mut App) -> Reply {
    request(Location::Web(url), limit, cx)
}

fn request(location: Location, limit: u64, cx: &mut App) -> Reply {
    let (reply, result) = async_channel::bounded(1);
    let _ = sender(cx).try_send(Request {
        location,
        limit,
        reply,
    });
    result
}

/// A minted asset URL for `resource`, for opening it outside the app.
pub async fn url(client: &ClientHandle, resource: &Value) -> Result<String, String> {
    let reply = client
        .call_with_reply("assets.createUrl", json!({ "resource": resource }))
        .recv()
        .await;
    let value = match reply {
        Ok(Ok(value)) => value,
        Ok(Err(error)) => return Err(error),
        Err(_) => return Err("Reconnect to the environment and try again.".into()),
    };
    let relative = value
        .get("relativeUrl")
        .and_then(Value::as_str)
        .filter(|url| url.starts_with("/api/assets/"))
        .ok_or_else(|| "The file is unavailable.".to_owned())?;
    let base = crate::backend::http_base()
        .ok_or_else(|| "Reconnect to the environment and try again.".to_owned())?;
    Ok(format!("{}{relative}", base.trim_end_matches('/')))
}

fn run(client: ClientHandle, inbox: async_channel::Receiver<Request>) {
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return;
    };
    // Server assets only: like `client::server_http`, it ignores the environment's proxy.
    let http = reqwest::Client::builder()
        .no_proxy()
        .timeout(std::time::Duration::from_secs(120))
        .build()
        .unwrap_or_default();
    let web = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(120))
        .build()
        .unwrap_or_default();
    runtime.block_on(async move {
        while let Ok(request) = inbox.recv().await {
            let (http, web, client) = (http.clone(), web.clone(), client.clone());
            tokio::spawn(async move {
                let result = async {
                    let (url, http) = match &request.location {
                        Location::Asset(resource) => (url(&client, resource).await?, http),
                        Location::Web(url) => (url.clone(), web),
                    };
                    let mut response = http
                        .get(&url)
                        .send()
                        .await
                        .map_err(|_| "The file could not be loaded. Try again.".to_owned())?;
                    if !response.status().is_success() {
                        return Err("The file could not be loaded. Try again.".to_owned());
                    }
                    if response
                        .content_length()
                        .is_some_and(|length| length > request.limit)
                    {
                        return Err(too_large(request.limit));
                    }
                    let mut bytes = Vec::new();
                    while let Some(chunk) = response
                        .chunk()
                        .await
                        .map_err(|_| "The file could not be loaded. Try again.".to_owned())?
                    {
                        bytes.extend_from_slice(&chunk);
                        if bytes.len() as u64 > request.limit {
                            return Err(too_large(request.limit));
                        }
                    }
                    Ok(bytes)
                }
                .await;
                let _ = request.reply.send(result).await;
            });
        }
    });
}

fn too_large(limit: u64) -> String {
    format!(
        "Previews are limited to {}.",
        crate::model::file_preview::format_size(limit)
    )
}
