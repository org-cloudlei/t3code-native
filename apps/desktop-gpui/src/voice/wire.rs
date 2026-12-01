//! The environment's voice routes (`client-runtime/src/voice-input/environment.ts`), each sent
//! with the environment's credential through `Command::Raw`.

use super::speech::{
    CloudProvider, SpeechModel, SpeechStatus, TranscriptionOptions, encode_pcm_request, models_from,
};
use crate::client::{ClientHandle, RawBody};
use serde_json::{Value, json};
use std::time::Duration;

const REQUEST: Duration = Duration::from_secs(30);
/// `INFERENCE_OR_DOWNLOAD_TIMEOUT_MS`.
const LONG: Duration = Duration::from_secs(30 * 60);
const CLOUD_TRANSCRIBE: Duration = Duration::from_secs(130);

#[derive(Clone, Debug, PartialEq)]
pub struct HttpError {
    pub status: u16,
    pub body: Value,
}

impl HttpError {
    fn tag(&self) -> Option<&str> {
        self.body.get("_tag").and_then(Value::as_str)
    }

    /// The message a toast shows (`thrownErrorMessage`).
    pub fn message(&self) -> String {
        if let Some(message) = self.cloud_message() {
            return message;
        }
        ["message", "detail"]
            .iter()
            .find_map(|key| self.body.get(*key).and_then(Value::as_str))
            .filter(|message| !message.trim().is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("Request failed ({})", self.status))
    }

    /// `CloudSpeechError.message`, when the environment answered with one.
    pub fn cloud_message(&self) -> Option<String> {
        if self.tag() != Some("CloudSpeechError") {
            return None;
        }
        let provider = CloudProvider::parse(self.body.get("provider")?.as_str()?)?;
        Some(provider.error_message(self.body.get("reason")?.as_str()?))
    }

    /// `EnvironmentInternalError.detail`: a reason safe to show.
    pub fn internal_detail(&self) -> Option<String> {
        (self.tag() == Some("EnvironmentInternalError"))
            .then(|| self.body.get("detail")?.as_str().map(str::to_owned))
            .flatten()
    }
}

pub type Reply = Result<Value, HttpError>;

async fn send(
    client: &ClientHandle,
    method: &'static str,
    path: String,
    body: RawBody,
    timeout: Duration,
) -> Reply {
    match client.raw(method, path, body, timeout).recv().await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err((status, body))) => Err(HttpError { status, body }),
        Err(_) => Err(HttpError {
            status: 0,
            body: json!({"message": "Not connected"}),
        }),
    }
}

fn decode<T>(reply: Reply, parse: impl FnOnce(&Value) -> Option<T>) -> Result<T, HttpError> {
    let value = reply?;
    parse(&value).ok_or(HttpError {
        status: 200,
        body: json!({"message": "Invalid response from the environment."}),
    })
}

pub async fn status(client: &ClientHandle) -> Result<SpeechStatus, HttpError> {
    decode(
        send(client, "GET", "/api/voice/status".into(), RawBody::None, REQUEST).await,
        SpeechStatus::from_value,
    )
}

pub async fn models(client: &ClientHandle, benchmarks: bool) -> Result<Vec<SpeechModel>, HttpError> {
    let path = if benchmarks {
        "/api/voice/models?benchmarks=1"
    } else {
        "/api/voice/models"
    };
    decode(
        send(client, "GET", path.into(), RawBody::None, REQUEST).await,
        |v| Some(models_from(v)),
    )
}

