//! The device hub's own endpoints beside the stream (`components/device/deviceHubApi.ts` and
//! `deviceFold.ts`): accessibility frames, the foreground app and the event log (serve-sim's
//! event streams, iOS only), and an Android emulator's fold.

use super::device_stream::{Access, Target, access, device_query};
use crate::client::ClientHandle;
use crate::i18n::{t, t_with};
use serde_json::{Value, json};
use std::time::Duration;

const AX_ELEMENT_LIMIT: usize = 500;
/// `DEVICE_EVENT_LOG_LIMIT`.
pub const EVENT_LOG_LIMIT: usize = 100;
/// `AX_POLL_INTERVAL_MS`: the overlay reads the tree again while it shows.
pub const AX_POLL_INTERVAL: Duration = Duration::from_secs(2);
/// `FOLD_RETRY_MS`.
pub const FOLD_RETRY: Duration = Duration::from_secs(3);
/// The fold change's abort deadline.
pub const FOLD_TIMEOUT: Duration = Duration::from_secs(12);

/// `DeviceAxElement`: normalized to the displayed screen, 0..1 on both axes.
#[derive(Clone, Debug, PartialEq)]
pub struct AxElement {
    pub id: String,
    pub label: String,
    pub role: String,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EventLogEntry {
    pub id: i64,
    pub timestamp: String,
    pub kind: String,
    pub summary: String,
}

/// `DeviceForegroundInfo`.
#[derive(Clone, Debug, PartialEq)]
pub struct Foreground {
    pub id: String,
    pub pid: Option<i64>,
}

/// `AndroidFoldState`.
#[derive(Clone, Debug, PartialEq)]
pub struct Fold {
    pub supported: bool,
    pub posture: Option<String>,
    pub hinge_angle: Option<f64>,
}

/// `foldAngle`.
pub fn fold_angle(fold: &Fold) -> f64 {
    fold.hinge_angle
        .unwrap_or(if fold.posture.as_deref() == Some("closed") { 0. } else { 180. })
}

/// `AndroidFoldError`: why a fold request failed, and its HTTP status.
#[derive(Clone, Debug, PartialEq)]
pub struct FoldError {
    pub message: String,
    pub status: u16,
}

fn vendor(platform: &str) -> &'static str {
    if platform == "ios" { "/vendor/serve-sim" } else { "/vendor/serve-emu" }
}

fn number(value: Option<&Value>, fallback: f64) -> f64 {
    value.and_then(Value::as_f64).filter(|n| n.is_finite()).unwrap_or(fallback)
}

/// `flattenIosAxTree`: serve-sim's frames in points, as fractions of the root's.
pub fn flatten_ios_ax(roots: &[Value]) -> Vec<AxElement> {
    let root_frame = roots.first().and_then(|root| root.get("frame")).filter(|f| f.is_object());
    let screen_width = number(root_frame.and_then(|f| f.get("width")), 1.).max(1.);
    let screen_height = number(root_frame.and_then(|f| f.get("height")), 1.).max(1.);
    let mut elements = Vec::new();
    fn visit(node: &Value, path: String, screen: (f64, f64), elements: &mut Vec<AxElement>) {
        if elements.len() >= AX_ELEMENT_LIMIT || !node.is_object() {
            return;
        }
        let Some(frame) = node.get("frame").filter(|f| f.is_object()) else { return };
        let width = number(frame.get("width"), 0.);
        let height = number(frame.get("height"), 0.);
        let covers = (width - screen.0).abs() < 0.5 && (height - screen.1).abs() < 0.5;
        if !covers && width > 0. && height > 0. {
            let text = |key: &str| node.get(key).and_then(Value::as_str).map(str::to_owned);
            elements.push(AxElement {
                id: text("AXUniqueId").unwrap_or_else(|| path.clone()),
                label: text("AXLabel").unwrap_or_default(),
                role: text("type").unwrap_or_default(),
                x: (number(frame.get("x"), 0.) / screen.0) as f32,
                y: (number(frame.get("y"), 0.) / screen.1) as f32,
                width: (width / screen.0) as f32,
                height: (height / screen.1) as f32,
            });
        }
        if let Some(children) = node.get("children").and_then(Value::as_array) {
            for (index, child) in children.iter().enumerate() {
                visit(child, format!("{path}.{index}"), screen, elements);
            }
        }
    }
    for (index, root) in roots.iter().enumerate() {
        visit(root, index.to_string(), (screen_width, screen_height), &mut elements);
    }
    elements
}

