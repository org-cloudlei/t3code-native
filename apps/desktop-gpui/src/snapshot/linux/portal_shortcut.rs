//! The capture shortcut through the XDG GlobalShortcuts portal (`PortalCaptureShortcut.ts`):
//! one session, one bound shortcut with a stable id, and the desktop's own label for it.

use super::dbus::{self, Arg, BusError, Call, Message, SharedBus};
use super::session::{self, Env, HYPRLAND_CAPTURE_ACTION};
use crate::snapshot::runtime::{self, Latch};
use sha2::Digest;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const PORTAL: &str = "org.freedesktop.portal.Desktop";
const PATH: &str = "/org/freedesktop/portal/desktop";
const SHORTCUTS: &str = "org.freedesktop.portal.GlobalShortcuts";
const REQUEST: &str = "org.freedesktop.portal.Request";
const SESSION: &str = "org.freedesktop.portal.Session";
const CALL_TIMEOUT: Duration = Duration::from_secs(5);
const CONSENT_TIMEOUT: Duration = Duration::from_secs(120);

/// `PortalShortcutState`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShortcutState {
    pub action_registered: Option<bool>,
    pub registered: bool,
    pub pending: bool,
    pub can_retry: Option<bool>,
    pub label: Option<String>,
    pub message: Option<String>,
}

#[derive(Default)]
struct Data {
    owner: String,
    namespace: String,
    session: String,
    shortcut_id: String,
    version: u32,
    pending: Option<(String, Latch<Vec<Arg>>)>,
    responses: Vec<(String, Vec<Arg>)>,
}

struct Shared {
    app_id: String,
    trigger: String,
    managed_by_hyprland: bool,
    bus: SharedBus,
    env: Env,
    on_capture: Arc<dyn Fn() + Send + Sync>,
    on_change: Arc<dyn Fn() + Send + Sync>,
    state: Mutex<ShortcutState>,
    data: Mutex<Data>,
    closed: AtomicBool,
    connection: AtomicU64,
    stopped: Mutex<Latch<String>>,
}

pub struct PortalShortcut {
    shared: Arc<Shared>,
    #[cfg(test)]
    pub ready: Latch<()>,
}

fn shortcuts(value: &Arg) -> Result<Vec<(String, Option<String>)>, String> {
    value
        .as_list()
        .ok_or_else(|| "Invalid shortcut portal reply.".to_owned())?
        .iter()
        .map(|item| {
            let fields = item.as_list().filter(|f| f.len() == 2);
            let id = fields.and_then(|f| f[0].as_str()).ok_or("Invalid shortcut portal reply.")?;
            let label = fields
                .and_then(|f| f[1].get("trigger_description"))
                .and_then(Arg::as_str)
                .map(str::to_owned);
            Ok((id.to_owned(), label))
        })
        .collect()
}

impl Shared {
    fn has_session(&self) -> bool {
        !self.closed.load(Ordering::Acquire)
            && self.data.lock().is_ok_and(|d| !d.session.is_empty())
    }

    fn version(&self) -> u32 {
        self.data.lock().map(|d| d.version).unwrap_or(0)
    }

    fn update(&self, mut state: ShortcutState) {
        if self.closed.load(Ordering::Acquire) {
            return;
        }
        if state.can_retry.is_none() {
            state.can_retry =
                Some(!self.managed_by_hyprland && (!self.has_session() || self.version() >= 2));
        }
        if let Ok(mut current) = self.state.lock() {
            *current = state;
        }
        (self.on_change)();
    }

    fn failed(self: &Arc<Self>, error: &str) {
        if self.closed.load(Ordering::Acquire) {
            return;
        }
        self.update(ShortcutState {
            registered: false,
            pending: false,
            can_retry: Some(!self.managed_by_hyprland),
            message: Some(if self.managed_by_hyprland {
                "Couldn't connect to Hyprland shortcuts. Make sure xdg-desktop-portal-hyprland is running, then restart T3 Code.".into()
            } else {
                error.to_owned()
            }),
            ..ShortcutState::default()
        });
        self.close();
    }

    fn close(&self) {
        if self.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        if let Ok(stopped) = self.stopped.lock() {
            stopped.set("Capture shortcut registration closed.".into());
        }
        let (owner, pending, session) = self
            .data
            .lock()
            .map(|d| (d.owner.clone(), d.pending.as_ref().map(|p| p.0.clone()), d.session.clone()))
            .unwrap_or_default();
        if let Some(path) = pending {
            self.bus.send(Call::new(&owner, &path, REQUEST, "Close", Vec::new()));
        }
        if !session.is_empty() {
            self.bus.send(Call::new(&owner, &session, SESSION, "Close", Vec::new()));
        }
        if let Ok(mut data) = self.data.lock() {
            data.responses.clear();
        }
        self.bus.disconnect();
    }

