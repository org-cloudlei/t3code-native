//! Niri capture over its IPC socket (`NiriSnapShot.ts`): JSON lines, one connection per request
//! plus an event stream that proves the screenshot landed.

use super::capture::{Bounds, Feedback, Frame, WindowMetadata, WindowSnapshot};
use super::session::{self, CaptureError, TempDir};
use crate::snapshot::runtime::{self, Latch};
use futures_lite::future::Boxed as BoxFuture;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{BufRead, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const MAX_MESSAGE_BYTES: u64 = 4 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, PartialEq)]
struct Window {
    id: u64,
    title: Option<String>,
    app_id: Option<String>,
    pid: Option<u32>,
    size: (u32, u32),
}

fn window(value: &Value) -> Result<Window, String> {
    let invalid = || "Invalid Niri response.".to_owned();
    let size = value
        .pointer("/layout/window_size")
        .and_then(Value::as_array)
        .filter(|size| size.len() == 2)
        .ok_or_else(invalid)?;
    let dimension = |v: &Value| v.as_u64().filter(|n| *n > 0).and_then(|n| u32::try_from(n).ok());
    let text = |key: &str| -> Result<Option<String>, String> {
        match value.get(key) {
            Some(Value::String(s)) => Ok(Some(s.clone())),
            Some(Value::Null) => Ok(None),
            _ => Err(invalid()),
        }
    };
    Ok(Window {
        id: value
            .get("id")
            .and_then(Value::as_u64)
            .filter(|id| *id < (1 << 53))
            .ok_or_else(invalid)?,
        title: text("title")?,
        app_id: text("app_id")?,
        pid: match value.get("pid") {
            Some(Value::Null) => None,
            Some(pid) => Some(dimension(pid).ok_or_else(invalid)?),
            None => return Err(invalid()),
        },
        size: (
            dimension(&size[0]).ok_or_else(invalid)?,
            dimension(&size[1]).ok_or_else(invalid)?,
        ),
    })
}

struct Connection {
    stream: UnixStream,
    values: async_channel::Receiver<Result<Value, String>>,
    failure: Mutex<Option<String>>,
}