/// serve-emu's `/api/accessibility` nodes, as fractions of the first node's bounds.
pub fn android_ax(payload: &Value) -> Result<Vec<AxElement>, String> {
    let Some(nodes) = payload.get("nodes").and_then(Value::as_array) else {
        return Err(payload
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("Unexpected accessibility payload.")
            .to_owned());
    };
    let nodes: Vec<&Value> = nodes.iter().filter(|n| n.get("bounds").is_some_and(Value::is_object)).collect();
    let root = nodes.first().and_then(|n| n.get("bounds"));
    let screen_width = number(root.and_then(|b| b.get("right")), 1.).max(1.);
    let screen_height = number(root.and_then(|b| b.get("bottom")), 1.).max(1.);
    Ok(nodes
        .iter()
        .skip(1)
        .filter_map(|node| {
            let bounds = node.get("bounds")?;
            let left = number(bounds.get("left"), 0.);
            let top = number(bounds.get("top"), 0.);
            let width = (number(bounds.get("right"), left) - left) / screen_width;
            let height = (number(bounds.get("bottom"), top) - top) / screen_height;
            let text = |key: &str| node.get(key).and_then(Value::as_str).unwrap_or("").to_owned();
            let label = Some(text("text")).filter(|t| !t.is_empty()).unwrap_or_else(|| text("contentDescription"));
            if width >= 0.95 && height >= 0.9 {
                return None;
            }
            if label.is_empty() && node.get("clickable") != Some(&Value::Bool(true)) {
                return None;
            }
            let id = match node.get("id") {
                Some(Value::String(id)) => id.clone(),
                Some(Value::Null) | None => String::new(),
                Some(other) => other.to_string(),
            };
            let class = text("className");
            Some(AxElement {
                id,
                label,
                role: class.rsplit('.').next().unwrap_or("").to_owned(),
                x: (left / screen_width) as f32,
                y: (top / screen_height) as f32,
                width: width as f32,
                height: height as f32,
            })
        })
        .collect())
}

fn http() -> reqwest::Client {
    crate::client::server_http()
}

/// `fetchDeviceAxTree`; a failed read is an error the overlay ignores until the next.
pub async fn ax_tree(client: &ClientHandle, target: &Target) -> Result<Vec<AxElement>, String> {
    let access = access(client, &target.host_id).await?;
    let device = device_query(&target.device_id);
    let path = if target.platform == "ios" {
        format!("/helper/{device}/ax")
    } else {
        format!("/api/accessibility?device={device}")
    };
    let url = access.http(vendor(&target.platform), &path);
    let response = http().get(&url).send().await.map_err(|e| e.to_string())?;
    if !response.status().is_success() {
        return Err(response.status().to_string());
    }
    let payload: Value = response.json().await.map_err(|e| e.to_string())?;
    if target.platform == "ios" {
        return match payload.as_array() {
            Some(roots) => Ok(flatten_ios_ax(roots)),
            None => Err(payload
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("Unexpected accessibility payload.")
                .to_owned()),
        };
    }
    android_ax(&payload)
}

/// An `EventSource`'s messages: `data:` lines joined until a blank line.
#[derive(Default)]
pub struct EventStream {
    buffer: Vec<u8>,
    data: Vec<String>,
}