    async fn wait<T>(
        &self,
        pending: impl std::future::Future<Output = Result<T, String>>,
        timeout: Duration,
    ) -> Result<T, String> {
        let stopped = self.stopped.lock().map(|s| s.clone()).unwrap_or_default();
        let raced = futures_lite::future::or(pending, async move { Err(stopped.wait().await) });
        runtime::timeout(timeout, raced)
            .await
            .unwrap_or_else(|| Err("Shortcut permission request timed out. Try again.".into()))
    }

    async fn call(&self, call: Call) -> Result<dbus::Reply, BusError> {
        if self.closed.load(Ordering::Acquire) {
            return Err(BusError::new("Capture shortcut registration closed."));
        }
        let bus_call = self.bus.call(call);
        self.wait(async { bus_call.await.map_err(|e| e.message) }, CALL_TIMEOUT)
            .await
            .map_err(BusError::new)
    }

    async fn call_raw(&self, call: Call) -> Result<dbus::Reply, BusError> {
        if self.closed.load(Ordering::Acquire) {
            return Err(BusError::new("Capture shortcut registration closed."));
        }
        let bus_call = self.bus.call(call);
        let stopped = self.stopped.lock().map(|s| s.clone()).unwrap_or_default();
        let raced = futures_lite::future::or(bus_call, async move {
            Err(BusError::new(stopped.wait().await))
        });
        runtime::timeout(CALL_TIMEOUT, raced).await.unwrap_or_else(|| {
            Err(BusError::new("Shortcut permission request timed out. Try again."))
        })
    }

    fn portal_gone(self: &Arc<Self>) {
        if let Ok(mut stopped) = self.stopped.lock() {
            stopped.set("The desktop shortcut service restarted.".into());
            *stopped = Latch::default();
        }
        if let Ok(mut data) = self.data.lock() {
            data.owner.clear();
            data.session.clear();
            data.pending = None;
            data.responses.clear();
        }
        self.update(ShortcutState {
            registered: false,
            action_registered: Some(false),
            pending: true,
            message: Some("The desktop shortcut service restarted. Reconnecting…".into()),
            ..ShortcutState::default()
        });
        // Register goes to the well-known name, so it D-Bus-activates a portal that is not running.
        self.connect(false);
    }

    fn connect(self: &Arc<Self>, first: bool) -> Latch<()> {
        let connection = self.connection.fetch_add(1, Ordering::AcqRel) + 1;
        let done = Latch::default();
        let (shared, finished) = (self.clone(), done.clone());
        runtime::detach(async move {
            if let Err(error) = shared.initialize(first).await
                && shared.connection.load(Ordering::Acquire) == connection
            {
                shared.failed(&error);
            }
            finished.set(());
        });
        done
    }

    fn message(self: &Arc<Self>, message: Message) {
        let Message::Signal(signal) = message else { return };
        if self.closed.load(Ordering::Acquire) {
            return;
        }
        if signal.sender == dbus::DBUS
            && signal.interface == dbus::DBUS
            && signal.member == "NameOwnerChanged"
            && signal.body.first().and_then(Arg::as_str) == Some(PORTAL)
        {
            let owner = self.data.lock().map(|d| d.owner.clone()).unwrap_or_default();
            if !owner.is_empty() && signal.body.get(1).and_then(Arg::as_str) == Some(owner.as_str()) {
                self.portal_gone();
            }
            return;
        }
        let (owner, namespace, session, shortcut_id) = match self.data.lock() {
            Ok(d) => (d.owner.clone(), d.namespace.clone(), d.session.clone(), d.shortcut_id.clone()),
            Err(_) => return,
        };
        if owner.is_empty() || signal.sender != owner {
            return;
        }
        if signal.interface == REQUEST && signal.member == "Response" && signal.path.starts_with(&namespace) {
            if let Ok(mut data) = self.data.lock() {
                match &data.pending {
                    Some((path, latch)) if *path == signal.path => latch.set(signal.body),
                    _ if data.responses.len() < 8 => data.responses.push((signal.path, signal.body)),
                    _ => {}
                }
            }
            return;
        }
        if !session.is_empty() && signal.path == session && signal.interface == SESSION && signal.member == "Closed" {
            self.failed("Your desktop closed the capture shortcut. Retry the shortcut request.");
            return;
        }
        if signal.path != PATH
            || signal.interface != SHORTCUTS
            || signal.body.first().and_then(Arg::as_str) != Some(session.as_str())
        {
            return;
        }
        let state = self.state.lock().map(|s| s.clone()).unwrap_or_default();
        if signal.member == "Activated"
            && signal.signature == "osta{sv}"
            && signal.body.get(1).and_then(Arg::as_str) == Some(shortcut_id.as_str())
            && (state.registered || state.action_registered == Some(true))
        {
            (self.on_capture)();
        }
        if signal.member == "ShortcutsChanged" {
            match signal.body.get(1).map(shortcuts) {
                Some(Ok(list)) => self.bound(&list),
                Some(Err(error)) => self.failed(&error),
                None => self.failed("Invalid shortcut portal reply."),
            }
        }
    }