impl Connection {
    fn open(path: &Path) -> Result<Connection, String> {
        let stream = UnixStream::connect(path).map_err(|_| "Niri disconnected.".to_owned())?;
        let reader = stream.try_clone().map_err(|e| e.to_string())?;
        let (tx, values) = async_channel::unbounded();
        std::thread::Builder::new()
            .name("snapshot-niri".into())
            .spawn(move || {
                let mut reader = std::io::BufReader::new(reader);
                let mut line = Vec::new();
                loop {
                    line.clear();
                    // Bound even an unterminated reply; unrelated events are dropped as read.
                    let read = reader
                        .by_ref()
                        .take(MAX_MESSAGE_BYTES + 1)
                        .read_until(b'\n', &mut line);
                    match read {
                        Ok(0) | Err(_) => {
                            let _ = tx.try_send(Err("Niri disconnected.".into()));
                            return;
                        }
                        Ok(_) if line.len() as u64 > MAX_MESSAGE_BYTES => {
                            let _ = tx.try_send(Err("Niri returned an oversized message.".into()));
                            return;
                        }
                        Ok(_) if line.last() != Some(&b'\n') => {
                            let _ = tx.try_send(Err("Niri disconnected.".into()));
                            return;
                        }
                        Ok(_) => {}
                    }
                    let parsed = serde_json::from_slice::<Value>(&line[..line.len() - 1])
                        .map_err(|_| "Niri returned an invalid message.".to_owned());
                    let failed = parsed.is_err();
                    if tx.try_send(parsed).is_err() || failed {
                        return;
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Connection {
            stream,
            values,
            failure: Mutex::default(),
        })
    }

    fn send(&self, request: &Value) {
        let mut stream = &self.stream;
        let _ = writeln!(stream, "{request}");
    }

    async fn wait_for<T>(
        &self,
        mut select: impl FnMut(&Value) -> Result<Option<T>, String>,
        cancel: Option<&Latch<()>>,
    ) -> Result<T, String> {
        if let Some(failure) = self.failure.lock().ok().and_then(|f| f.clone()) {
            return Err(failure);
        }
        let selected = async {
            loop {
                let value = match self.values.recv().await {
                    Ok(Ok(value)) => value,
                    Ok(Err(error)) => return Err(error),
                    Err(_) => return Err("Niri connection closed.".into()),
                };
                if let Some(selected) = select(&value)? {
                    return Ok(selected);
                }
            }
        };
        let cancelled = async {
            match cancel {
                Some(cancel) => {
                    cancel.wait().await;
                    Err("Niri activation cancelled.".to_owned())
                }
                None => std::future::pending().await,
            }
        };
        let result = runtime::timeout(TIMEOUT, futures_lite::future::or(selected, cancelled))
            .await
            .unwrap_or_else(|| Err("Niri snapshot timed out.".into()));
        if let Err(error) = &result
            && let Ok(mut failure) = self.failure.lock()
        {
            failure.get_or_insert_with(|| error.clone());
        }
        result
    }

    fn close(&self) {
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.close();
    }
}

async fn request(path: &Path, message: Value) -> Result<Value, String> {
    let connection = Connection::open(path)?;
    connection.send(&message);
    let reply = connection
        .wait_for(|value| Ok(Some(value.clone())), None)
        .await?;
    if let Some(ok) = reply.get("Ok") {
        return Ok(ok.clone());
    }
    match reply.get("Err").and_then(Value::as_str) {
        Some(error) => Err(format!("Niri: {error}")),
        None => Err("Invalid Niri response.".into()),
    }
}

/// `checkNiriCaptureSupport`: 25.11 introduced caller-chosen screenshot paths and their events.
pub async fn check_support(path: &Path) -> Result<(), CaptureError> {
    let reply = request(path, json!("Version")).await.map_err(CaptureError::Failed)?;
    let version = reply
        .get("Version")
        .and_then(Value::as_str)
        .ok_or_else(|| CaptureError::failed("Invalid Niri response."))?;
    if !supported(version) {
        return Err(CaptureError::failed("SnapShots require Niri 25.11 or newer."));
    }
    Ok(())
}

/// `^(?:niri )?(\d+)\.(\d+)`, at least 25.11.
fn supported(version: &str) -> bool {
    let version = version.strip_prefix("niri ").unwrap_or(version);
    let digits = |text: &str| -> String { text.chars().take_while(char::is_ascii_digit).collect() };
    let major = digits(version);
    let Some(rest) = version[major.len()..].strip_prefix('.') else {
        return false;
    };
    match (major.parse::<u32>(), digits(rest).parse::<u32>()) {
        (Ok(major), Ok(minor)) => major > 25 || (major == 25 && minor >= 11),
        _ => false,
    }
}


async fn activate(path: PathBuf, title: String, cancel: Latch<()>) -> Result<(), String> {
    if cancel.get().is_some() {
        return Err("Niri activation cancelled.".into());
    }
    let connection = Connection::open(&path)?;
    let mut windows: BTreeMap<u64, Window> = BTreeMap::new();
    connection.send(&json!("EventStream"));
    let pid = std::process::id();
    let target = connection
        .wait_for(
            |value| {
                if let Some(list) = value.pointer("/WindowsChanged/windows").and_then(Value::as_array) {
                    windows.clear();
                    for item in list {
                        let window = window(item)?;
                        windows.insert(window.id, window);
                    }
                } else if let Some(item) = value.pointer("/WindowOpenedOrChanged/window") {
                    let window = window(item)?;
                    windows.insert(window.id, window);
                } else if let Some(id) = value.pointer("/WindowClosed/id").and_then(Value::as_u64) {
                    windows.remove(&id);
                } else {
                    return Ok(None);
                }
                // Never activate another process's lookalike, or guess between T3 windows.
                let matches: Vec<&Window> = windows
                    .values()
                    .filter(|w| w.pid == Some(pid) && w.title.as_deref() == Some(title.as_str()))
                    .collect();
                if matches.len() > 1 {
                    return Err("More than one T3 Code window matches the capture destination.".into());
                }
                Ok(matches.first().map(|w| w.id))
            },
            Some(&cancel),
        )
        .await;
    connection.close();
    let id = target?;
    if cancel.get().is_some() {
        return Err("Niri activation cancelled.".into());
    }
    request(&path, json!({"Action": {"FocusWindow": {"id": id}}}))
        .await
        .map(|_| ())
}

/// `captureNiriWindow`.
pub async fn capture(path: &Path) -> Result<WindowSnapshot, CaptureError> {
    let directory = TempDir::new("t3-niri-capture-").map_err(|e| CaptureError::failed(e.to_string()))?;
    let image = directory.path.join("capture.png");
    let events = Connection::open(path).map_err(CaptureError::Failed)?;
    // An initial state event proves subscription; the EventStream reply alone does not.
    events.send(&json!("EventStream"));
    events
        .wait_for(|value| Ok(value.get("WindowsChanged").map(|_| ())), None)
        .await
        .map_err(CaptureError::Failed)?;
    let focused = request(path, json!("FocusedWindow")).await.map_err(CaptureError::Failed)?;
    let focused = match focused.get("FocusedWindow") {
        Some(Value::Null) => return Err(CaptureError::failed("Niri has no focused window to capture.")),
        Some(value) => window(value).map_err(CaptureError::Failed)?,
        None => return Err(CaptureError::failed("Invalid Niri response.")),
    };
    let image_text = image.to_string_lossy().into_owned();
    request(
        path,
        json!({"Action": {"ScreenshotWindow": {
            "id": focused.id,
            "write_to_disk": true,
            "show_pointer": false,
            "path": image_text,
        }}}),
    )
    .await
    .map_err(CaptureError::Failed)?;
    events
        .wait_for(
            |value| {
                Ok((value.pointer("/ScreenshotCaptured/path").and_then(Value::as_str)
                    == Some(image_text.as_str()))
                .then_some(()))
            },
            None,
        )
        .await
        .map_err(CaptureError::Failed)?;
    events.close();
    let read = image.clone();
    let png = runtime::unblock(move || session::read_png_file(&read))
        .await
        .map_err(CaptureError::Failed)?;
    let after = request(path, json!("Windows")).await.map_err(CaptureError::Failed)?;
    let after = after
        .get("Windows")
        .and_then(Value::as_array)
        .ok_or_else(|| CaptureError::failed("Invalid Niri response."))?
        .iter()
        .map(window)
        .collect::<Result<Vec<_>, _>>()
        .map_err(CaptureError::Failed)?
        .into_iter()
        .find(|w| w.id == focused.id);
    // A changed or closed window still yields an image, never its replacement's text.
    let unchanged = after.as_ref() == Some(&focused);
    drop(directory);
    let cancel = Latch::default();
    Ok(WindowSnapshot {
        png,
        window: unchanged.then(|| WindowMetadata {
            title: focused.title.clone().unwrap_or_default(),
            app_name: focused.app_id.clone().unwrap_or_else(|| "Application".into()),
            app_identifier: focused.app_id.clone().unwrap_or_default(),
            process_id: focused.pid.unwrap_or(0),
            // Niri reports logical size, not a globally comparable screen origin.
            bounds: Bounds {
                x: 0,
                y: 0,
                width: i64::from(focused.size.0),
                height: i64::from(focused.size.1),
            },
            client_bounds: None,
            accessibility_bounds_unreliable: true,
        }),
        feedback: Some(Arc::new(NiriFeedback {
            path: path.to_owned(),
            cancel,
        })),
    })
}

struct NiriFeedback {
    path: PathBuf,
    cancel: Latch<()>,
}

impl Feedback for NiriFeedback {
    fn animation_started(&self) -> bool {
        false
    }

    fn activate(&self, title: String) -> BoxFuture<Result<(), String>> {
        Box::pin(activate(self.path.clone(), title, self.cancel.clone()))
    }

    fn animate_to(&self, _: Frame) -> BoxFuture<Result<(), String>> {
        Box::pin(async { Ok(()) })
    }

    fn complete(&self) -> BoxFuture<()> {
        self.cancel.set(());
        Box::pin(async {})
    }

    fn close(&self) {
        self.cancel.set(());
    }
}

#[cfg(test)]
pub mod tests {
    use super::super::session::tests::png;
    use super::*;
    use crate::snapshot::runtime::block_on;
    use std::os::unix::net::UnixListener;

    type Handler = Arc<Mutex<Box<dyn FnMut(&Value, &mut UnixStream, &Server) + Send>>>;

    pub struct Server {
        pub _dir: TempDir,
        pub path: PathBuf,
        pub calls: Arc<Mutex<Vec<Value>>>,
        pub events: Arc<Mutex<Vec<UnixStream>>>,
        handler: Handler,
    }

    pub fn send(stream: &mut UnixStream, value: Value) {
        let _ = writeln!(stream, "{value}");
    }

    pub fn win(id: u64, pid: u32, title: &str) -> Value {
        json!({"id": id, "title": title, "app_id": "org.example.Editor", "pid": pid, "layout": {"window_size": [800, 600]}})
    }

    impl Server {
        pub fn start() -> Arc<Server> {
            let dir = TempDir::new("t3-niri-test-").unwrap();
            let path = dir.path.join("ipc");
            let listener = UnixListener::bind(&path).unwrap();
            let server = Arc::new(Server {
                _dir: dir,
                path,
                calls: Arc::default(),
                events: Arc::default(),
                handler: Arc::new(Mutex::new(Box::new(|_, _, _| {}))),
            });
            let weak = Arc::downgrade(&server);
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let Ok(stream) = stream else { return };
                    let Some(server) = weak.upgrade() else { return };
                    std::thread::spawn(move || {
                        let mut writer = stream.try_clone().unwrap();
                        for line in std::io::BufReader::new(stream).lines() {
                            let Ok(line) = line else { return };
                            let request: Value = serde_json::from_str(&line).unwrap();
                            server.calls.lock().unwrap().push(request.clone());
                            let handler = server.handler.clone();
                            (handler.lock().unwrap())(&request, &mut writer, &server);
                        }
                    });
                }
            });
            server
        }

        pub fn handle(&self, handler: impl FnMut(&Value, &mut UnixStream, &Server) + Send + 'static) {
            *self.handler.lock().unwrap() = Box::new(handler);
        }
    }

