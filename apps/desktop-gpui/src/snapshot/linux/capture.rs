//! Which Linux backend captures here, and the portal and GNOME-extension captures
//! (`LinuxSnapShot.ts`). One connection per operation: the portal ties a request to its
//! caller, and the extension's feedback must come from the sender that captured.

use super::dbus::{self, Arg, BusError, Call, Message, NameReply, SharedBus};
use super::session::{self, CaptureError, Env};
use crate::snapshot::runtime::{self, Latch};
use futures_lite::future::Boxed as BoxFuture;
use serde::Deserialize;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const PORTAL: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const SCREENSHOT: &str = "org.freedesktop.portal.Screenshot";
const REQUEST: &str = "org.freedesktop.portal.Request";
const EXTENSION: &str = "org.gnome.Shell.Extensions.T3SnapShot";
const EXTENSION_PATH: &str = "/org/gnome/Shell/Extensions/T3SnapShot";
const CALL_TIMEOUT: Duration = Duration::from_secs(5);
const CONSENT_TIMEOUT: Duration = Duration::from_secs(120);
const FEEDBACK_LIFETIME: Duration = Duration::from_secs(15);

pub use crate::snapshot::state::Backend;

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
pub struct Bounds {
    pub x: i64,
    pub y: i64,
    pub width: i64,
    pub height: i64,
}

impl Bounds {
    pub fn valid(&self) -> bool {
        self.width > 0 && self.height > 0
    }
}

/// `LinuxWindowMetadata`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowMetadata {
    pub title: String,
    pub app_name: String,
    pub app_identifier: String,
    pub process_id: u32,
    pub bounds: Bounds,
    #[serde(default)]
    pub client_bounds: Option<Bounds>,
    #[serde(skip)]
    pub accessibility_bounds_unreliable: bool,
}

pub fn decode_window(json: &str) -> Result<WindowMetadata, String> {
    let window: WindowMetadata =
        serde_json::from_str(json).map_err(|_| "Invalid window metadata.".to_owned())?;
    if !window.bounds.valid() || window.client_bounds.is_some_and(|b| !b.valid()) {
        return Err("Invalid window metadata.".into());
    }
    Ok(window)
}

/// A frame relative to the destination window, each coordinate a fraction of its size.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, Deserialize)]
pub struct Frame {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// `LinuxCaptureFeedback`: the compositor's flash and flight, and its activation of T3 Code.
pub trait Feedback: Send + Sync {
    fn animation_started(&self) -> bool;
    fn activate(&self, title: String) -> BoxFuture<Result<(), String>>;
    fn animate_to(&self, frame: Frame) -> BoxFuture<Result<(), String>>;
    fn complete(&self) -> BoxFuture<()>;
    fn close(&self);
}

pub struct WindowSnapshot {
    pub png: Vec<u8>,
    pub window: Option<WindowMetadata>,
    pub feedback: Option<Arc<dyn Feedback>>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FeedbackOptions {
    pub flash: bool,
    pub animate: bool,
}

fn unavailable(error: &BusError) -> bool {
    [
        "ServiceUnknown",
        "NameHasNoOwner",
        "UnknownObject",
        "UnknownInterface",
        "UnknownMethod",
    ]
    .iter()
    .any(|name| error.is_dbus(name))
}

fn version(properties: &Arg, key: &str) -> Result<u32, CaptureError> {
    properties
        .get(key)
        .and_then(Arg::as_u32)
        .ok_or_else(|| CaptureError::failed("Invalid D-Bus properties."))
}

/// `LinuxCaptureConnection`.
pub struct Connection {
    bus: SharedBus,
    unique_name: Mutex<String>,
    extension_version: AtomicU32,
    closed: AtomicBool,
}

impl Connection {
    pub fn new(bus: SharedBus) -> Arc<Connection> {
        Arc::new(Connection {
            bus,
            unique_name: Mutex::default(),
            extension_version: AtomicU32::new(0),
            closed: AtomicBool::new(false),
        })
    }

    pub fn feedback_available(&self) -> bool {
        self.extension_version.load(Ordering::Acquire) == 2
    }