    fn bound(&self, list: &[(String, Option<String>)]) {
        let shortcut_id = self.data.lock().map(|d| d.shortcut_id.clone()).unwrap_or_default();
        let shortcut = list.iter().find(|(id, _)| *id == shortcut_id);
        if self.managed_by_hyprland {
            self.update(ShortcutState {
                registered: false,
                action_registered: Some(shortcut.is_some()),
                pending: false,
                message: Some(if shortcut.is_some() {
                    "Managed by Hyprland. Add the binding to your config and save it.".into()
                } else {
                    "Hyprland did not register the capture action. Check that xdg-desktop-portal-hyprland is running, then restart T3 Code.".into()
                }),
                ..ShortcutState::default()
            });
            return;
        }
        let label = shortcut
            .and_then(|(_, label)| label.as_deref())
            .map(str::trim)
            .filter(|label| !label.is_empty())
            .map(str::to_owned);
        let v2 = self.version() >= 2;
        self.update(ShortcutState {
            registered: label.is_some(),
            pending: false,
            message: Some(match &label {
                Some(label) => format!("Desktop shortcut: {label}"),
                None if v2 => "No shortcut is assigned. Open shortcut permissions to choose one.".into(),
                None => "No shortcut is assigned. Choose one in your desktop's shortcut settings.".into(),
            }),
            label,
            ..ShortcutState::default()
        });
    }

    async fn request(&self, member: &str, mut body: Vec<Arg>, mut options: Vec<(String, Arg)>) -> Result<Option<Arg>, String> {
        let token = format!("t3_{}", uuid::Uuid::new_v4().simple());
        let (owner, namespace) = self
            .data
            .lock()
            .map(|d| (d.owner.clone(), d.namespace.clone()))
            .unwrap_or_default();
        let latch: Latch<Vec<Arg>> = Latch::default();
        let expected = format!("{namespace}{token}");
        if let Ok(mut data) = self.data.lock() {
            data.pending = Some((expected.clone(), latch.clone()));
            data.responses.clear();
        }
        options.push(("handle_token".into(), Arg::str(token)));
        body.push(Arg::Dict(options));
        let mut completed = false;
        let mut path = expected.clone();
        let result = async {
            let reply = self
                .call(Call::new(&owner, PATH, SHORTCUTS, member, body))
                .await
                .map_err(|e| e.message)?;
            let handle = reply
                .body
                .first()
                .and_then(Arg::as_str)
                .ok_or("Missing shortcut portal reply.")?
                .to_owned();
            if !handle.starts_with(&namespace) {
                return Err("Invalid shortcut request handle.".to_owned());
            }
            if let Ok(mut data) = self.data.lock() {
                if let Some(pending) = &mut data.pending {
                    pending.0.clone_from(&handle);
                }
                if let Some(index) = data.responses.iter().position(|(p, _)| *p == handle) {
                    latch.set(data.responses.swap_remove(index).1);
                }
            }
            path = handle;
            let timeout = if member == "BindShortcuts" {
                CONSENT_TIMEOUT
            } else {
                CALL_TIMEOUT
            };
            let response = self.wait(async { Ok(latch.wait().await) }, timeout).await?;
            completed = true;
            let status = response.first().and_then(Arg::as_i64);
            let results = response.get(1).filter(|r| r.as_dict().is_some()).cloned();
            let (Some(status), Some(results)) = (status, results) else {
                return Err("Invalid shortcut portal reply.".to_owned());
            };
            if status != 0 {
                if member == "BindShortcuts" {
                    self.update(ShortcutState {
                        registered: false,
                        pending: false,
                        message: Some(if self.version() >= 2 {
                            "Shortcut permission wasn't granted. Open shortcut permissions to allow it.".into()
                        } else {
                            "Shortcut permission wasn't granted. Allow T3 Code in your desktop's shortcut settings.".into()
                        }),
                        ..ShortcutState::default()
                    });
                    return Ok(None);
                }
                return Err("Your desktop could not create a capture shortcut session.".into());
            }
            Ok(Some(results))
        }
        .await;
        if let Ok(mut data) = self.data.lock()
            && data.pending.as_ref().is_some_and(|(_, l)| l.same(&latch))
        {
            if !completed && !self.closed.load(Ordering::Acquire) {
                self.bus.send(Call::new(&owner, &path, REQUEST, "Close", Vec::new()));
            }
            data.pending = None;
            data.responses.clear();
        }
        result
    }