    /// The compositor of the Electron tests: one focused window that a screenshot replaces.
    fn compositor(server: &Server, version: &'static str, windows: Arc<Mutex<Vec<Value>>>, focused: Arc<Mutex<Value>>) {
        let capture_path: Arc<Mutex<Option<String>>> = Arc::default();
        server.handle(move |request, stream, server| {
            let ok = |stream: &mut UnixStream, value: Value| send(stream, json!({"Ok": value}));
            match request {
                Value::String(name) if name == "EventStream" => {
                    server.events.lock().unwrap().push(stream.try_clone().unwrap());
                    ok(stream, json!("Handled"));
                    send(stream, json!({"WindowsChanged": {"windows": *windows.lock().unwrap()}}));
                }
                Value::String(name) if name == "Version" => ok(stream, json!({"Version": version})),
                Value::String(name) if name == "FocusedWindow" => {
                    ok(stream, json!({"FocusedWindow": *focused.lock().unwrap()}))
                }
                Value::String(name) if name == "Windows" => ok(stream, json!({"Windows": *windows.lock().unwrap()})),
                _ => {
                    if let Some(shot) = request.pointer("/Action/ScreenshotWindow") {
                        let path = shot["path"].as_str().unwrap().to_owned();
                        *capture_path.lock().unwrap() = Some(path.clone());
                        *focused.lock().unwrap() = win(99, 123, "Another app");
                        std::fs::write(&path, png(8, 6)).unwrap();
                        for event in server.events.lock().unwrap().iter_mut() {
                            send(event, json!({"ScreenshotCaptured": {"path": "/another-app.png"}}));
                            send(event, json!({"ScreenshotCaptured": {"path": path}}));
                        }
                    }
                    ok(stream, json!("Handled"));
                }
            }
        });
    }