/// What a download came back with: the catalog, and whether it was cancelled.
pub struct Download {
    pub models: Vec<SpeechModel>,
    pub cancelled: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DownloadOutcome {
    Incomplete,
    AlreadySelected,
    NeedsSelection,
}

/// `getSpeechModelDownloadOutcome`.
pub fn download_outcome(download: &Download, model_id: &str) -> DownloadOutcome {
    if download.cancelled {
        return DownloadOutcome::Incomplete;
    }
    match download.models.iter().find(|m| m.id == model_id) {
        Some(model) if model.state == super::speech::ModelState::Installed => {
            if model.active {
                DownloadOutcome::AlreadySelected
            } else {
                DownloadOutcome::NeedsSelection
            }
        }
        _ => DownloadOutcome::Incomplete,
    }
}

pub async fn download(client: &ClientHandle, model_id: &str) -> Result<Download, HttpError> {
    decode(
        send(
            client,
            "POST",
            "/api/voice/models/download".into(),
            RawBody::Json(json!({"modelId": model_id})),
            LONG,
        )
        .await,
        |v| {
            Some(Download {
                models: models_from(v),
                cancelled: v.get("cancelled").and_then(Value::as_bool).unwrap_or(false),
            })
        },
    )
}

/// `select`, `cancel` and `remove`, which answer with the catalog.
pub async fn model_action(client: &ClientHandle, action: &str, model_id: &str) -> Reply {
    send(
        client,
        "POST",
        format!("/api/voice/models/{action}"),
        RawBody::Json(json!({"modelId": model_id})),
        REQUEST,
    )
    .await
}

pub async fn link_models(client: &ClientHandle, path: &str) -> Reply {
    send(
        client,
        "POST",
        "/api/voice/models/link".into(),
        RawBody::Json(json!({"path": path})),
        LONG,
    )
    .await
}

pub async fn set_acceleration(client: &ClientHandle, acceleration: &str) -> Reply {
    send(
        client,
        "POST",
        "/api/voice/acceleration".into(),
        RawBody::Json(json!({"acceleration": acceleration})),
        REQUEST,
    )
    .await
}

pub async fn set_unload_timeout(client: &ClientHandle, timeout: &str) -> Reply {
    send(
        client,
        "POST",
        "/api/voice/model-unload-timeout".into(),
        RawBody::Json(json!({"timeout": timeout})),
        REQUEST,
    )
    .await
}

pub async fn transcribe(
    client: &ClientHandle,
    pcm: &[f32],
    options: &TranscriptionOptions,
) -> Result<String, HttpError> {
    let body = encode_pcm_request(pcm, options).map_err(|message| HttpError {
        status: 0,
        body: json!({ "message": message }),
    })?;
    decode(
        send(client, "POST", "/api/voice/transcribe".into(), RawBody::Bytes(body), LONG).await,
        |v| v.get("text")?.as_str().map(str::to_owned),
    )
}

pub async fn transcribe_cloud(
    client: &ClientHandle,
    provider: CloudProvider,
    model: Option<&str>,
    pcm: &[f32],
    options: &TranscriptionOptions,
) -> Result<String, HttpError> {
    let body = encode_pcm_request(pcm, options).map_err(|message| HttpError {
        status: 0,
        body: json!({ "message": message }),
    })?;
    let mut path = format!("/api/voice/cloud/{}/transcribe", provider.id());
    if let Some(model) = model {
        path.push_str("?model=");
        path.push_str(&url::form_urlencoded::byte_serialize(model.as_bytes()).collect::<String>());
    }
    decode(
        send(client, "POST", path, RawBody::Bytes(body), CLOUD_TRANSCRIBE).await,
        |v| v.get("text")?.as_str().map(str::to_owned),
    )
}

/// `CloudSpeechKeys`: which providers have a key saved. OpenRouter is missing on older servers.
pub async fn cloud_keys(client: &ClientHandle) -> Result<Value, HttpError> {
    send(client, "GET", "/api/voice/cloud/keys".into(), RawBody::None, REQUEST).await
}

pub async fn set_cloud_key(client: &ClientHandle, provider: CloudProvider, key: Value) -> Reply {
    send(
        client,
        "POST",
        format!("/api/voice/cloud/{}/key", provider.id()),
        RawBody::Json(json!({ "key": key })),
        REQUEST,
    )
    .await
}

/// OpenRouter's transcription models, as (id, name).
pub async fn cloud_models(client: &ClientHandle) -> Result<Vec<(String, String)>, HttpError> {
    decode(
        send(client, "GET", "/api/voice/cloud/openrouter/models".into(), RawBody::None, REQUEST)
            .await,
        |v| {
            Some(
                v.get("models")?
                    .as_array()?
                    .iter()
                    .filter_map(|m| {
                        Some((m.get("id")?.as_str()?.to_owned(), m.get("name")?.as_str()?.to_owned()))
                    })
                    .collect(),
            )
        },
    )
}

pub async fn post_process(
    client: &ClientHandle,
    transcript: &str,
    draft: Value,
    options: Value,
) -> Result<String, HttpError> {
    decode(
        send(
            client,
            "POST",
            "/api/voice/post-process".into(),
            RawBody::Json(json!({"transcript": transcript, "draft": draft, "options": options})),
            LONG,
        )
        .await,
        |v| v.get("text")?.as_str().map(str::to_owned),
    )
}

/// `webSocketTicketFor({ use: "media" })`: a short-lived ticket that stands in for the
/// environment's credential on sockets and media requests, which can't carry its headers.
pub async fn media_ticket(client: &ClientHandle) -> Result<String, HttpError> {
    decode(
        send(
            client,
            "POST",
            "/api/auth/websocket-ticket/media".into(),
            RawBody::None,
            REQUEST,
        )
        .await,
        |v| v.get("ticket")?.as_str().map(str::to_owned),
    )
}

/// The speech socket's URL, with a media ticket.
pub async fn stream_url(client: &ClientHandle) -> Result<String, HttpError> {
    let ticket = media_ticket(client).await?;
    let base = client.origin().recv().await.map_err(|_| HttpError {
        status: 0,
        body: json!({"message": "Not connected"}),
    })?;
    super::stream::stream_url(&base, &ticket).ok_or(HttpError {
        status: 0,
        body: json!({"message": "Invalid environment address."}),
    })
}

/// `cleanupContext`: up to 1 024 UTF-16 units either side of the selection, which the server
/// reads in JavaScript string offsets.
pub fn cleanup_context(text: &str, selection: (usize, usize)) -> Value {
    let limit = 1_024;
    let utf16 = |byte: usize| text[..byte.min(text.len())].encode_utf16().count();
    let units: Vec<u16> = text.encode_utf16().collect();
    let (start, end) = (
        utf16(floor_boundary(text, selection.0)),
        utf16(floor_boundary(text, selection.1)),
    );
    let start = start.min(units.len());
    let end = end.clamp(start, units.len());
    let before = &units[start.saturating_sub(limit)..start];
    let selected = &units[start..end.min(start + limit)];
    let after = &units[end..(end + limit).min(units.len())];
    let joined: Vec<u16> = [before, selected, after].concat();
    json!({
        "text": String::from_utf16_lossy(&joined),
        "selection": {"start": before.len(), "end": before.len() + selected.len()},
    })
}

fn floor_boundary(text: &str, byte: usize) -> usize {
    let mut byte = byte.min(text.len());
    while !text.is_char_boundary(byte) {
        byte -= 1;
    }
    byte
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cloud_errors_carry_the_contract_message() {
        let error = HttpError {
            status: 422,
            body: json!({"_tag": "CloudSpeechError", "provider": "xai", "reason": "missing-key"}),
        };
        assert_eq!(error.message(), "Add your xAI API key in Settings → Voice.");
        let internal = HttpError {
            status: 500,
            body: json!({"_tag": "EnvironmentInternalError", "detail": "No provider."}),
        };
        assert_eq!(internal.internal_detail().as_deref(), Some("No provider."));
        assert_eq!(HttpError { status: 404, body: Value::Null }.message(), "Request failed (404)");
    }

    #[test]
    fn cleanup_context_counts_javascript_units() {
        let context = cleanup_context("ab🧪cd", (6, 6));
        assert_eq!(context, json!({"text": "ab🧪cd", "selection": {"start": 4, "end": 4}}));
        let long = "x".repeat(3_000);
        let context = cleanup_context(&long, (1_500, 1_600));
        assert_eq!(context["selection"], json!({"start": 1_024, "end": 1_124}));
        assert_eq!(context["text"].as_str().unwrap().len(), 1_024 + 100 + 1_024);
    }

    #[test]
    fn download_outcomes_follow_the_catalog() {
        let model = |active| {
            SpeechModel::from_value(&json!({"id": "m", "state": "installed", "active": active})).unwrap()
        };
        let done = |active, cancelled| Download { models: vec![model(active)], cancelled };
        assert_eq!(download_outcome(&done(false, false), "m"), DownloadOutcome::NeedsSelection);
        assert_eq!(download_outcome(&done(true, false), "m"), DownloadOutcome::AlreadySelected);
        assert_eq!(download_outcome(&done(true, true), "m"), DownloadOutcome::Incomplete);
        assert_eq!(download_outcome(&done(true, false), "other"), DownloadOutcome::Incomplete);
    }
}
