//! Live transcription over `/ws/voice` (`openSpeechStream` in
//! `client-runtime/src/voice-input/stream.ts`): a `start` frame with the options, audio in
//! chunks of at most a second with two awaiting acknowledgement, then `finish` once every chunk
//! is acknowledged.

use crate::i18n::t;
use super::speech::{STREAM_MAX_CHUNK_BYTES, STREAM_MAX_QUEUED_BYTES, TranscriptionOptions};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message;

const RESPONSE_TIMEOUT: Duration = Duration::from_secs(120);

/// `SpeechStreamText`: settled words, then the hypothesis still changing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Preview {
    pub committed: String,
    pub tentative: String,
}

#[derive(Debug, PartialEq)]
pub enum Out {
    Binary(Vec<u8>),
    Text(String),
    Preview(Preview),
    Finished(String),
    /// The stream ended with this message; `notify` reports it while recording.
    Failed { message: String, notify: bool },
    ArmTimer,
    ClearTimer,
    Close,
}

/// The protocol without a socket or a clock, so its ordering is testable.
pub struct Protocol {
    options: TranscriptionOptions,
    queue: VecDeque<Vec<u8>>,
    queued_bytes: usize,
    in_flight: VecDeque<usize>,
    in_flight_bytes: usize,
    finishing: bool,
    finish_sent: bool,
    closed: bool,
    ready: bool,
    revision: i64,
}

impl Protocol {
    pub fn new(options: TranscriptionOptions) -> Self {
        Self {
            options,
            queue: VecDeque::new(),
            queued_bytes: 0,
            in_flight: VecDeque::new(),
            in_flight_bytes: 0,
            finishing: false,
            finish_sent: false,
            closed: false,
            ready: false,
            revision: -1,
        }
    }

    pub fn is_closed(&self) -> bool {
        self.closed
    }

    pub fn fail(&mut self, message: &str, notify: bool, out: &mut Vec<Out>) {
        if self.closed {
            return;
        }
        self.closed = true;
        self.queue.clear();
        self.queued_bytes = 0;
        out.push(Out::ClearTimer);
        out.push(Out::Failed {
            message: message.to_owned(),
            notify,
        });
        out.push(Out::Close);
    }

    fn revoked(&mut self, out: &mut Vec<Out>) {
        self.fail(&t("Voice consent was revoked."), true, out);
    }

    fn pump(&mut self, can_send: bool, out: &mut Vec<Out>) {
        if !self.ready || self.closed || self.finish_sent {
            return;
        }
        if !can_send {
            return self.revoked(out);
        }
        while self.in_flight.len() < 2
            && let Some(chunk) = self.queue.pop_front()
        {
            self.in_flight.push_back(chunk.len());
            self.in_flight_bytes += chunk.len();
            self.queued_bytes -= chunk.len();
            out.push(Out::Binary(chunk));
            out.push(Out::ArmTimer);
        }
        if self.finishing && self.queue.is_empty() && self.in_flight.is_empty() {
            self.finish_sent = true;
            out.push(Out::Text(json!({"type": "finish"}).to_string()));
            out.push(Out::ArmTimer);
        }
    }

    pub fn opened(&mut self, can_send: bool, out: &mut Vec<Out>) {
        if !can_send {
            return self.revoked(out);
        }
        if !self.closed {
            out.push(Out::Text(
                json!({"type": "start", "options": self.options}).to_string(),
            ));
        }
    }

    pub fn message(&mut self, data: &str, can_send: bool, out: &mut Vec<Out>) {
        if self.closed {
            return;
        }
        if !can_send {
            return self.revoked(out);
        }
        let unexpected = &t("Unexpected speech stream response.");
        let Ok(message) = serde_json::from_str::<Value>(data) else {
            return self.fail(&t("Invalid speech stream response."), true, out);
        };
        match message.get("type").and_then(Value::as_str) {
            Some("ready") => {
                if self.ready {
                    return self.fail(unexpected, true, out);
                }
                self.ready = true;
                out.push(Out::ClearTimer);
                self.pump(can_send, out);
            }
            Some("update") => {
                let Some(revision) = message.get("revision").and_then(Value::as_i64) else {
                    return self.fail(&t("Invalid speech stream response."), true, out);
                };
                if self.in_flight.is_empty() || revision < self.revision {
                    return self.fail(unexpected, true, out);
                }
                self.revision = revision;
                if let Some(bytes) = self.in_flight.pop_front() {
                    self.in_flight_bytes -= bytes;
                }
                out.push(Out::ClearTimer);
                if let Some(text) = message.get("text").filter(|t| !t.is_null()) {
                    let field = |key: &str| text.get(key).and_then(Value::as_str).unwrap_or_default().to_owned();
                    out.push(Out::Preview(Preview {
                        committed: field("committed"),
                        tentative: field("tentative"),
                    }));
                }
                self.pump(can_send, out);
                if !self.in_flight.is_empty() {
                    out.push(Out::ArmTimer);
                }
            }
            Some("finished") => {
                if !self.finish_sent {
                    return self.fail(unexpected, true, out);
                }
                self.closed = true;
                self.queue.clear();
                self.queued_bytes = 0;
                out.push(Out::ClearTimer);
                let text = message.get("text").and_then(Value::as_str).unwrap_or_default();
                out.push(Out::Finished(text.to_owned()));
                out.push(Out::Close);
            }
            Some("error") => {
                let text = message.get("message").and_then(Value::as_str).unwrap_or_default();
                self.fail(text, true, out);
            }
            _ => self.fail(&t("Invalid speech stream response."), true, out),
        }
    }