    async fn initialize(self: &Arc<Self>, first: bool) -> Result<(), String> {
        if !session::sandboxed(&self.env) {
            let registered = self
                .call_raw(Call::new(
                    PORTAL,
                    PATH,
                    "org.freedesktop.host.portal.Registry",
                    "Register",
                    vec![Arg::str(self.app_id.clone()), Arg::Dict(Vec::new())],
                ))
                .await;
            if let Err(error) = registered
                && !(error.is_dbus("UnknownMethod") || error.is_dbus("UnknownInterface"))
            {
                return Err(error.message);
            }
        }
        let owner = self
            .call(Call::new(dbus::DBUS, dbus::DBUS_PATH, dbus::DBUS, "GetNameOwner", vec![Arg::str(PORTAL)]))
            .await
            .map_err(|e| e.message)?;
        let owner_name = owner.body.first().and_then(Arg::as_str).ok_or("Missing shortcut portal reply.")?.to_owned();
        let namespace = format!(
            "{PATH}/request/{}/",
            owner.destination.trim_start_matches(':').replace('.', "_")
        );
        if let Ok(mut data) = self.data.lock() {
            data.owner.clone_from(&owner_name);
            data.namespace.clone_from(&namespace);
        }
        let version = self
            .call(Call::new(
                &owner_name,
                PATH,
                dbus::PROPERTIES,
                "Get",
                vec![Arg::str(SHORTCUTS), Arg::str("version")],
            ))
            .await
            .map_err(|e| e.message)?;
        let version = version.body.first().and_then(Arg::as_u32).ok_or("Invalid shortcut portal reply.")?;
        if let Ok(mut data) = self.data.lock() {
            data.version = version;
        }
        let mut rules = vec![format!("type='signal',sender='{owner_name}',path_namespace='{PATH}'")];
        if first {
            rules.push(format!(
                "type='signal',sender='{}',interface='{}',member='NameOwnerChanged',arg0='{PORTAL}'",
                dbus::DBUS,
                dbus::DBUS
            ));
        }
        for rule in rules {
            self.call(Call::new(dbus::DBUS, dbus::DBUS_PATH, dbus::DBUS, "AddMatch", vec![Arg::Str(rule)]))
                .await
                .map_err(|e| e.message)?;
        }
        let created = self
            .request(
                "CreateSession",
                Vec::new(),
                vec![(
                    "session_handle_token".into(),
                    Arg::Str(format!("t3_capture_{}", uuid::Uuid::new_v4().simple())),
                )],
            )
            .await?
            .ok_or("Your desktop could not create a capture shortcut session.")?;
        let session = created
            .get("session_handle")
            .and_then(Arg::as_str)
            .ok_or("Invalid shortcut portal reply.")?
            .to_owned();
        if !session.starts_with(&namespace.replace("/request/", "/session/")) {
            return Err("Invalid shortcut session handle.".into());
        }
        let shortcut_id = if self.managed_by_hyprland {
            HYPRLAND_CAPTURE_ACTION.to_owned()
        } else {
            format!("t3-snap-shot-{}", &hex::encode(sha2::Sha256::digest(self.trigger.as_bytes()))[..16])
        };
        if let Ok(mut data) = self.data.lock() {
            data.session.clone_from(&session);
            data.shortcut_id.clone_from(&shortcut_id);
        }
        let mut description = vec![("description".to_owned(), Arg::str("Capture a window"))];
        if !self.managed_by_hyprland {
            description.push(("preferred_trigger".into(), Arg::Str(self.trigger.clone())));
        }
        // Every session must bind, even when the desktop remembers this shortcut's approval.
        let bound = self
            .request(
                "BindShortcuts",
                vec![
                    Arg::Path(session),
                    Arg::Array(
                        "(sa{sv})".into(),
                        vec![Arg::Struct(vec![Arg::Str(shortcut_id), Arg::Dict(description)])],
                    ),
                    Arg::str(""),
                ],
                Vec::new(),
            )
            .await?;
        if let Some(bound) = bound {
            let list = bound.get("shortcuts").map(shortcuts).ok_or("Invalid shortcut portal reply.")??;
            self.bound(&list);
        }
        Ok(())
    }
}

