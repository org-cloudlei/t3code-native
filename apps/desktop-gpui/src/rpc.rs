//! Effect RPC over WebSocket with `RpcSerialization.layerJson`
//! (`.repos/effect/packages/effect/src/rpc/RpcMessage.ts`) and the server's frame parts
//! (`packages/shared/src/socketFrameParts.ts`).

use anyhow::{Context, Result, anyhow};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;

const FRAME_PART_PREFIX: char = '\u{1e}';
const PING_INTERVAL: Duration = Duration::from_secs(5);

pub enum StreamEvent {
    Item(Value),
    End(Result<()>),
}

enum Pending {
    Unary(oneshot::Sender<Result<Value>>),
    Stream(mpsc::UnboundedSender<StreamEvent>),
}

#[derive(Clone)]
pub struct RpcClient {
    next_id: Arc<AtomicU64>,
    pending: Arc<Mutex<HashMap<u64, Pending>>>,
    out: mpsc::UnboundedSender<Value>,
}

/// Reassembles server frames: every part but the last starts with U+001E.
#[derive(Default)]
pub struct FrameJoiner {
    buffer: String,
}

impl FrameJoiner {
    pub fn push(&mut self, frame: &str) -> Option<String> {
        if let Some(part) = frame.strip_prefix(FRAME_PART_PREFIX) {
            self.buffer.push_str(part);
            return None;
        }
        if self.buffer.is_empty() {
            return Some(frame.to_owned());
        }
        self.buffer.push_str(frame);
        Some(std::mem::take(&mut self.buffer))
    }
}

/// One frame holds a message or an array of messages.
pub fn decode_messages(text: &str) -> Result<Vec<Value>> {
    Ok(match serde_json::from_str::<Value>(text)? {
        Value::Array(items) => items,
        other => vec![other],
    })
}

fn exit_result(exit: &Value) -> Result<Value> {
    match exit.get("_tag").and_then(Value::as_str) {
        Some("Success") => Ok(exit.get("value").cloned().unwrap_or(Value::Null)),
        _ => Err(anyhow!(
            "rpc failure: {}",
            exit.get("cause").unwrap_or(exit)
        )),
    }
}

impl RpcClient {
    pub async fn connect(url: &str) -> Result<(Self, oneshot::Receiver<()>)> {
        let (socket, _) = tokio_tungstenite::connect_async(url)
            .await
            .context("websocket connect")?;
        let (mut sink, mut source) = socket.split();
        let (out, mut out_rx) = mpsc::unbounded_channel::<Value>();
        let pending: Arc<Mutex<HashMap<u64, Pending>>> = Arc::default();
        let (closed_tx, closed_rx) = oneshot::channel();

        tokio::spawn(async move {
            let mut ping = tokio::time::interval(PING_INTERVAL);
            loop {
                let message = tokio::select! {
                    Some(message) = out_rx.recv() => message,
                    _ = ping.tick() => json!({"_tag": "Ping"}),
                    else => break,
                };
                if sink.send(Message::text(message.to_string())).await.is_err() {
                    break;
                }
            }
        });

        let reader_pending = pending.clone();
        let ack_out = out.clone();
        tokio::spawn(async move {
            let mut joiner = FrameJoiner::default();
            while let Some(Ok(frame)) = source.next().await {
                let Message::Text(text) = frame else { continue };
                let Some(text) = joiner.push(&text) else {
                    continue;
                };
                let Ok(messages) = decode_messages(&text) else {
                    continue;
                };
                for message in messages {
                    dispatch(&reader_pending, &ack_out, message);
                }
            }
            let drained: Vec<Pending> = reader_pending
                .lock()
                .unwrap()
                .drain()
                .map(|(_, p)| p)
                .collect();
            for pending in drained {
                match pending {
                    Pending::Unary(tx) => {
                        let _ = tx.send(Err(anyhow!("socket closed")));
                    }
                    Pending::Stream(tx) => {
                        let _ = tx.send(StreamEvent::End(Err(anyhow!("socket closed"))));
                    }
                }
            }
            let _ = closed_tx.send(());
        });

        Ok((
            Self {
                next_id: Arc::new(AtomicU64::new(1)),
                pending,
                out,
            },
            closed_rx,
        ))
    }