    pub fn feed(&mut self, pcm: &[f32], can_send: bool, out: &mut Vec<Out>) {
        if self.closed || self.finishing {
            return;
        }
        let bytes = super::speech::pcm_bytes(pcm);
        if self.queued_bytes + self.in_flight_bytes + bytes.len() > STREAM_MAX_QUEUED_BYTES {
            return self.fail(&t("Voice recordings are limited to five minutes."), true, out);
        }
        let mut offset = 0;
        while offset < bytes.len() {
            if let Some(tail) = self.queue.back_mut()
                && tail.len() < STREAM_MAX_CHUNK_BYTES
            {
                let appended = (STREAM_MAX_CHUNK_BYTES - tail.len()).min(bytes.len() - offset);
                tail.extend_from_slice(&bytes[offset..offset + appended]);
                self.queued_bytes += appended;
                offset += appended;
                continue;
            }
            let end = (offset + STREAM_MAX_CHUNK_BYTES).min(bytes.len());
            self.queue.push_back(bytes[offset..end].to_vec());
            self.queued_bytes += end - offset;
            offset = end;
        }
        self.pump(can_send, out);
    }

    pub fn finish(&mut self, can_send: bool, out: &mut Vec<Out>) {
        self.finishing = true;
        self.pump(can_send, out);
    }
}

pub enum Input {
    Feed(Vec<f32>),
    Finish,
    Cancel,
}

pub enum Output {
    Preview(Preview),
    /// Reported while recording: the controller stops with this message.
    Error(String),
    Final(Result<String, String>),
}

/// A live stream's handle on the UI side. Dropping it cancels the stream.
pub struct LiveStream {
    pub input: async_channel::Sender<Input>,
    pub output: async_channel::Receiver<Output>,
}

impl Drop for LiveStream {
    fn drop(&mut self) {
        let _ = self.input.try_send(Input::Cancel);
    }
}

/// Opens the socket on the client's runtime. `consent` turning false stops sending.
pub fn open(
    client: &crate::client::ClientHandle,
    url: String,
    options: TranscriptionOptions,
    consent: Arc<AtomicBool>,
) -> LiveStream {
    let (input_tx, input) = async_channel::unbounded();
    let (output, output_rx) = async_channel::unbounded();
    let _ = client.spawn(drive(url, options, consent, input, output));
    LiveStream {
        input: input_tx,
        output: output_rx,
    }
}