impl PortalShortcut {
    pub fn start(
        app_id: &str,
        trigger: String,
        bus: SharedBus,
        env: Env,
        managed_by_hyprland: bool,
        on_capture: Arc<dyn Fn() + Send + Sync>,
        on_change: Arc<dyn Fn() + Send + Sync>,
    ) -> PortalShortcut {
        let shared = Arc::new(Shared {
            app_id: app_id.into(),
            trigger,
            managed_by_hyprland,
            bus: bus.clone(),
            env,
            on_capture,
            on_change,
            state: Mutex::new(ShortcutState {
                registered: false,
                pending: true,
                message: Some(if managed_by_hyprland {
                    "Connecting to Hyprland shortcuts…".into()
                } else {
                    "Waiting for shortcut permission. Approve the desktop prompt if one appears.".into()
                }),
                ..ShortcutState::default()
            }),
            data: Mutex::default(),
            closed: AtomicBool::new(false),
            connection: AtomicU64::new(0),
            stopped: Mutex::default(),
        });
        let messages = bus.messages();
        let weak = Arc::downgrade(&shared);
        runtime::detach(async move {
            while let Ok(message) = messages.recv().await {
                let Some(shared) = weak.upgrade() else { return };
                if shared.closed.load(Ordering::Acquire) {
                    return;
                }
                shared.message(message);
            }
        });
        let closed = bus.closed();
        let weak = Arc::downgrade(&shared);
        runtime::detach(async move {
            let error = closed.wait().await;
            if let Some(shared) = weak.upgrade() {
                shared.failed(&error.message);
            }
        });
        let _ready = shared.connect(true);
        PortalShortcut {
            shared,
            #[cfg(test)]
            ready: _ready,
        }
    }

    pub fn state(&self) -> ShortcutState {
        self.shared.state.lock().map(|s| s.clone()).unwrap_or_default()
    }

    pub fn has_session(&self) -> bool {
        self.shared.has_session()
    }

    /// Opens the desktop's shortcut permissions (`ConfigureShortcuts`, portal v2).
    pub async fn configure(&self) -> Result<(), String> {
        if self.shared.managed_by_hyprland {
            return Err("Change the capture binding in your Hyprland config, then save it.".into());
        }
        if !self.has_session() || self.shared.version() < 2 {
            return Err("Open your desktop's shortcut settings and allow T3 Code's capture shortcut.".into());
        }
        let (owner, session) = self
            .shared
            .data
            .lock()
            .map(|d| (d.owner.clone(), d.session.clone()))
            .unwrap_or_default();
        self.shared
            .call(Call::new(
                &owner,
                PATH,
                SHORTCUTS,
                "ConfigureShortcuts",
                vec![Arg::Path(session), Arg::str(""), Arg::Dict(Vec::new())],
            ))
            .await
            .map(|_| ())
            .map_err(|e| e.message)
    }

    pub fn close(&self) {
        self.shared.close();
    }
}

impl Drop for PortalShortcut {
    fn drop(&mut self) {
        self.shared.close();
    }
}

#[cfg(test)]
mod tests {
    use super::super::fake::FakeBus;
    use super::super::session::tests::env;
    use super::*;
    use crate::snapshot::runtime::block_on;
    use std::sync::atomic::AtomicUsize;

    const ROOT: &str = "/org/freedesktop/portal/desktop";

    #[derive(Clone)]
    struct Portal {
        version: u32,
        auto_bind: bool,
        actual_label: String,
        bind_status: u32,
        foreign_handle: bool,
        owner: String,
        registry_error: Option<BusError>,
    }

    impl Default for Portal {
        fn default() -> Self {
            Portal {
                version: 2,
                auto_bind: true,
                actual_label: "Ctrl+Shift+2".into(),
                bind_status: 0,
                foreign_handle: false,
                owner: ":1.2".into(),
                registry_error: None,
            }
        }
    }

    #[derive(Default)]
    struct Seen {
        session: String,
        request_path: String,
        bound_id: String,
    }

    struct Harness {
        bus: Arc<FakeBus>,
        portal: Arc<Mutex<Portal>>,
        seen: Arc<Mutex<Seen>>,
        captures: Arc<AtomicUsize>,
        changes: Arc<AtomicUsize>,
        client: PortalShortcut,
    }

    fn respond_bind(bus: &FakeBus, portal: &Portal, seen: &Seen, status: u32) {
        bus.signal(
            &portal.owner,
            &seen.request_path,
            REQUEST,
            "Response",
            "ua{sv}",
            vec![
                Arg::U32(status),
                dbus::dict(vec![(
                    "shortcuts",
                    Arg::Array(
                        "(sa{sv})".into(),
                        vec![Arg::Struct(vec![
                            Arg::Str(seen.bound_id.clone()),
                            dbus::dict(vec![
                                ("description", Arg::str("Capture a window")),
                                ("trigger_description", Arg::Str(portal.actual_label.clone())),
                            ]),
                        ])],
                    ),
                )]),
            ],
        );
    }