    pub fn close(&self) {
        if self.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        self.bus.disconnect();
    }

    async fn wait<T>(
        &self,
        pending: impl std::future::Future<Output = Result<T, BusError>>,
        timeout: Duration,
    ) -> Result<T, BusError> {
        let closed = self.bus.closed();
        let raced = futures_lite::future::or(pending, async move { Err(closed.wait().await) });
        runtime::timeout(timeout, raced)
            .await
            .unwrap_or_else(|| Err(BusError::new("Snapshot timed out.")))
    }

    async fn call(&self, call: Call) -> Result<dbus::Reply, BusError> {
        let reply = self.wait(self.bus.call(call), CALL_TIMEOUT).await?;
        if let Ok(mut name) = self.unique_name.lock() {
            name.clone_from(&reply.destination);
        }
        Ok(reply)
    }

    async fn properties(&self, destination: &str, path: &str, interface: &str) -> Result<Arg, BusError> {
        let reply = self
            .call(Call::new(
                destination,
                path,
                dbus::PROPERTIES,
                "GetAll",
                vec![Arg::str(interface)],
            ))
            .await?;
        reply
            .body
            .into_iter()
            .next()
            .ok_or_else(|| BusError::new("Missing D-Bus reply."))
    }

    async fn optional_properties(
        &self,
        destination: &str,
        path: &str,
        interface: &str,
    ) -> Result<Option<Arg>, CaptureError> {
        match self.properties(destination, path, interface).await {
            Ok(properties) => Ok(Some(properties)),
            Err(error) if unavailable(&error) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    pub async fn backend(&self, app_id: &str, env: &Env) -> Result<Backend, CaptureError> {
        if session::is_kde(env)
            && let Some(kde) = self
                .optional_properties(
                    "org.kde.KWin.ScreenShot2",
                    "/org/kde/KWin/ScreenShot2",
                    "org.kde.KWin.ScreenShot2",
                )
                .await?
            && version(&kde, "Version")? >= 2
        {
            return Ok(Backend::Kde);
        }
        if !session::sandboxed(env) {
            let registered = self
                .call(Call::new(
                    PORTAL,
                    PORTAL_PATH,
                    "org.freedesktop.host.portal.Registry",
                    "Register",
                    vec![Arg::str(app_id), Arg::Dict(Vec::new())],
                ))
                .await;
            if let Err(error) = registered
                && !unavailable(&error)
            {
                return Err(error.into());
            }
        }
        if let Some(properties) = self.optional_properties(PORTAL, PORTAL_PATH, SCREENSHOT).await? {
            let portal = version(&properties, "version")?;
            let targets = properties.get("AvailableTargets").and_then(Arg::as_u32).unwrap_or(0);
            if portal >= 3 && targets & 8 != 0 {
                return Ok(Backend::ScreenshotPortal);
            }
        }
        if !session::is_gnome(env) {
            return Ok(Backend::Picker);
        }
        if let Some(extension) = self.optional_properties(EXTENSION, EXTENSION_PATH, EXTENSION).await? {
            let version = version(&extension, "Version")?;
            self.extension_version.store(version, Ordering::Release);
            if version == 1 || version == 2 {
                return Ok(Backend::GnomeExtension);
            }
        }
        Ok(Backend::Picker)
    }

    /// The Screenshot portal's window capture; `interactive` lets the desktop's own picker
    /// choose (the manual fallback).
    pub async fn capture_portal(&self, interactive: bool) -> Result<WindowSnapshot, CaptureError> {
        let owner = self
            .call(Call::new(
                dbus::DBUS,
                dbus::DBUS_PATH,
                dbus::DBUS,
                "GetNameOwner",
                vec![Arg::str(PORTAL)],
            ))
            .await?;
        let sender = owner
            .body
            .first()
            .and_then(Arg::as_str)
            .ok_or_else(|| CaptureError::failed("Missing D-Bus reply."))?
            .to_owned();
        let token = format!("t3_{}", uuid::Uuid::new_v4().simple());
        let unique = self.unique_name.lock().map(|n| n.clone()).unwrap_or_default();
        let namespace = format!(
            "{PORTAL_PATH}/request/{}/",
            unique.trim_start_matches(':').replace('.', "_")
        );
        // Subscribe before Screenshot: the response may precede its method reply.
        let messages = self.bus.messages();
        let mut handle = format!("{namespace}{token}");
        let mut completed = false;
        let result = async {
            self.call(Call::new(
                dbus::DBUS,
                dbus::DBUS_PATH,
                dbus::DBUS,
                "AddMatch",
                vec![Arg::str(format!(
                    "type='signal',sender='{sender}',interface='{REQUEST}',member='Response',path_namespace='{}'",
                    namespace.trim_end_matches('/')
                ))],
            ))
            .await?;
            let reply = self
                .call(Call::new(
                    &sender,
                    PORTAL_PATH,
                    SCREENSHOT,
                    "Screenshot",
                    vec![
                        Arg::str(""),
                        dbus::dict(vec![
                            ("handle_token", Arg::str(token.clone())),
                            ("interactive", Arg::Bool(interactive)),
                            ("modal", Arg::Bool(false)),
                            ("target", Arg::U32(8)),
                        ]),
                    ],
                ))
                .await?;
            handle = reply
                .body
                .first()
                .and_then(Arg::as_str)
                .ok_or_else(|| CaptureError::failed("Missing D-Bus reply."))?
                .to_owned();
            if !handle.starts_with(&namespace) {
                return Err(CaptureError::failed("Invalid screenshot request handle."));
            }
            let response = self
                .wait(
                    response_for(&messages, &sender, &namespace, &handle),
                    CONSENT_TIMEOUT,
                )
                .await?;
            completed = true;
            let (status, results) = response;
            match status {
                0 => {}
                1 => return Err(CaptureError::failed("Snapshot was cancelled.")),
                _ => return Err(CaptureError::failed("Your desktop did not allow the snapshot.")),
            }
            let uri = results
                .get("uri")
                .and_then(Arg::as_str)
                .ok_or_else(|| CaptureError::failed("Invalid screenshot response."))?
                .to_owned();
            let png = runtime::unblock(move || session::read_portal_png(&uri))
                .await
                .map_err(CaptureError::Failed)?;
            Ok(WindowSnapshot {
                png,
                window: None,
                feedback: None,
            })
        }
        .await;
        drop(messages);
        if !completed {
            self.bus.send(Call::new(&sender, &handle, REQUEST, "Close", Vec::new()));
        }
        result
    }

    pub async fn capture_extension(
        self: &Arc<Self>,
        app_id: &str,
        options: Option<FeedbackOptions>,
    ) -> Result<WindowSnapshot, CaptureError> {
        let name = self
            .wait(self.bus.request_name(&format!("{app_id}.SnapShot")), CALL_TIMEOUT)
            .await?;
        if name != NameReply::PrimaryOwner {
            return Err(CaptureError::failed(
                "Another T3 Code instance is capturing a window. Try again.",
            ));
        }
        let with_feedback = self.feedback_available() && options.is_some();
        let (member, body) = match options.filter(|_| with_feedback) {
            Some(options) => (
                "CaptureWithFeedback",
                vec![Arg::Bool(options.flash), Arg::Bool(options.animate)],
            ),
            None => ("Capture", Vec::new()),
        };
        let reply = self
            .call(Call::new(EXTENSION, EXTENSION_PATH, EXTENSION, member, body))
            .await?;
        let bytes = reply
            .body
            .first()
            .and_then(Arg::as_bytes)
            .ok_or_else(|| CaptureError::failed("Invalid extension screenshot."))?
            .to_vec();
        let window = reply
            .body
            .get(1)
            .and_then(Arg::as_str)
            .map(decode_window)
            .unwrap_or_else(|| Err("Invalid window metadata.".into()))
            .map_err(CaptureError::Failed)?;
        let png = runtime::unblock(move || session::resize_capture(bytes))
            .await
            .map_err(CaptureError::Failed)?;
        if !with_feedback {
            return Ok(WindowSnapshot {
                png,
                window: Some(window),
                feedback: None,
            });
        }
        let animation_started = reply
            .body
            .get(2)
            .and_then(Arg::as_bool)
            .ok_or_else(|| CaptureError::failed("Invalid extension screenshot."))?;
        // Keep the same authenticated sender alive through activation and the compositor flight.
        let expiry = Arc::downgrade(self);
        runtime::detach(async move {
            runtime::sleep(FEEDBACK_LIFETIME).await;
            if let Some(connection) = expiry.upgrade() {
                connection.close();
            }
        });
        Ok(WindowSnapshot {
            png,
            window: Some(window),
            feedback: Some(Arc::new(ExtensionFeedback {
                connection: self.clone(),
                animation_started,
                flight: Mutex::new(None),
            })),
        })
    }

    async fn feedback_call(&self, member: &str, body: Vec<Arg>) -> Result<(), String> {
        if self.closed.load(Ordering::Acquire) {
            return Ok(());
        }
        self.call(Call::new(EXTENSION, EXTENSION_PATH, EXTENSION, member, body))
            .await
            .map(|_| ())
            .map_err(|e| e.message)
    }
}

/// The portal's `Response` for `handle`, including one that arrived before the method reply.
async fn response_for(
    messages: &async_channel::Receiver<Message>,
    sender: &str,
    namespace: &str,
    handle: &str,
) -> Result<(u32, Arg), BusError> {
    let mut early: Vec<(String, Vec<Arg>)> = Vec::new();
    loop {
        let body = if let Some(index) = early.iter().position(|(path, _)| path == handle) {
            early.swap_remove(index).1
        } else {
            let Ok(message) = messages.recv().await else {
                return Err(BusError::new("The session bus disconnected."));
            };
            let Message::Signal(signal) = message else { continue };
            if signal.sender != sender
                || signal.interface != REQUEST
                || signal.member != "Response"
                || !signal.path.starts_with(namespace)
            {
                continue;
            }
            if signal.path != handle {
                if early.len() < 8 {
                    early.push((signal.path, signal.body));
                }
                continue;
            }
            signal.body
        };
        let status = body.first().and_then(Arg::as_u32);
        let results = body.get(1).filter(|r| r.as_dict().is_some()).cloned();
        return match (status, results) {
            (Some(status), Some(results)) => Ok((status, results)),
            _ => Err(BusError::new("Invalid screenshot response.")),
        };
    }
}

struct ExtensionFeedback {
    connection: Arc<Connection>,
    animation_started: bool,
    flight: Mutex<Option<Latch<Result<(), String>>>>,
}

impl Feedback for ExtensionFeedback {
    fn animation_started(&self) -> bool {
        self.animation_started
    }

    fn activate(&self, title: String) -> BoxFuture<Result<(), String>> {
        let connection = self.connection.clone();
        Box::pin(async move { connection.feedback_call("Activate", vec![Arg::Str(title)]).await })
    }

    fn animate_to(&self, frame: Frame) -> BoxFuture<Result<(), String>> {
        let latch = {
            let mut flight = self.flight.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(latch) = &*flight {
                latch.clone()
            } else {
                let latch = Latch::default();
                *flight = Some(latch.clone());
                let (connection, done) = (self.connection.clone(), latch.clone());
                runtime::detach(async move {
                    let body = vec![
                        Arg::F64(frame.x),
                        Arg::F64(frame.y),
                        Arg::F64(frame.width),
                        Arg::F64(frame.height),
                    ];
                    done.set(connection.feedback_call("Animate", body).await);
                });
                latch
            }
        };
        Box::pin(async move { latch.wait().await })
    }

    fn complete(&self) -> BoxFuture<()> {
        let flight = self.flight.lock().ok().and_then(|f| f.clone());
        let connection = self.connection.clone();
        Box::pin(async move {
            if let Some(flight) = flight {
                let _ = flight.wait().await;
            }
            connection.close();
        })
    }

    fn close(&self) {
        self.connection.close();
    }
}

/// Opens one session-bus connection per operation; tests return fakes.
pub type Connect = Arc<dyn Fn() -> BoxFuture<Result<SharedBus, BusError>> + Send + Sync>;

pub fn session_bus() -> Connect {
    Arc::new(|| Box::pin(dbus::ZBus::connect()))
}

/// `getLinuxCaptureSupport`: the backend and whether it can show capture effects.
pub async fn support(app_id: &str, env: &Env, connect: &Connect) -> Result<(Backend, bool), CaptureError> {
    if session::is_hyprland(env) {
        return Ok((Backend::Hyprland, false));
    }
    if let Some(niri) = session::niri_socket(env) {
        super::niri::check_support(&niri).await?;
        return Ok((Backend::Niri, false));
    }
    let connection = Connection::new(connect().await?);
    let backend = connection.backend(app_id, env).await;
    let feedback = connection.feedback_available();
    connection.close();
    Ok((backend?, feedback))
}

/// `captureLinuxWindow`. `None` means a capability is missing (not denied): only then may the
/// picker open.
pub async fn capture(
    app_id: &str,
    env: &Env,
    connect: &Connect,
    options: Option<FeedbackOptions>,
    kde: &Arc<super::kde::Kde>,
    hyprland: &Arc<super::hyprland::Hyprland>,
) -> Result<Option<WindowSnapshot>, CaptureError> {
    if session::is_hyprland(env) {
        return hyprland.capture(options).await.map(Some);
    }
    if let Some(niri) = session::niri_socket(env) {
        return super::niri::capture(&niri).await.map(Some);
    }
    let connection = Connection::new(connect().await?);
    let mut retained = false;
    let result = match connection.backend(app_id, env).await {
        Err(error) => Err(error),
        Ok(Backend::Kde) => kde.capture(options).await.map(Some),
        Ok(Backend::ScreenshotPortal) => connection.capture_portal(false).await.map(Some),
        Ok(Backend::GnomeExtension) => {
            let snapshot = connection.capture_extension(app_id, options).await;
            retained = snapshot.as_ref().is_ok_and(|s| s.feedback.is_some());
            snapshot.map(Some)
        }
        Ok(_) => Ok(None),
    };
    if !retained {
        connection.close();
    }
    result
}

/// The manual fallback: the desktop's own screenshot dialog, where the user picks a window.
pub async fn pick(connect: &Connect) -> Result<WindowSnapshot, CaptureError> {
    let connection = Connection::new(connect().await?);
    let result = connection.capture_portal(true).await;
    connection.close();
    result
}

#[cfg(test)]
mod tests {
    use super::super::fake::{FakeBus, unknown};
    use super::super::session::tests::{env, png};
    use super::*;
    use crate::snapshot::runtime::block_on;

    const APP: &str = "com.t3tools.T3Code";

    struct Portal {
        portal_version: u32,
        targets: Option<u32>,
        extension_version: Option<u32>,
        kde_version: Option<u32>,
        kde_error: Option<BusError>,
        registry_error: Option<BusError>,
        status: u32,
        uri: String,
        different_handle: bool,
        send_response: bool,
        png: Vec<u8>,
    }

    impl Default for Portal {
        fn default() -> Self {
            Portal {
                portal_version: 3,
                targets: Some(8),
                extension_version: None,
                kde_version: Some(5),
                kde_error: None,
                registry_error: None,
                status: 0,
                uri: "file:///missing.png".into(),
                different_handle: false,
                send_response: true,
                png: png(8, 6),
            }
        }
    }

    const METADATA: &str = r#"{"title":"Editor","appName":"Text Editor","appIdentifier":"org.gnome.TextEditor.desktop","processId":42,"bounds":{"x":-100,"y":20,"width":800,"height":600}}"#;

    fn fake(portal: Portal) -> Arc<FakeBus> {
        FakeBus::new(move |bus, call| {
            let dict = |entries: Vec<(&str, Arg)>| dbus::dict(entries);
            match call.member.as_str() {
                "Register" => portal.registry_error.clone().map_or(Ok(vec![]), Err),
                "GetAll" if call.destination == "org.kde.KWin.ScreenShot2" => {
                    if let Some(error) = &portal.kde_error {
                        return Err(error.clone());
                    }
                    portal
                        .kde_version
                        .map(|v| vec![dict(vec![("Version", Arg::U32(v))])])
                        .ok_or_else(|| unknown("ServiceUnknown"))
                }
                "GetAll" if call.destination == PORTAL => {
                    let mut entries = vec![("version", Arg::U32(portal.portal_version))];
                    if let Some(targets) = portal.targets {
                        entries.push(("AvailableTargets", Arg::U32(targets)));
                    }
                    Ok(vec![dict(entries)])
                }
                "GetAll" => portal
                    .extension_version
                    .map(|v| vec![dict(vec![("Version", Arg::U32(v))])])
                    .ok_or_else(|| unknown("ServiceUnknown")),
                "GetNameOwner" => Ok(vec![Arg::str(":1.2")]),
                "AddMatch" | "Activate" | "Animate" => Ok(vec![]),
                "Screenshot" => {
                    let token = call.body[1].get("handle_token").and_then(Arg::as_str).unwrap_or("");
                    let handle = format!(
                        "{PORTAL_PATH}/request/1_23/{}",
                        if portal.different_handle { "actual" } else { token }
                    );
                    if portal.send_response {
                        bus.signal(
                            ":1.2",
                            &handle,
                            REQUEST,
                            "Response",
                            "ua{sv}",
                            vec![Arg::U32(portal.status), dict(vec![("uri", Arg::str(portal.uri.clone()))])],
                        );
                    }
                    Ok(vec![Arg::Path(handle)])
                }
                "Capture" => Ok(vec![Arg::Bytes(portal.png.clone()), Arg::str(METADATA)]),
                "CaptureWithFeedback" => Ok(vec![
                    Arg::Bytes(portal.png.clone()),
                    Arg::str(METADATA),
                    call.body[1].clone(),
                ]),
                other => Err(BusError::new(format!("Unexpected method {other}"))),
            }
        })
    }

    fn connect(bus: &Arc<FakeBus>) -> Connect {
        let bus = bus.clone();
        Arc::new(move || {
            let bus: SharedBus = bus.clone();
            Box::pin(async move { Ok(bus) })
        })
    }

    fn gnome() -> Env {
        env(&[("XDG_CURRENT_DESKTOP", "GNOME")])
    }

    fn backend_of(bus: &Arc<FakeBus>, env: &Env) -> Result<Backend, CaptureError> {
        block_on(support(APP, env, &connect(bus))).map(|(backend, _)| backend)
    }

    #[test]
    fn uses_native_kwin_only_in_an_unsandboxed_kde_session() {
        let bus = fake(Portal::default());
        assert_eq!(backend_of(&bus, &env(&[("XDG_CURRENT_DESKTOP", "KDE")])), Ok(Backend::Kde));
        assert_ne!(
            backend_of(&bus, &env(&[("XDG_CURRENT_DESKTOP", "KDE"), ("FLATPAK_ID", "com.example.App")])),
            Ok(Backend::Kde)
        );
    }

    #[test]
    fn redetects_the_desktop_each_time() {
        let make = |kde: Option<u32>| {
            fake(Portal {
                portal_version: 2,
                extension_version: Some(2),
                kde_version: kde,
                ..Portal::default()
            })
        };
        let stale_niri = env(&[("XDG_CURRENT_DESKTOP", "GNOME"), ("NIRI_SOCKET", "/previous-session/niri.sock")]);
        assert_eq!(
            block_on(support(APP, &stale_niri, &connect(&make(Some(5))))),
            Ok((Backend::GnomeExtension, true))
        );
        let kde = env(&[("XDG_CURRENT_DESKTOP", "KDE")]);
        assert_eq!(block_on(support(APP, &kde, &connect(&make(Some(5))))), Ok((Backend::Kde, false)));
        assert_eq!(backend_of(&make(None), &kde), Ok(Backend::Picker));
        assert_eq!(
            block_on(support(APP, &gnome(), &connect(&make(None)))),
            Ok((Backend::GnomeExtension, true))
        );
    }

    #[test]
    fn falls_back_when_kwin_is_missing_but_not_when_denied() {
        let kde = env(&[("XDG_CURRENT_DESKTOP", "KDE")]);
        let missing = fake(Portal {
            kde_version: None,
            ..Portal::default()
        });
        assert_eq!(backend_of(&missing, &kde), Ok(Backend::ScreenshotPortal));
        let old = fake(Portal {
            kde_version: Some(1),
            portal_version: 2,
            ..Portal::default()
        });
        assert_eq!(backend_of(&old, &kde), Ok(Backend::Picker));
        let denied = fake(Portal {
            kde_error: Some(BusError::named("org.freedesktop.DBus.Error.AccessDenied", "Denied")),
            ..Portal::default()
        });
        assert_eq!(backend_of(&denied, &kde), Err(CaptureError::failed("Denied")));
    }

    #[test]
    fn selects_capabilities_by_portal_version_targets_and_extension() {
        for (version, targets, extension, expected) in [
            (2, Some(8), Some(1), Backend::GnomeExtension),
            (3, None, Some(1), Backend::GnomeExtension),
            (3, Some(7), None, Backend::Picker),
            (3, Some(8), Some(1), Backend::ScreenshotPortal),
            (4, Some(15), None, Backend::ScreenshotPortal),
            (2, None, Some(2), Backend::GnomeExtension),
            (2, None, Some(99), Backend::Picker),
        ] {
            let bus = fake(Portal {
                portal_version: version,
                targets,
                extension_version: extension,
                ..Portal::default()
            });
            assert_eq!(backend_of(&bus, &gnome()), Ok(expected), "{version} {targets:?} {extension:?}");
            assert_eq!(bus.members()[0], "Register");
            assert_eq!(bus.disconnected(), 1);
        }
    }

    fn noop_paths() -> (Arc<super::super::kde::Kde>, Arc<super::super::hyprland::Hyprland>) {
        (
            Arc::new(super::super::kde::Kde::system(super::super::kde::Paths {
                bundle: "/missing".into(),
                data_home: "/missing".into(),
            })),
            Arc::new(super::super::hyprland::Hyprland::system(super::super::hyprland::Paths {
                bundle: "/missing".into(),
                data_home: "/missing".into(),
            })),
        )
    }

    fn capture_with(
        bus: &Arc<FakeBus>,
        options: Option<FeedbackOptions>,
    ) -> Result<Option<WindowSnapshot>, CaptureError> {
        let (kde, hyprland) = noop_paths();
        block_on(capture(APP, &gnome(), &connect(bus), options, &kde, &hyprland))
    }

    #[test]
    fn retains_the_authenticated_connection_until_the_flight_lands() {
        let bus = fake(Portal {
            portal_version: 2,
            extension_version: Some(2),
            ..Portal::default()
        });
        let snapshot = capture_with(&bus, Some(FeedbackOptions { flash: false, animate: true }))
            .unwrap()
            .unwrap();
        assert_eq!(snapshot.window.as_ref().map(|w| w.process_id), Some(42));
        let feedback = snapshot.feedback.unwrap();
        assert!(feedback.animation_started());
        assert_eq!(bus.disconnected(), 0);
        block_on(feedback.activate("T3 Code".into())).unwrap();
        let landed = bus.gate("Animate");
        let flight = feedback.animate_to(Frame {
            x: 0.1,
            y: 0.8,
            width: 0.2,
            height: 0.1,
        });
        let complete = feedback.complete();
        assert_eq!(bus.disconnected(), 0);
        landed.set(());
        block_on(async {
            flight.await.unwrap();
            complete.await;
        });
        let bodies: Vec<Vec<Arg>> = bus
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|c| ["CaptureWithFeedback", "Activate", "Animate"].contains(&c.member.as_str()))
            .map(|c| c.body.clone())
            .collect();
        assert_eq!(
            bodies,
            vec![
                vec![Arg::Bool(false), Arg::Bool(true)],
                vec![Arg::str("T3 Code")],
                vec![Arg::F64(0.1), Arg::F64(0.8), Arg::F64(0.2), Arg::F64(0.1)],
            ]
        );
        assert_eq!(bus.disconnected(), 1);
        feedback.close();
        assert_eq!(bus.disconnected(), 1);
        assert_eq!(*bus.names.lock().unwrap(), vec![format!("{APP}.SnapShot")]);
    }

    #[test]
    fn keeps_v1_capture_working_without_requesting_effects() {
        let bus = fake(Portal {
            portal_version: 2,
            extension_version: Some(1),
            ..Portal::default()
        });
        let snapshot = capture_with(&bus, Some(FeedbackOptions { flash: true, animate: true }))
            .unwrap()
            .unwrap();
        assert!(snapshot.feedback.is_none());
        assert_eq!(snapshot.window.map(|w| w.title), Some("Editor".into()));
        assert!(!bus.members().contains(&"CaptureWithFeedback".to_owned()));
        assert_eq!(bus.disconnected(), 1);
    }

    #[test]
    fn accepts_an_early_response_with_a_changed_request_path() {
        for different_handle in [false, true] {
            let dir = session::TempDir::new("t3-portal-test-").unwrap();
            let image = png(8, 6);
            std::fs::write(dir.path.join("image.png"), &image).unwrap();
            let bus = fake(Portal {
                uri: url::Url::from_file_path(dir.path.join("image.png")).unwrap().to_string(),
                different_handle,
                ..Portal::default()
            });
            let snapshot = capture_with(&bus, None).unwrap().unwrap();
            assert_eq!(snapshot.png, image);
            assert!(snapshot.window.is_none());
            let calls = bus.calls.lock().unwrap().clone();
            let screenshot = calls.iter().position(|c| c.member == "Screenshot").unwrap();
            assert_eq!(calls[screenshot].body[1].get("target"), Some(&Arg::U32(8)));
            assert_eq!(calls[screenshot].body[1].get("interactive"), Some(&Arg::Bool(false)));
            assert!(calls.iter().position(|c| c.member == "AddMatch").unwrap() < screenshot);
            assert!(bus.sends.lock().unwrap().is_empty());
            assert_eq!(bus.disconnected(), 1);
        }
    }

    #[test]
    fn does_not_try_the_extension_or_picker_after_portal_rejection() {
        for (status, message) in [(1, "Snapshot was cancelled."), (2, "Your desktop did not allow the snapshot.")] {
            let bus = fake(Portal {
                extension_version: Some(1),
                status,
                ..Portal::default()
            });
            assert_eq!(capture_with(&bus, None).err(), Some(CaptureError::failed(message)));
            assert!(!bus.members().contains(&"Capture".to_owned()));
            assert_eq!(bus.disconnected(), 1);
        }
    }

    #[test]
    fn closes_an_unanswered_request() {
        let bus = fake(Portal {
            send_response: false,
            ..Portal::default()
        });
        let connection = Connection::new(bus.clone());
        let pending = runtime::spawn({
            let connection = connection.clone();
            async move { connection.capture_portal(false).await.map(|_| ()) }
        });
        while !bus.members().contains(&"Screenshot".to_owned()) {
            std::thread::yield_now();
        }
        connection.close();
        assert!(block_on(pending).is_err());
        let sends = bus.sends.lock().unwrap().clone();
        assert_eq!(sends.len(), 1);
        assert_eq!(sends[0].member, "Close");
        assert!(sends[0].path.starts_with(&format!("{PORTAL_PATH}/request/1_23/t3_")));
    }

    #[test]
    fn tolerates_an_old_portal_without_registry_but_not_registration_denial() {
        let old = fake(Portal {
            registry_error: Some(unknown("UnknownMethod")),
            ..Portal::default()
        });
        assert_eq!(backend_of(&old, &gnome()), Ok(Backend::ScreenshotPortal));
        let denied = fake(Portal {
            registry_error: Some(BusError::named("org.freedesktop.DBus.Error.AccessDenied", "Denied identity")),
            ..Portal::default()
        });
        assert_eq!(backend_of(&denied, &gnome()), Err(CaptureError::failed("Denied identity")));
    }

    #[test]
    fn does_not_register_a_host_identity_from_a_sandbox() {
        let bus = fake(Portal::default());
        let _ = backend_of(&bus, &env(&[("XDG_CURRENT_DESKTOP", "GNOME"), ("FLATPAK_ID", APP)]));
        assert!(!bus.members().contains(&"Register".to_owned()));
    }
}