pub(super) async fn drive(
    url: String,
    options: TranscriptionOptions,
    consent: Arc<AtomicBool>,
    input: async_channel::Receiver<Input>,
    output: async_channel::Sender<Output>,
) {
    let mut protocol = Protocol::new(options);
    let can_send = || consent.load(Ordering::Acquire);
    let deadline = tokio::time::sleep(RESPONSE_TIMEOUT);
    tokio::pin!(deadline);
    let mut armed = true;
    let mut out = Vec::new();
    let connect = tokio_tungstenite::connect_async(url.as_str());
    tokio::pin!(connect);
    let socket = loop {
        tokio::select! {
            connected = &mut connect => match connected {
                Ok((socket, _)) => break Some(socket),
                Err(_) => {
                    protocol.fail(&t("Could not connect to live transcription."), true, &mut out);
                    break None;
                }
            },
            message = input.recv() => match message {
                Ok(Input::Feed(pcm)) => protocol.feed(&pcm, can_send(), &mut out),
                Ok(Input::Finish) => protocol.finish(can_send(), &mut out),
                Ok(Input::Cancel) | Err(_) => {
                    protocol.fail(&t("Voice transcription was cancelled."), false, &mut out);
                    break None;
                }
            },
            _ = &mut deadline, if armed => {
                protocol.fail(&t("Live transcription stopped responding."), true, &mut out);
                break None;
            }
        }
        if protocol.is_closed() {
            break None;
        }
    };
    let Some(socket) = socket else {
        report(&mut out, &output, &mut armed, &mut deadline).await;
        return;
    };
    let (mut sink, mut stream) = socket.split();
    protocol.opened(can_send(), &mut out);
    loop {
        for item in std::mem::take(&mut out) {
            match item {
                Out::Binary(bytes) => {
                    if sink.send(Message::binary(bytes)).await.is_err() {
                        protocol.fail(&t("Could not send microphone audio."), true, &mut out);
                    }
                }
                Out::Text(text) => {
                    if sink.send(Message::text(text)).await.is_err() {
                        protocol.fail(&t("Could not send microphone audio."), true, &mut out);
                    }
                }
                Out::Close => {
                    let _ = sink.close().await;
                }
                other => report_one(other, &output, &mut armed, &mut deadline),
            }
        }
        if protocol.is_closed() && out.is_empty() {
            return;
        }
        if !out.is_empty() {
            continue;
        }
        tokio::select! {
            message = stream.next() => match message {
                Some(Ok(Message::Text(text))) => protocol.message(text.as_str(), can_send(), &mut out),
                Some(Ok(Message::Close(_))) | None => protocol.fail(
                    &t("The voice connection closed. Please record again."),
                    true,
                    &mut out,
                ),
                Some(Ok(_)) => {}
                Some(Err(_)) => protocol.fail(&t("Could not connect to live transcription."), true, &mut out),
            },
            message = input.recv() => match message {
                Ok(Input::Feed(pcm)) => protocol.feed(&pcm, can_send(), &mut out),
                Ok(Input::Finish) => protocol.finish(can_send(), &mut out),
                Ok(Input::Cancel) | Err(_) => protocol.fail(&t("Voice transcription was cancelled."), false, &mut out),
            },
            _ = &mut deadline, if armed => protocol.fail(&t("Live transcription stopped responding."), true, &mut out),
        }
    }
}

fn report_one(
    item: Out,
    output: &async_channel::Sender<Output>,
    armed: &mut bool,
    deadline: &mut std::pin::Pin<&mut tokio::time::Sleep>,
) {
    match item {
        Out::Preview(preview) => {
            let _ = output.try_send(Output::Preview(preview));
        }
        Out::Finished(text) => {
            let _ = output.try_send(Output::Final(Ok(text)));
        }
        Out::Failed { message, notify } => {
            if notify {
                let _ = output.try_send(Output::Error(message.clone()));
            }
            let _ = output.try_send(Output::Final(Err(message)));
        }
        Out::ArmTimer => {
            *armed = true;
            deadline
                .as_mut()
                .reset(tokio::time::Instant::now() + RESPONSE_TIMEOUT);
        }
        Out::ClearTimer => *armed = false,
        Out::Binary(_) | Out::Text(_) | Out::Close => {}
    }
}

async fn report(
    out: &mut Vec<Out>,
    output: &async_channel::Sender<Output>,
    armed: &mut bool,
    deadline: &mut std::pin::Pin<&mut tokio::time::Sleep>,
) {
    for item in std::mem::take(out) {
        report_one(item, output, armed, deadline);
    }
}