    fn start_with(portal: Portal, trigger: &str, hyprland: bool) -> Harness {
        let portal = Arc::new(Mutex::new(portal));
        let seen: Arc<Mutex<Seen>> = Arc::default();
        let bus = {
            let (portal, seen) = (portal.clone(), seen.clone());
            FakeBus::new(move |bus, call| {
                let p = portal.lock().unwrap().clone();
                match call.member.as_str() {
                    "Register" => p.registry_error.map_or(Ok(vec![]), Err),
                    "GetNameOwner" => Ok(vec![Arg::Str(p.owner)]),
                    "Get" => Ok(vec![Arg::Variant(Box::new(Arg::U32(p.version)))]),
                    "AddMatch" | "ConfigureShortcuts" => Ok(vec![]),
                    member => {
                        let options = call.body.last().unwrap();
                        let token = options.get("handle_token").and_then(Arg::as_str).unwrap();
                        let path = format!("{ROOT}/request/1_23/{token}");
                        if member == "CreateSession" {
                            let session = format!(
                                "{ROOT}/session/1_23/{}",
                                options.get("session_handle_token").and_then(Arg::as_str).unwrap()
                            );
                            seen.lock().unwrap().session.clone_from(&session);
                            bus.signal(
                                &p.owner,
                                &path,
                                REQUEST,
                                "Response",
                                "ua{sv}",
                                vec![
                                    Arg::U32(0),
                                    dbus::dict(vec![(
                                        "session_handle",
                                        Arg::Str(if p.foreign_handle {
                                            format!("{ROOT}/session/9_9/other")
                                        } else {
                                            session
                                        }),
                                    )]),
                                ],
                            );
                        } else if member == "BindShortcuts" {
                            let id = call.body[1].as_list().unwrap()[0].as_list().unwrap()[0]
                                .as_str()
                                .unwrap()
                                .to_owned();
                            {
                                let mut seen = seen.lock().unwrap();
                                seen.bound_id = id;
                                seen.request_path.clone_from(&path);
                            }
                            if p.auto_bind {
                                respond_bind(bus, &p, &seen.lock().unwrap(), p.bind_status);
                            }
                        } else {
                            return Err(BusError::new(format!("Unexpected call: {member}")));
                        }
                        Ok(vec![Arg::Path(path)])
                    }
                }
            })
        };
        let captures = Arc::new(AtomicUsize::new(0));
        let changes = Arc::new(AtomicUsize::new(0));
        let client = {
            let (captures, changes) = (captures.clone(), changes.clone());
            PortalShortcut::start(
                "com.t3tools.T3Code",
                trigger.into(),
                bus.clone(),
                env(&[]),
                hyprland,
                Arc::new(move || {
                    captures.fetch_add(1, Ordering::SeqCst);
                }),
                Arc::new(move || {
                    changes.fetch_add(1, Ordering::SeqCst);
                }),
            )
        };
        Harness {
            bus,
            portal,
            seen,
            captures,
            changes,
            client,
        }
    }

    fn start(portal: Portal) -> Harness {
        start_with(portal, "CTRL+SHIFT+2", false)
    }