    fn send_request(&self, tag: &str, payload: Value, pending: Pending) -> u64 {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        self.pending.lock().unwrap().insert(id, pending);
        let _ = self.out.send(json!({
            "_tag": "Request",
            "id": id,
            "tag": tag,
            "payload": payload,
            "headers": [],
        }));
        id
    }

    /// Sends now and returns the reply future, so callers that spawn the wait keep their
    /// requests in send order (terminal keystrokes depend on it).
    pub fn start_call(
        &self,
        tag: &str,
        payload: Value,
    ) -> impl std::future::Future<Output = Result<Value>> + use<> {
        let (tx, rx) = oneshot::channel();
        self.send_request(tag, payload, Pending::Unary(tx));
        async move { rx.await.context("rpc dropped")? }
    }

    pub fn subscribe(&self, tag: &str, payload: Value) -> mpsc::UnboundedReceiver<StreamEvent> {
        let (tx, rx) = mpsc::unbounded_channel();
        self.send_request(tag, payload, Pending::Stream(tx));
        rx
    }
}

fn dispatch(
    pending: &Mutex<HashMap<u64, Pending>>,
    out: &mpsc::UnboundedSender<Value>,
    message: Value,
) {
    let Some(id) = message.get("requestId").and_then(request_id) else {
        return;
    };
    match message.get("_tag").and_then(Value::as_str) {
        Some("Chunk") => {
            let map = pending.lock().unwrap();
            if let Some(Pending::Stream(tx)) = map.get(&id) {
                if let Some(Value::Array(values)) = message.get("values") {
                    for value in values {
                        let _ = tx.send(StreamEvent::Item(value.clone()));
                    }
                }
                // The server holds further chunks until each one is acknowledged.
                let _ = out.send(json!({"_tag": "Ack", "requestId": id}));
            }
        }
        Some("Exit") => {
            let result = exit_result(message.get("exit").unwrap_or(&Value::Null));
            match pending.lock().unwrap().remove(&id) {
                Some(Pending::Unary(tx)) => {
                    let _ = tx.send(result);
                }
                Some(Pending::Stream(tx)) => {
                    let _ = tx.send(StreamEvent::End(result.map(|_| ())));
                }
                None => {}
            }
        }
        _ => {}
    }
}

/// Effect encodes request ids as numbers or numeric strings depending on size.
fn request_id(value: &Value) -> Option<u64> {
    value.as_u64().or_else(|| value.as_str()?.parse().ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_frame_parts() {
        let mut joiner = FrameJoiner::default();
        assert_eq!(joiner.push("{\"a\":1}").as_deref(), Some("{\"a\":1}"));
        assert_eq!(joiner.push("\u{1e}{\"a\""), None);
        assert_eq!(joiner.push("\u{1e}:"), None);
        assert_eq!(joiner.push("2}").as_deref(), Some("{\"a\":2}"));
    }

    #[test]
    fn decodes_single_and_batched_messages() {
        assert_eq!(decode_messages("{\"_tag\":\"Pong\"}").unwrap().len(), 1);
        assert_eq!(
            decode_messages("[{\"_tag\":\"Pong\"},{\"_tag\":\"Pong\"}]")
                .unwrap()
                .len(),
            2
        );
    }

    #[test]
    fn chunk_acks_and_exit_ends_stream() {
        let pending = Mutex::new(HashMap::new());
        let (out, mut out_rx) = mpsc::unbounded_channel();
        let (tx, mut rx) = mpsc::unbounded_channel();
        pending.lock().unwrap().insert(7, Pending::Stream(tx));
        dispatch(
            &pending,
            &out,
            json!({"_tag":"Chunk","requestId":"7","values":[1,2]}),
        );
        dispatch(
            &pending,
            &out,
            json!({"_tag":"Exit","requestId":7,"exit":{"_tag":"Success","value":null}}),
        );
        assert!(matches!(rx.try_recv(), Ok(StreamEvent::Item(v)) if v == 1));
        assert!(matches!(rx.try_recv(), Ok(StreamEvent::Item(v)) if v == 2));
        assert!(matches!(rx.try_recv(), Ok(StreamEvent::End(Ok(())))));
        assert_eq!(
            out_rx.try_recv().unwrap(),
            json!({"_tag":"Ack","requestId":7})
        );
        assert!(pending.lock().unwrap().is_empty());
    }
}