impl EventStream {
    pub fn push(&mut self, bytes: &[u8]) -> Vec<String> {
        self.buffer.extend_from_slice(bytes);
        let mut messages = Vec::new();
        while let Some(end) = self.buffer.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = self.buffer.drain(..=end).collect();
            let line = String::from_utf8_lossy(&line);
            let line = line.trim_end_matches(['\n', '\r']);
            if line.is_empty() {
                if !self.data.is_empty() {
                    messages.push(std::mem::take(&mut self.data).join("\n"));
                }
            } else if let Some(data) = line.strip_prefix("data:") {
                self.data.push(data.strip_prefix(' ').unwrap_or(data).to_owned());
            }
        }
        messages
    }
}

/// `subscribeDeviceForeground`'s reading of one message: `Some(None)` when no app is in front.
pub fn foreground_message(data: &Value) -> Option<Option<Foreground>> {
    let bundle = data.get("bundleId")?;
    if bundle.is_null() || bundle.as_str() == Some("") {
        return Some(None);
    }
    Some(Some(Foreground {
        id: bundle.as_str()?.to_owned(),
        pid: data.get("pid").and_then(Value::as_i64),
    }))
}

fn event_log_entry(raw: &Value) -> Option<EventLogEntry> {
    let text = |key: &str| raw.get(key).and_then(Value::as_str).map(str::to_owned);
    Some(EventLogEntry {
        id: raw.get("id")?.as_f64()? as i64,
        timestamp: text("timestamp").unwrap_or_default(),
        kind: text("kind").unwrap_or_default(),
        summary: text("summary").or_else(|| text("msg")).unwrap_or_default(),
    })
}

/// One event log message: a reset batch, or one more entry.
pub fn event_log_message(data: &Value) -> Option<(Vec<EventLogEntry>, bool)> {
    if let Some(events) = data.get("events").and_then(Value::as_array) {
        return Some((events.iter().filter_map(event_log_entry).collect(), true));
    }
    Some((vec![event_log_entry(data.get("event")?)?], false))
}

/// `appendDeviceEventLog`: a reset batch replaces the log; it keeps the newest entries.
pub fn append_event_log(current: &[EventLogEntry], incoming: Vec<EventLogEntry>, reset: bool) -> Vec<EventLogEntry> {
    let mut merged = if reset { incoming } else { [current.to_vec(), incoming].concat() };
    if merged.len() > EVENT_LOG_LIMIT {
        merged.drain(..merged.len() - EVENT_LOG_LIMIT);
    }
    merged
}

/// A hub event stream while it is held; dropping it closes the stream.
pub struct Watch {
    _stop: async_channel::Sender<()>,
}