    fn standard(server: &Server) -> (Arc<Mutex<Vec<Value>>>, Arc<Mutex<Value>>) {
        let windows = Arc::new(Mutex::new(vec![win(42, 123, "Editor")]));
        let focused = Arc::new(Mutex::new(win(42, 123, "Editor")));
        compositor(server, "26.04 (v26.04)", windows.clone(), focused.clone());
        (windows, focused)
    }

    fn screenshot_call(server: &Server) -> Option<Value> {
        server
            .calls
            .lock()
            .unwrap()
            .iter()
            .find_map(|c| c.pointer("/Action/ScreenshotWindow").cloned())
    }

    #[test]
    fn captures_the_focused_window_and_removes_its_private_file() {
        let server = Server::start();
        standard(&server);
        let snapshot = block_on(capture(&server.path)).unwrap();
        assert_eq!(snapshot.png, png(8, 6));
        let window = snapshot.window.unwrap();
        assert_eq!((window.process_id, window.title.as_str()), (123, "Editor"));
        assert!(window.accessibility_bounds_unreliable);
        let shot = screenshot_call(&server).unwrap();
        assert_eq!(shot["id"], json!(42));
        assert_eq!(shot["write_to_disk"], json!(true));
        assert_eq!(shot["show_pointer"], json!(false));
        assert!(!snapshot.feedback.unwrap().animation_started());
        let path = PathBuf::from(shot["path"].as_str().unwrap());
        assert!(!path.parent().unwrap().exists());
    }