    /// Lets the message task drain what the fake bus published.
    fn settle() {
        for _ in 0..50 {
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    impl Harness {
        fn activate_as(&self, id: &str, session: &str, sender: &str) {
            self.bus.signal(
                sender,
                ROOT,
                SHORTCUTS,
                "Activated",
                "osta{sv}",
                vec![Arg::Path(session.into()), Arg::str(id), Arg::U64(1), Arg::Dict(Vec::new())],
            );
            settle();
        }

        fn activate(&self) {
            let (id, session) = {
                let seen = self.seen.lock().unwrap();
                (seen.bound_id.clone(), seen.session.clone())
            };
            let owner = self.portal.lock().unwrap().owner.clone();
            self.activate_as(&id, &session, &owner);
        }

        fn changed(&self, shortcuts: Vec<Arg>) {
            let session = self.seen.lock().unwrap().session.clone();
            let owner = self.portal.lock().unwrap().owner.clone();
            self.bus.signal(
                &owner,
                ROOT,
                SHORTCUTS,
                "ShortcutsChanged",
                "oa(sa{sv})",
                vec![Arg::Path(session), Arg::Array("(sa{sv})".into(), shortcuts)],
            );
            settle();
        }

        fn ready(&self) {
            block_on(self.client.ready.wait());
            settle();
        }

        fn captured(&self) -> usize {
            self.captures.load(Ordering::SeqCst)
        }

        fn binds(&self) -> Vec<Call> {
            self.bus
                .calls
                .lock()
                .unwrap()
                .iter()
                .filter(|c| c.member == "BindShortcuts")
                .cloned()
                .collect()
        }
    }

    #[test]
    fn accepts_hyprlands_action_only_binding() {
        let h = start_with(
            Portal {
                actual_label: String::new(),
                ..Portal::default()
            },
            "CTRL+SHIFT+2",
            true,
        );
        h.ready();
        let state = h.client.state();
        assert_eq!(
            (state.registered, state.action_registered, state.pending, state.can_retry),
            (false, Some(true), false, Some(false))
        );
        assert_eq!(h.seen.lock().unwrap().bound_id, "capture-window");
        assert_eq!(
            h.binds()[0].body[1],
            Arg::Array(
                "(sa{sv})".into(),
                vec![Arg::Struct(vec![
                    Arg::str("capture-window"),
                    dbus::dict(vec![("description", Arg::str("Capture a window"))]),
                ])]
            )
        );
        let session = h.seen.lock().unwrap().session.clone();
        h.activate_as("wrong", &session, ":1.2");
        h.activate_as("capture-window", &session, ":1.999");
        assert_eq!(h.captured(), 0);
        h.activate();
        assert_eq!(h.captured(), 1);
        assert!(block_on(h.client.configure()).unwrap_err().contains("Hyprland config"));
        h.changed(Vec::new());
        h.activate();
        assert_eq!(h.captured(), 1);
        assert_eq!(h.client.state().action_registered, Some(false));
    }

    #[test]
    fn reads_the_actual_assigned_shortcut() {
        let h = start(Portal {
            auto_bind: false,
            actual_label: "Ctrl+Shift+7".into(),
            ..Portal::default()
        });
        while h.binds().is_empty() {
            std::thread::yield_now();
        }
        settle();
        assert!(!h.client.state().registered);
        assert!(h.client.state().pending);
        let portal = h.portal.lock().unwrap().clone();
        respond_bind(&h.bus, &portal, &h.seen.lock().unwrap(), 0);
        h.ready();
        let state = h.client.state();
        assert_eq!(
            (state.registered, state.pending, state.label.as_deref()),
            (true, false, Some("Ctrl+Shift+7"))
        );
    }

    #[test]
    fn binds_only_the_requested_shortcut_with_a_stable_id() {
        let first = start(Portal::default());
        first.ready();
        first.client.close();
        let h = start(Portal::default());
        h.ready();
        assert_eq!(h.seen.lock().unwrap().bound_id, first.seen.lock().unwrap().bound_id);
        let binds = h.binds();
        assert_eq!(binds.len(), 1);
        assert_eq!(
            binds[0].body[1],
            Arg::Array(
                "(sa{sv})".into(),
                vec![Arg::Struct(vec![
                    Arg::Str(h.seen.lock().unwrap().bound_id.clone()),
                    dbus::dict(vec![
                        ("description", Arg::str("Capture a window")),
                        ("preferred_trigger", Arg::str("CTRL+SHIFT+2")),
                    ]),
                ])]
            )
        );
        h.activate();
        assert_eq!(h.captured(), 1);
        assert_eq!(h.bus.members()[0], "Register");
    }

    #[test]
    fn ignores_other_shortcuts_sessions_and_forged_activations() {
        let h = start(Portal::default());
        h.ready();
        let (id, session) = {
            let seen = h.seen.lock().unwrap();
            (seen.bound_id.clone(), seen.session.clone())
        };
        h.activate_as("stale-shortcut", &session, ":1.2");
        h.activate_as(&id, &format!("{ROOT}/session/9_9/other"), ":1.2");
        h.activate_as(&id, &session, ":1.999");
        assert_eq!(h.captured(), 0);
        h.activate();
        assert_eq!(h.captured(), 1);
    }

    #[test]
    fn replaces_a_binding_and_stops_the_old_callback() {
        let first = start(Portal::default());
        first.ready();
        first.client.close();
        let next = start_with(Portal::default(), "CTRL+SHIFT+8", false);
        next.ready();
        assert_ne!(next.seen.lock().unwrap().bound_id, first.seen.lock().unwrap().bound_id);
        first.activate();
        next.activate();
        assert_eq!(first.captured(), 0);
        assert_eq!(next.captured(), 1);
        assert!(
            first
                .bus
                .sends
                .lock()
                .unwrap()
                .iter()
                .any(|m| m.interface == SESSION && m.member == "Close")
        );
    }

    #[test]
    fn reports_a_denied_binding_and_offers_the_permissions_ui() {
        for status in [1, 2] {
            let h = start(Portal {
                bind_status: status,
                ..Portal::default()
            });
            h.ready();
            let state = h.client.state();
            assert_eq!((state.registered, state.pending, state.can_retry), (false, false, Some(true)));
            assert!(state.message.unwrap().contains("wasn't granted"));
            h.activate();
            assert_eq!(h.captured(), 0);
            block_on(h.client.configure()).unwrap();
            assert_eq!(h.bus.members().last().map(String::as_str), Some("ConfigureShortcuts"));
        }
    }

    #[test]
    fn a_remembered_empty_binding_is_unassigned_until_the_desktop_edits_it() {
        let h = start(Portal {
            actual_label: String::new(),
            ..Portal::default()
        });
        h.ready();
        assert!(!h.client.state().registered);
        h.activate();
        assert_eq!(h.captured(), 0);
        let id = h.seen.lock().unwrap().bound_id.clone();
        h.changed(vec![Arg::Struct(vec![
            Arg::Str(id),
            dbus::dict(vec![("trigger_description", Arg::str("Meta+F12"))]),
        ])]);
        assert_eq!(h.client.state().label.as_deref(), Some("Meta+F12"));
        assert!(h.client.state().registered);
        h.activate();
        assert_eq!(h.captured(), 1);
    }

    #[test]
    fn older_portals_capture_without_a_permissions_dialog() {
        let h = start(Portal {
            version: 1,
            ..Portal::default()
        });
        h.ready();
        let state = h.client.state();
        assert_eq!((state.registered, state.can_retry), (true, Some(false)));
        h.activate();
        assert_eq!(h.captured(), 1);
        h.changed(Vec::new());
        let state = h.client.state();
        assert_eq!(
            (state.registered, state.can_retry, state.message.as_deref()),
            (
                false,
                Some(false),
                Some("No shortcut is assigned. Choose one in your desktop's shortcut settings.")
            )
        );
        let session = h.seen.lock().unwrap().session.clone();
        h.bus.signal(":1.2", &session, SESSION, "Closed", "", Vec::new());
        settle();
        assert!(!h.client.has_session());
        assert_eq!(h.client.state().can_retry, Some(true));
    }

    #[test]
    fn closes_an_outstanding_consent_request_and_ignores_its_late_response() {
        let h = start(Portal {
            auto_bind: false,
            ..Portal::default()
        });
        while h.binds().is_empty() {
            std::thread::yield_now();
        }
        settle();
        h.client.close();
        let portal = h.portal.lock().unwrap().clone();
        respond_bind(&h.bus, &portal, &h.seen.lock().unwrap(), 0);
        h.ready();
        h.activate();
        assert_eq!(h.captured(), 0);
        let changes_after_close = h.changes.load(Ordering::SeqCst);
        assert_eq!(changes_after_close, 0);
        assert_eq!(h.bus.sends.lock().unwrap().iter().filter(|m| m.member == "Close").count(), 2);
        assert_eq!(h.bus.disconnected(), 1);
    }

    #[test]
    fn reconnects_when_the_portal_restarts() {
        let h = start(Portal::default());
        h.ready();
        h.bus.signal(
            dbus::DBUS,
            dbus::DBUS_PATH,
            dbus::DBUS,
            "NameOwnerChanged",
            "sss",
            vec![Arg::str(PORTAL), Arg::str(":1.2"), Arg::str("")],
        );
        settle();
        let state = h.client.state();
        assert!(!state.registered || state.message.as_deref() == Some("Desktop shortcut: Ctrl+Shift+2"));
        assert_eq!(h.bus.disconnected(), 0);
        for _ in 0..500 {
            if h.client.state().registered {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(h.client.state().registered);
        assert_eq!(h.bus.members().iter().filter(|m| *m == "CreateSession").count(), 2);
    }

    #[test]
    fn rebinds_a_hyprland_session_when_the_portal_restarts() {
        let h = start_with(Portal::default(), "CTRL+SHIFT+2", true);
        h.ready();
        let owner_changed = |from: &str, to: &str| {
            h.bus.signal(
                dbus::DBUS,
                dbus::DBUS_PATH,
                dbus::DBUS,
                "NameOwnerChanged",
                "sss",
                vec![Arg::str(PORTAL), Arg::str(from), Arg::str(to)],
            );
            settle();
        };
        // The replacement portal answers the reconnect's name lookup.
        h.portal.lock().unwrap().owner = ":1.3".into();
        owner_changed(":1.2", "");
        owner_changed("", ":1.3");
        for _ in 0..500 {
            if h.client.state().action_registered == Some(true) {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(h.client.state().action_registered, Some(true));
        assert_eq!(h.bus.members().iter().filter(|m| *m == "CreateSession").count(), 2);
        h.activate();
        assert_eq!(h.captured(), 1);
    }

    #[test]
    fn tolerates_old_portals_without_registry_but_not_denial() {
        let h = start(Portal {
            registry_error: Some(super::super::fake::unknown("UnknownMethod")),
            ..Portal::default()
        });
        h.ready();
        assert!(h.client.state().registered);
        let denied = start(Portal {
            registry_error: Some(BusError::named("org.freedesktop.portal.Error.NotAllowed", "App is not allowed")),
            ..Portal::default()
        });
        denied.ready();
        assert!(!denied.client.state().registered);
        assert!(!denied.bus.members().contains(&"CreateSession".to_owned()));
    }

    #[test]
    fn rejects_a_foreign_session_without_closing_it() {
        let h = start(Portal {
            foreign_handle: true,
            ..Portal::default()
        });
        h.ready();
        assert!(!h.client.state().registered);
        assert!(!h.bus.sends.lock().unwrap().iter().any(|m| m.path.contains("9_9")));
    }
}