/// `getEnvironmentSpeechStreamUrl`: the socket beside the environment's origin, its ticket in
/// the query.
pub fn stream_url(http_base: &str, ticket: &str) -> Option<String> {
    let mut url = url::Url::parse(http_base).ok()?;
    url.set_path(super::speech::SPEECH_STREAM_PATH);
    url.set_query(None);
    url.set_fragment(None);
    let scheme = if url.scheme() == "https" { "wss" } else { "ws" };
    url.set_scheme(scheme).ok()?;
    url.query_pairs_mut().append_pair("wsTicket", ticket);
    Some(url.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sent(out: &[Out]) -> Vec<&Out> {
        out.iter().filter(|o| matches!(o, Out::Binary(_) | Out::Text(_))).collect()
    }

    fn connect(buffered: Option<&[f32]>) -> (Protocol, Vec<Out>) {
        let mut protocol = Protocol::new(TranscriptionOptions::default());
        let mut out = Vec::new();
        protocol.opened(true, &mut out);
        let start: Value = match &out[0] {
            Out::Text(text) => serde_json::from_str(text).unwrap(),
            other => panic!("{other:?}"),
        };
        assert_eq!(start["type"], "start");
        assert_eq!(start["options"]["speechLanguage"], "auto");
        out.clear();
        if let Some(buffered) = buffered {
            protocol.feed(buffered, true, &mut out);
            assert!(sent(&out).is_empty());
        }
        protocol.message(r#"{"type":"ready"}"#, true, &mut out);
        (protocol, out)
    }

    #[test]
    fn ordered_pcm_drains_before_finish_and_hypotheses_replace_each_other() {
        let (mut protocol, mut out) = connect(Some(&[0.1]));
        protocol.feed(&[0.2], true, &mut out);
        protocol.finish(true, &mut out);
        assert_eq!(sent(&out).len(), 2);
        assert_eq!(out.iter().filter(|o| matches!(o, Out::Binary(b) if *b == 0.2f32.to_le_bytes())).count(), 1);
        protocol.message(r#"{"type":"update","revision":1,"text":{"committed":"hello ","tentative":"were"}}"#, true, &mut out);
        assert_eq!(sent(&out).len(), 2);
        protocol.message(r#"{"type":"update","revision":2,"text":{"committed":"hello ","tentative":"world"}}"#, true, &mut out);
        assert_eq!(sent(&out)[2], &Out::Text(r#"{"type":"finish"}"#.into()));
        let previews: Vec<&Out> = out.iter().filter(|o| matches!(o, Out::Preview(_))).collect();
        assert_eq!(
            previews,
            [
                &Out::Preview(Preview { committed: "hello ".into(), tentative: "were".into() }),
                &Out::Preview(Preview { committed: "hello ".into(), tentative: "world".into() }),
            ]
        );
        protocol.message(r#"{"type":"finished","text":"hello world"}"#, true, &mut out);
        assert!(out.contains(&Out::Finished("hello world".into())));
        assert_eq!(out.last(), Some(&Out::Close));
    }

    #[test]
    fn recordings_past_the_limit_fail_without_sending() {
        let (mut protocol, mut out) = connect(None);
        protocol.feed(&vec![0.; STREAM_MAX_QUEUED_BYTES / 4 + 1], true, &mut out);
        assert!(out.iter().any(|o| matches!(o, Out::Failed { message, notify: true } if message.contains("limited to five minutes"))));
        assert!(sent(&out).is_empty());
        assert_eq!(out.last(), Some(&Out::Close));
    }

    #[test]
    fn queued_frames_stop_after_cancel_or_revoked_consent() {
        for cancel in [true, false] {
            let (mut protocol, mut out) = connect(None);
            for sample in [0.1, 0.2, 0.3] {
                protocol.feed(&[sample], true, &mut out);
            }
            if cancel {
                protocol.fail("Voice transcription was cancelled.", false, &mut out);
            }
            protocol.message(r#"{"type":"update","revision":1,"text":{"committed":"late","tentative":""}}"#, false, &mut out);
            assert_eq!(sent(&out).len(), 2);
            assert!(!out.iter().any(|o| matches!(o, Out::Preview(_))));
            let failure = out.iter().find_map(|o| match o {
                Out::Failed { message, .. } => Some(message.clone()),
                _ => None,
            });
            assert!(failure.unwrap().contains(if cancel { "cancelled" } else { "revoked" }));
        }
    }

    #[test]
    fn chunks_merge_up_to_a_second_of_audio() {
        let (mut protocol, mut out) = connect(None);
        protocol.feed(&vec![0.; 16_000], true, &mut out);
        protocol.feed(&vec![0.; 16_000], true, &mut out);
        protocol.feed(&vec![0.; 8_000], true, &mut out);
        protocol.feed(&vec![0.; 8_000], true, &mut out);
        assert_eq!(sent(&out).len(), 2);
        protocol.message(r#"{"type":"update","revision":0,"text":null}"#, true, &mut out);
        let sizes: Vec<usize> = out
            .iter()
            .filter_map(|o| match o {
                Out::Binary(bytes) => Some(bytes.len()),
                _ => None,
            })
            .collect();
        assert_eq!(sizes, [64_000, 64_000, 64_000]);
    }

    #[test]
    fn out_of_order_updates_fail() {
        let (mut protocol, mut out) = connect(None);
        protocol.message(r#"{"type":"update","revision":1,"text":null}"#, true, &mut out);
        assert!(out.iter().any(|o| matches!(o, Out::Failed { message, .. } if message == "Unexpected speech stream response.")));
    }

    #[test]
    fn stream_urls_swap_the_scheme_and_carry_the_ticket() {
        assert_eq!(
            stream_url("https://host.example/app/", "t k").as_deref(),
            Some("wss://host.example/ws/voice?wsTicket=t+k")
        );
        assert_eq!(
            stream_url("http://127.0.0.1:3773", "abc").as_deref(),
            Some("ws://127.0.0.1:3773/ws/voice?wsTicket=abc")
        );
    }
}