    #[test]
    fn activates_only_on_request_matching_pid_and_title() {
        let server = Server::start();
        let (windows, _) = standard(&server);
        let snapshot = block_on(capture(&server.path)).unwrap();
        let focus = |server: &Server| {
            server
                .calls
                .lock()
                .unwrap()
                .iter()
                .find_map(|c| c.pointer("/Action/FocusWindow/id").cloned())
        };
        assert_eq!(focus(&server), None);
        let pid = std::process::id();
        *windows.lock().unwrap() = vec![win(1, 999, "T3 Code"), win(2, pid, "Other T3"), win(3, pid, "T3 Code")];
        block_on(snapshot.feedback.unwrap().activate("T3 Code".into())).unwrap();
        assert_eq!(focus(&server), Some(json!(3)));
    }

    #[test]
    fn rejects_ambiguous_activation_targets() {
        let server = Server::start();
        let (windows, _) = standard(&server);
        let snapshot = block_on(capture(&server.path)).unwrap();
        let pid = std::process::id();
        *windows.lock().unwrap() = vec![win(1, pid, "T3 Code"), win(2, pid, "T3 Code")];
        let error = block_on(snapshot.feedback.unwrap().activate("T3 Code".into())).unwrap_err();
        assert!(error.contains("More than one"));
    }

    #[test]
    fn closing_feedback_cancels_a_pending_activation() {
        let server = Server::start();
        standard(&server);
        let snapshot = block_on(capture(&server.path)).unwrap();
        let feedback = snapshot.feedback.unwrap();
        let activation = feedback.activate("T3 Code".into());
        feedback.close();
        assert!(block_on(activation).unwrap_err().contains("cancelled"));
        assert!(
            !server
                .calls
                .lock()
                .unwrap()
                .iter()
                .any(|c| c.pointer("/Action/FocusWindow").is_some())
        );
    }