/// serve-sim's `path` event stream for `target`, each message's JSON handed to `on_message`
/// on the client's runtime. The stream reconnects after drops, as `EventSource` does.
pub fn watch(
    client: &ClientHandle,
    target: &Target,
    path: &'static str,
    extra: &'static str,
) -> (Watch, async_channel::Receiver<Value>) {
    let (stop, stopped) = async_channel::bounded::<()>(1);
    let (messages, received) = async_channel::unbounded();
    let (client, target) = (client.clone(), target.clone());
    let runner = client.clone();
    let _ = runner.spawn(async move {
        let run = async {
            loop {
                if let Ok(access) = access(&client, &target.host_id).await {
                    let device = device_query(&target.device_id);
                    let url = access.http(vendor(&target.platform), &format!("{path}?device={device}{extra}"));
                    if let Ok(mut response) = http().get(&url).header("accept", "text/event-stream").send().await
                        && response.status().is_success()
                    {
                        let mut stream = EventStream::default();
                        while let Ok(Some(bytes)) = response.chunk().await {
                            for data in stream.push(&bytes) {
                                if let Ok(value) = serde_json::from_str::<Value>(&data)
                                    && messages.send(value).await.is_err()
                                {
                                    return;
                                }
                            }
                        }
                    }
                }
                // `EventSource`'s default reconnection delay.
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
        };
        tokio::select! {
            () = run => {}
            _ = stopped.recv() => {}
        }
    });
    (Watch { _stop: stop }, received)
}

fn fold_url(access: &Access, device_id: &str) -> String {
    access.http("/vendor/serve-emu", &format!("/api/fold?device={}", device_query(device_id)))
}

/// `parseFold`.
pub fn parse_fold(payload: &Value) -> Option<Fold> {
    if payload.get("ok") != Some(&Value::Bool(true)) {
        return None;
    }
    let fold = payload.get("fold").filter(|f| f.is_object())?;
    let supported = fold.get("supported")?.as_bool()?;
    let posture = match fold.get("posture") {
        Some(Value::Null) => None,
        Some(Value::String(posture))
            if ["closed", "half_opened", "opened", "flipped", "tent"].contains(&posture.as_str()) =>
        {
            Some(posture.clone())
        }
        _ => return None,
    };
    let hinge_angle = match fold.get("hingeAngle") {
        Some(Value::Null) => None,
        Some(angle) => Some(angle.as_f64().filter(|a| a.is_finite())?),
        None => return None,
    };
    Some(Fold { supported, posture, hinge_angle })
}

/// `foldRequest`: reads the fold, or sets `posture` (`closed` or `opened`).
pub async fn fold(client: &ClientHandle, target: &Target, posture: Option<&str>) -> Result<Fold, FoldError> {
    let access = access(client, &target.host_id)
        .await
        .map_err(|message| FoldError { message, status: 0 })?;
    let url = fold_url(&access, &target.device_id);
    let request = match posture {
        Some(posture) => http().post(&url).json(&json!({"posture": posture})),
        None => http().get(&url),
    };
    let failed = |status: u16| t_with("Fold command failed ({status}).", &[("status", &status.to_string())]);
    let response = request.send().await.map_err(|error| FoldError { message: error.to_string(), status: 0 })?;
    let status = response.status().as_u16();
    if !response.status().is_success() {
        let payload: Value = response.json().await.unwrap_or_default();
        let message = payload.get("error").and_then(Value::as_str).map(str::to_owned).unwrap_or_else(|| failed(status));
        return Err(FoldError { message, status });
    }
    let payload: Value = response.json().await.unwrap_or_default();
    parse_fold(&payload).ok_or_else(|| FoldError {
        message: t("Unexpected Android fold response."),
        status,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn foreground_messages_clear_the_app_and_skip_others() {
        let read = |value: Value| foreground_message(&value);
        assert_eq!(
            read(json!({"bundleId": "com.example.app", "pid": 123})),
            Some(Some(Foreground { id: "com.example.app".into(), pid: Some(123) }))
        );
        assert_eq!(read(json!({"bundleId": null})), Some(None));
        assert_eq!(read(json!({"bundleId": "com.example.other"})), Some(Some(Foreground { id: "com.example.other".into(), pid: None })));
        assert_eq!(read(json!({"bundleId": ""})), Some(None));
        assert_eq!(read(json!({"other": "not app state"})), None);
    }

    #[test]
    fn the_event_log_resets_and_keeps_the_newest_entries() {
        let entry = |id: i64| EventLogEntry { id, timestamp: String::new(), kind: String::new(), summary: String::new() };
        let full: Vec<_> = (0..EVENT_LOG_LIMIT as i64).map(entry).collect();
        let appended = append_event_log(&full, vec![entry(EVENT_LOG_LIMIT as i64)], false);
        assert_eq!(appended.len(), EVENT_LOG_LIMIT);
        assert_eq!(appended[0].id, 1);
        assert_eq!(appended.last().map(|e| e.id), Some(EVENT_LOG_LIMIT as i64));
        assert_eq!(append_event_log(&full, vec![entry(7)], true), vec![entry(7)]);
        let (batch, reset) = event_log_message(&json!({"events": [{"id": 1, "msg": "boot"}, {"nope": 1}]})).unwrap();
        assert!(reset);
        assert_eq!(batch[0].summary, "boot");
        assert_eq!(batch.len(), 1);
        let (one, reset) = event_log_message(&json!({"event": {"id": 2, "summary": "tap", "timestamp": "2026-01-01T10:11:12Z"}})).unwrap();
        assert!(!reset);
        assert_eq!(one[0].timestamp, "2026-01-01T10:11:12Z");
    }

    #[test]
    fn event_streams_join_data_lines_until_a_blank_line() {
        let mut stream = EventStream::default();
        assert!(stream.push(b": hello\n\ndata: {\"a\"").is_empty());
        assert_eq!(stream.push(b":1}\r\n\r\ndata: x\ndata: y\n\n"), vec!["{\"a\":1}".to_owned(), "x\ny".to_owned()]);
    }

    #[test]
    fn ios_frames_skip_the_screen_and_scale_to_it() {
        let tree = json!([{
            "frame": {"x": 0, "y": 0, "width": 400, "height": 800},
            "children": [
                {"frame": {"x": 40, "y": 80, "width": 100, "height": 40}, "AXLabel": "Done", "type": "Button", "AXUniqueId": "done"},
                {"frame": {"x": 0, "y": 0, "width": 0, "height": 10}},
                {"frame": {"x": 0, "y": 0, "width": 400, "height": 800}, "children": [{"frame": {"x": 200, "y": 400, "width": 200, "height": 80}}]}
            ]
        }]);
        let elements = flatten_ios_ax(tree.as_array().unwrap());
        assert_eq!(elements.len(), 2);
        assert_eq!(elements[0], AxElement { id: "done".into(), label: "Done".into(), role: "Button".into(), x: 0.1, y: 0.1, width: 0.25, height: 0.05 });
        assert_eq!(elements[1].id, "0.2.0");
        assert_eq!((elements[1].x, elements[1].y), (0.5, 0.5));
    }

    #[test]
    fn android_nodes_keep_labelled_or_clickable_ones() {
        let payload = json!({"nodes": [
            {"bounds": {"left": 0, "top": 0, "right": 1000, "bottom": 2000}},
            {"id": 3, "bounds": {"left": 100, "top": 200, "right": 300, "bottom": 400}, "text": "OK", "className": "android.widget.Button"},
            {"bounds": {"left": 0, "top": 0, "right": 10, "bottom": 10}},
            {"bounds": {"left": 0, "top": 0, "right": 10, "bottom": 10}, "clickable": true, "contentDescription": ""},
            {"bounds": {"left": 0, "top": 0, "right": 1000, "bottom": 1900}, "text": "full"}
        ]});
        let elements = android_ax(&payload).unwrap();
        assert_eq!(elements.len(), 2);
        assert_eq!(elements[0], AxElement { id: "3".into(), label: "OK".into(), role: "Button".into(), x: 0.1, y: 0.1, width: 0.2, height: 0.1 });
        assert_eq!(android_ax(&json!({"error": "no tree"})), Err("no tree".into()));
    }

    #[test]
    fn folds_parse_strictly() {
        let fold = parse_fold(&json!({"ok": true, "fold": {"supported": true, "posture": "closed", "hingeAngle": null}})).unwrap();
        assert_eq!(fold_angle(&fold), 0.);
        let open = parse_fold(&json!({"ok": true, "fold": {"supported": true, "posture": "opened", "hingeAngle": 170}})).unwrap();
        assert_eq!(fold_angle(&open), 170.);
        assert!(parse_fold(&json!({"ok": true, "fold": {"supported": true, "posture": "weird", "hingeAngle": null}})).is_none());
        assert!(parse_fold(&json!({"ok": false})).is_none());
    }
}