    #[test]
    fn does_not_attach_identity_if_the_window_changed() {
        let server = Server::start();
        let (windows, _) = standard(&server);
        *windows.lock().unwrap() = vec![win(42, 123, "Different document")];
        let snapshot = block_on(capture(&server.path)).unwrap();
        assert_eq!(snapshot.png, png(8, 6));
        assert!(snapshot.window.is_none());
    }

    #[test]
    fn fails_without_a_focused_window() {
        let server = Server::start();
        let (_, focused) = standard(&server);
        *focused.lock().unwrap() = Value::Null;
        let error = block_on(capture(&server.path)).err().unwrap();
        assert!(error.message().contains("no focused window"));
        assert!(screenshot_call(&server).is_none());
    }

    #[test]
    fn rejects_compositor_errors_and_cleans_up() {
        let server = Server::start();
        let (windows, focused) = standard(&server);
        let path: Arc<Mutex<Option<String>>> = Arc::default();
        let seen = path.clone();
        server.handle(move |request, stream, server| {
            if let Some(shot) = request.pointer("/Action/ScreenshotWindow") {
                *seen.lock().unwrap() = shot["path"].as_str().map(str::to_owned);
                send(stream, json!({"Err": "window disappeared"}));
                return;
            }
            match request.as_str() {
                Some("EventStream") => {
                    server.events.lock().unwrap().push(stream.try_clone().unwrap());
                    send(stream, json!({"Ok": "Handled"}));
                    send(stream, json!({"WindowsChanged": {"windows": *windows.lock().unwrap()}}));
                }
                Some("FocusedWindow") => send(stream, json!({"Ok": {"FocusedWindow": *focused.lock().unwrap()}})),
                _ => send(stream, json!({"Ok": "Handled"})),
            }
        });
        let error = block_on(capture(&server.path)).err().unwrap();
        assert!(error.message().contains("window disappeared"));
        let image = PathBuf::from(path.lock().unwrap().clone().unwrap());
        assert!(!image.parent().unwrap().exists());
    }

    #[test]
    fn checks_the_niri_version() {
        for (version, ok) in [
            ("24.11", false),
            ("25.05", false),
            ("unknown", false),
            ("25.11", true),
            ("26.04", true),
            ("niri 26.04 (abc)", true),
        ] {
            let server = Server::start();
            compositor(&server, version, Arc::default(), Arc::new(Mutex::new(Value::Null)));
            let result = block_on(check_support(&server.path));
            assert_eq!(result.is_ok(), ok, "{version}");
            if !ok {
                assert!(result.unwrap_err().message().contains("25.11 or newer"));
            }
        }
    }

    #[test]
    fn bounds_malformed_replies_and_fails_promptly_on_disconnect() {
        for (reply, expected) in [
            ("garbage\n".to_owned(), "invalid"),
            ("x".repeat(4 * 1024 * 1024 + 1), "oversized"),
        ] {
            let server = Server::start();
            server.handle(move |_, stream, _| {
                let _ = stream.write_all(reply.as_bytes());
            });
            let error = block_on(check_support(&server.path)).unwrap_err().message();
            assert!(error.contains(expected), "{error}");
        }
        let server = Server::start();
        server.handle(|_, stream, _| {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        });
        assert!(block_on(check_support(&server.path)).unwrap_err().message().contains("disconnected"));
    }

    #[test]
    fn does_not_use_stale_relative_or_sandboxed_sockets() {
        use super::super::session::tests::env;
        assert_eq!(
            session::niri_socket(&env(&[("XDG_CURRENT_DESKTOP", "GNOME"), ("NIRI_SOCKET", "/run/niri")])),
            None
        );
        assert_eq!(
            session::niri_socket(&env(&[("XDG_CURRENT_DESKTOP", "niri"), ("NIRI_SOCKET", "relative")])),
            None
        );
        assert_eq!(
            session::niri_socket(&env(&[
                ("XDG_CURRENT_DESKTOP", "niri"),
                ("NIRI_SOCKET", "/run/niri"),
                ("FLATPAK_ID", "app")
            ])),
            None
        );
    }
}
