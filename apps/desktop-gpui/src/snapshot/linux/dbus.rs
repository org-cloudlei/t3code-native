//! The session bus as SnapShots' Linux backends use it: raw method calls, signals and match
//! rules, one connection per operation (the portal ties requests to the caller's unique name).
//! `Bus` is the seam tests fake, as the Electron tests fake dbus-next's `MessageBus`.

use crate::snapshot::runtime::Latch;
use futures_lite::future::Boxed as BoxFuture;
use std::sync::{Arc, Mutex};

pub const DBUS: &str = "org.freedesktop.DBus";
pub const DBUS_PATH: &str = "/org/freedesktop/DBus";
pub const PROPERTIES: &str = "org.freedesktop.DBus.Properties";

/// A D-Bus value. `Dict` is `a{sv}`: its values travel wrapped in variants.
#[derive(Clone, Debug, PartialEq)]
pub enum Arg {
    Str(String),
    Path(String),
    Bool(bool),
    U32(u32),
    I32(i32),
    U64(u64),
    F64(f64),
    Bytes(Vec<u8>),
    Variant(Box<Arg>),
    Dict(Vec<(String, Arg)>),
    /// An array of the given element signature.
    Array(String, Vec<Arg>),
    Struct(Vec<Arg>),
}

impl Arg {
    pub fn str(value: impl Into<String>) -> Arg {
        Arg::Str(value.into())
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Arg::Str(s) | Arg::Path(s) => Some(s),
            Arg::Variant(inner) => inner.as_str(),
            _ => None,
        }
    }

    pub fn as_u32(&self) -> Option<u32> {
        match self {
            Arg::U32(n) => Some(*n),
            Arg::Variant(inner) => inner.as_u32(),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Arg::U32(n) => Some(i64::from(*n)),
            Arg::I32(n) => Some(i64::from(*n)),
            Arg::U64(n) => i64::try_from(*n).ok(),
            Arg::Variant(inner) => inner.as_i64(),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Arg::Bool(b) => Some(*b),
            Arg::Variant(inner) => inner.as_bool(),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Arg::F64(n) => Some(*n),
            Arg::Variant(inner) => inner.as_f64(),
            _ => None,
        }
    }

    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Arg::Bytes(b) => Some(b),
            Arg::Variant(inner) => inner.as_bytes(),
            _ => None,
        }
    }

    pub fn as_dict(&self) -> Option<&[(String, Arg)]> {
        match self {
            Arg::Dict(entries) => Some(entries),
            Arg::Variant(inner) => inner.as_dict(),
            _ => None,
        }
    }

    pub fn as_list(&self) -> Option<&[Arg]> {
        match self {
            Arg::Array(_, items) | Arg::Struct(items) => Some(items),
            Arg::Variant(inner) => inner.as_list(),
            _ => None,
        }
    }

    /// A key of an `a{sv}`.
    pub fn get(&self, key: &str) -> Option<&Arg> {
        self.as_dict()?
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v)
    }

    #[cfg(test)]
    pub fn signature(&self) -> String {
        match self {
            Arg::Str(_) => "s".into(),
            Arg::Path(_) => "o".into(),
            Arg::Bool(_) => "b".into(),
            Arg::U32(_) => "u".into(),
            Arg::I32(_) => "i".into(),
            Arg::U64(_) => "t".into(),
            Arg::F64(_) => "d".into(),
            Arg::Bytes(_) => "ay".into(),
            Arg::Variant(_) => "v".into(),
            Arg::Dict(_) => "a{sv}".into(),
            Arg::Array(element, _) => format!("a{element}"),
            Arg::Struct(fields) => format!("({})", fields.iter().map(Arg::signature).collect::<String>()),
        }
    }
}

pub fn dict(entries: Vec<(&str, Arg)>) -> Arg {
    Arg::Dict(entries.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    pub destination: String,
    pub path: String,
    pub interface: String,
    pub member: String,
    pub body: Vec<Arg>,
}

impl Call {
    pub fn new(destination: &str, path: &str, interface: &str, member: &str, body: Vec<Arg>) -> Call {
        Call {
            destination: destination.into(),
            path: path.into(),
            interface: interface.into(),
            member: member.into(),
            body,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reply {
    pub body: Vec<Arg>,
    /// Our unique name, as the bus addressed the reply.
    pub destination: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Signal {
    pub sender: String,
    pub path: String,
    pub interface: String,
    pub member: String,
    pub signature: String,
    pub body: Vec<Arg>,
}

/// A method call addressed to us.
#[derive(Clone, Debug, PartialEq)]
pub struct Incoming {
    pub serial: u32,
    pub sender: String,
    pub path: String,
    pub interface: String,
    pub member: String,
    pub signature: String,
    pub body: Vec<Arg>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Message {
    Signal(Signal),
    Call(Incoming),
}

#[derive(Clone, Debug, PartialEq)]
pub struct BusError {
    /// The D-Bus error name, for an error reply.
    pub name: Option<String>,
    pub message: String,
}

impl BusError {
    pub fn new(message: impl Into<String>) -> Self {
        BusError {
            name: None,
            message: message.into(),
        }
    }

    pub fn named(name: &str, message: impl Into<String>) -> Self {
        BusError {
            name: Some(name.into()),
            message: message.into(),
        }
    }

    /// An error reply from `org.freedesktop.DBus.Error.<suffix>`.
    pub fn is_dbus(&self, suffix: &str) -> bool {
        self.name.as_deref() == Some(&format!("{DBUS}.Error.{suffix}"))
    }
}

impl std::fmt::Display for BusError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameReply {
    PrimaryOwner,
    Other,
}

pub trait Bus: Send + Sync + 'static {
    fn call(&self, call: Call) -> BoxFuture<Result<Reply, BusError>>;
    /// A call without a reply (`NO_REPLY_EXPECTED`).
    fn send(&self, call: Call);
    /// Every signal and incoming call from now on.
    fn messages(&self) -> async_channel::Receiver<Message>;
    fn reply(&self, to: &Incoming, result: Result<Vec<Arg>, BusError>);
    fn request_name(&self, name: &str) -> BoxFuture<Result<NameReply, BusError>>;
    /// Set when the connection fails or closes.
    fn closed(&self) -> Latch<BusError>;
    fn disconnect(&self);
}

pub type SharedBus = Arc<dyn Bus>;

/// Fans incoming messages out to every subscriber.
#[derive(Default)]
pub struct Subscribers(Mutex<Vec<async_channel::Sender<Message>>>);

impl Subscribers {
    pub fn subscribe(&self) -> async_channel::Receiver<Message> {
        let (tx, rx) = async_channel::unbounded();
        if let Ok(mut list) = self.0.lock() {
            list.push(tx);
        }
        rx
    }

    pub fn publish(&self, message: Message) {
        if let Ok(mut list) = self.0.lock() {
            list.retain(|tx| tx.try_send(message.clone()).is_ok());
        }
    }

    pub fn clear(&self) {
        if let Ok(mut list) = self.0.lock() {
            list.clear();
        }
    }
}

type PendingCalls = Arc<Mutex<Vec<((String, u32), zbus::Message)>>>;

/// The real session bus through zbus.
pub struct ZBus {
    connection: Mutex<Option<zbus::Connection>>,
    subscribers: Arc<Subscribers>,
    closed: Latch<BusError>,
    /// Calls addressed to us that still await a reply, by sender and serial.
    calls: PendingCalls,
}

impl ZBus {
    pub async fn connect() -> Result<SharedBus, BusError> {
        let connection = zbus::Connection::session()
            .await
            .map_err(|e| BusError::new(e.to_string()))?;
        let subscribers = Arc::new(Subscribers::default());
        let closed = Latch::default();
        let calls = PendingCalls::default();
        let stream = zbus::MessageStream::from(&connection);
        {
            let (subscribers, closed, calls) = (subscribers.clone(), closed.clone(), calls.clone());
            crate::snapshot::runtime::detach(async move {
                use futures_lite::StreamExt;
                let mut stream = stream;
                while let Some(message) = stream.next().await {
                    let Ok(message) = message else { break };
                    let Some(decoded) = incoming(&message) else { continue };
                    if let Message::Call(call) = &decoded
                        && let Ok(mut calls) = calls.lock()
                    {
                        if calls.len() >= 32 {
                            calls.remove(0);
                        }
                        calls.push(((call.sender.clone(), call.serial), message.clone()));
                    }
                    subscribers.publish(decoded);
                }
                closed.set(BusError::new("The session bus disconnected."));
                subscribers.clear();
            });
        }
        Ok(Arc::new(ZBus {
            connection: Mutex::new(Some(connection)),
            subscribers,
            closed,
            calls,
        }))
    }

    fn connection(&self) -> Option<zbus::Connection> {
        self.connection.lock().ok()?.clone()
    }
}

impl Bus for ZBus {
    fn call(&self, call: Call) -> BoxFuture<Result<Reply, BusError>> {
        let connection = self.connection();
        Box::pin(async move {
            let connection =
                connection.ok_or_else(|| BusError::new("The session bus disconnected."))?;
            let body = build(&call)?;
            let destination = connection
                .unique_name()
                .map(|name| name.to_string())
                .unwrap_or_default();
            let reply = connection
                .call_method(
                    Some(call.destination.as_str()),
                    call.path.as_str(),
                    Some(call.interface.as_str()),
                    call.member.as_str(),
                    &body,
                )
                .await
                .map_err(|error| match error {
                    zbus::Error::MethodError(name, detail, _) => BusError {
                        name: Some(name.to_string()),
                        message: detail.unwrap_or_else(|| name.to_string()),
                    },
                    other => BusError::new(other.to_string()),
                })?;
            Ok(Reply {
                body: decode_body(&reply),
                destination,
            })
        })
    }

    fn send(&self, call: Call) {
        let Some(connection) = self.connection() else { return };
        crate::snapshot::runtime::detach(async move {
            let Ok(body) = build(&call) else { return };
            let message = (|| {
                zbus::Message::method_call(call.path.as_str(), call.member.as_str())?
                    .destination(call.destination.as_str())?
                    .interface(call.interface.as_str())?
                    .with_flags(zbus::message::Flags::NoReplyExpected)?
                    .build(&body)
            })();
            if let Ok(message) = message {
                let _ = connection.send(&message).await;
            }
        });
    }

    fn messages(&self) -> async_channel::Receiver<Message> {
        self.subscribers.subscribe()
    }

    fn reply(&self, to: &Incoming, result: Result<Vec<Arg>, BusError>) {
        let Some(connection) = self.connection() else { return };
        let key = (to.sender.clone(), to.serial);
        let call = self.calls.lock().ok().and_then(|mut calls| {
            let index = calls.iter().position(|(k, _)| *k == key)?;
            Some(calls.remove(index).1)
        });
        let Some(call) = call else { return };
        crate::snapshot::runtime::detach(async move {
            let header = call.header();
            let _ = match result {
                Ok(body) => match build(&Call::new("", "/", "", "", body)) {
                    Ok(body) => connection.reply(&header, &body).await,
                    Err(_) => return,
                },
                Err(error) => {
                    let name = error.name.unwrap_or_else(|| format!("{DBUS}.Error.Failed"));
                    let Ok(name) = zbus::names::ErrorName::try_from(name.as_str()) else { return };
                    connection.reply_error(&header, name, &error.message).await
                }
            };
        });
    }

    fn request_name(&self, name: &str) -> BoxFuture<Result<NameReply, BusError>> {
        let connection = self.connection();
        let name = name.to_owned();
        Box::pin(async move {
            let connection =
                connection.ok_or_else(|| BusError::new("The session bus disconnected."))?;
            let well_known = zbus::names::WellKnownName::try_from(name.as_str())
                .map_err(|e| BusError::new(e.to_string()))?;
            connection
                .request_name_with_flags(well_known, zbus::fdo::RequestNameFlags::DoNotQueue.into())
                .await
                .map(|reply| match reply {
                    zbus::fdo::RequestNameReply::PrimaryOwner => NameReply::PrimaryOwner,
                    _ => NameReply::Other,
                })
                .or_else(|error| match error {
                    zbus::Error::NameTaken => Ok(NameReply::Other),
                    other => Err(BusError::new(other.to_string())),
                })
        })
    }

    fn closed(&self) -> Latch<BusError> {
        self.closed.clone()
    }

    fn disconnect(&self) {
        let connection = self.connection.lock().ok().and_then(|mut c| c.take());
        self.closed.set(BusError::new("The session bus disconnected."));
        self.subscribers.clear();
        if let Some(connection) = connection {
            crate::snapshot::runtime::detach(async move {
                let _ = connection.close().await;
            });
        }
    }
}

fn build(call: &Call) -> Result<Body, BusError> {
    Ok(match structure(&call.body).map_err(|e| BusError::new(e.to_string()))? {
        Some(body) => Body::Struct(body),
        None => Body::Empty,
    })
}

/// A message body: the fields of a structure, or nothing.
enum Body {
    Empty,
    Struct(zvariant::Structure<'static>),
}

impl serde::Serialize for Body {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Body::Empty => ().serialize(serializer),
            Body::Struct(body) => body.serialize(serializer),
        }
    }
}

impl zvariant::DynamicType for Body {
    fn signature(&self) -> zvariant::Signature {
        match self {
            Body::Empty => zvariant::Signature::Unit,
            Body::Struct(body) => zvariant::DynamicType::signature(body),
        }
    }
}

fn structure(args: &[Arg]) -> zvariant::Result<Option<zvariant::Structure<'static>>> {
    if args.is_empty() {
        return Ok(None);
    }
    let mut builder = zvariant::StructureBuilder::new();
    for arg in args {
        builder = builder.append_field(value(arg)?);
    }
    builder.build().map(Some)
}

fn signature(text: &str) -> zvariant::Result<zvariant::Signature> {
    zvariant::Signature::try_from(text).map_err(zvariant::Error::from)
}

fn value(arg: &Arg) -> zvariant::Result<zvariant::Value<'static>> {
    use zvariant::Value;
    Ok(match arg {
        Arg::Str(s) => Value::from(s.clone()),
        Arg::Path(p) => Value::ObjectPath(zvariant::ObjectPath::try_from(p.clone())?),
        Arg::Bool(b) => Value::from(*b),
        Arg::U32(n) => Value::from(*n),
        Arg::I32(n) => Value::from(*n),
        Arg::U64(n) => Value::from(*n),
        Arg::F64(n) => Value::from(*n),
        Arg::Bytes(bytes) => Value::from(bytes.clone()),
        Arg::Variant(inner) => Value::Value(Box::new(value(inner)?)),
        Arg::Dict(entries) => {
            let mut dict = zvariant::Dict::new(&signature("s")?, &signature("v")?);
            for (key, entry) in entries {
                dict.append(Value::from(key.clone()), Value::Value(Box::new(value(entry)?)))?;
            }
            Value::Dict(dict)
        }
        Arg::Array(element, items) => {
            let mut array = zvariant::Array::new(&signature(element)?);
            for item in items {
                array.append(value(item)?)?;
            }
            Value::Array(array)
        }
        Arg::Struct(fields) => {
            let mut builder = zvariant::StructureBuilder::new();
            for field in fields {
                builder = builder.append_field(value(field)?);
            }
            Value::Structure(builder.build()?)
        }
    })
}

fn arg(value: &zvariant::Value) -> Arg {
    use zvariant::Value;
    match value {
        Value::Str(s) => Arg::Str(s.to_string()),
        Value::ObjectPath(p) => Arg::Path(p.to_string()),
        Value::Signature(s) => Arg::Str(s.to_string()),
        Value::Bool(b) => Arg::Bool(*b),
        Value::U8(n) => Arg::U32(u32::from(*n)),
        Value::U16(n) => Arg::U32(u32::from(*n)),
        Value::U32(n) => Arg::U32(*n),
        Value::I16(n) => Arg::I32(i32::from(*n)),
        Value::I32(n) => Arg::I32(*n),
        Value::U64(n) => Arg::U64(*n),
        Value::I64(n) => i32::try_from(*n).map_or(Arg::F64(*n as f64), Arg::I32),
        Value::F64(n) => Arg::F64(*n),
        Value::Value(inner) => Arg::Variant(Box::new(arg(inner))),
        Value::Array(array) => {
            let element = array.element_signature().to_string();
            if element == "y" {
                Arg::Bytes(
                    array
                        .inner()
                        .iter()
                        .filter_map(|v| match v {
                            Value::U8(b) => Some(*b),
                            _ => None,
                        })
                        .collect(),
                )
            } else {
                Arg::Array(element, array.inner().iter().map(arg).collect())
            }
        }
        Value::Dict(dict) => Arg::Dict(
            dict.iter()
                .map(|(k, v)| {
                    let key = match k {
                        Value::Str(s) => s.to_string(),
                        other => format!("{other}"),
                    };
                    let value = match v {
                        Value::Value(inner) => arg(inner),
                        other => arg(other),
                    };
                    (key, value)
                })
                .collect(),
        ),
        Value::Structure(s) => Arg::Struct(s.fields().iter().map(arg).collect()),
        #[allow(unreachable_patterns)]
        _ => Arg::Str(String::new()),
    }
}

fn decode_body(message: &zbus::Message) -> Vec<Arg> {
    let body = message.body();
    if body.is_empty() {
        return Vec::new();
    }
    body.deserialize::<zvariant::Structure>()
        .map(|s| s.fields().iter().map(arg).collect())
        .unwrap_or_default()
}

fn incoming(message: &zbus::Message) -> Option<Message> {
    let header = message.header();
    let text = |value: Option<String>| value.unwrap_or_default();
    let signature = message.body().signature().to_string();
    let signature = signature
        .strip_prefix('(')
        .and_then(|s| s.strip_suffix(')'))
        .map(str::to_owned)
        .unwrap_or(signature);
    match message.message_type() {
        zbus::message::Type::Signal => Some(Message::Signal(Signal {
            sender: text(header.sender().map(|s| s.to_string())),
            path: text(header.path().map(|p| p.to_string())),
            interface: text(header.interface().map(|i| i.to_string())),
            member: text(header.member().map(|m| m.to_string())),
            signature,
            body: decode_body(message),
        })),
        zbus::message::Type::MethodCall => Some(Message::Call(Incoming {
            serial: header.primary().serial_num().get(),
            sender: text(header.sender().map(|s| s.to_string())),
            path: text(header.path().map(|p| p.to_string())),
            interface: text(header.interface().map(|i| i.to_string())),
            member: text(header.member().map(|m| m.to_string())),
            signature,
            body: decode_body(message),
        })),
        _ => None,
    }
}

/// Against a real bus: `dbus-run-session -- cargo test zbus_round_trips -- --ignored`.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot::runtime::block_on;

    #[test]
    #[ignore]
    fn zbus_round_trips_calls_replies_and_errors() {
        block_on(async {
            let server = ZBus::connect().await.unwrap();
            let client = ZBus::connect().await.unwrap();
            assert_eq!(
                server.request_name("com.t3tools.SnapShotTest").await.unwrap(),
                NameReply::PrimaryOwner
            );
            assert_eq!(
                client.request_name("com.t3tools.SnapShotTest").await.unwrap(),
                NameReply::Other
            );
            let incoming = server.messages();
            let echo = server.clone();
            crate::snapshot::runtime::detach(async move {
                while let Ok(Message::Call(call)) = incoming.recv().await {
                    if call.member == "Fail" {
                        echo.reply(&call, Err(BusError::named("org.freedesktop.DBus.Error.InvalidArgs", "No.")));
                    } else {
                        echo.reply(&call, Ok(call.body.clone()));
                    }
                }
            });
            let body = vec![
                Arg::str("handle"),
                dict(vec![
                    ("handle_token", Arg::str("t3_x")),
                    ("interactive", Arg::Bool(false)),
                    ("target", Arg::U32(8)),
                ]),
                Arg::Array(
                    "(sa{sv})".into(),
                    vec![Arg::Struct(vec![
                        Arg::str("capture-window"),
                        dict(vec![("description", Arg::str("Capture a window"))]),
                    ])],
                ),
                Arg::Bytes(vec![137, 80, 78, 71]),
                Arg::F64(0.25),
                Arg::Path("/org/freedesktop/portal/desktop/session/1_2/t3".into()),
            ];
            let reply = client
                .call(Call::new("com.t3tools.SnapShotTest", "/com/t3tools/SnapShot", "com.t3tools.SnapShot", "Echo", body.clone()))
                .await
                .unwrap();
            assert_eq!(reply.body, body);
            assert!(reply.destination.starts_with(':'));
            let empty = client
                .call(Call::new("com.t3tools.SnapShotTest", "/com/t3tools/SnapShot", "com.t3tools.SnapShot", "Capture", Vec::new()))
                .await
                .unwrap();
            assert!(empty.body.is_empty());
            let error = client
                .call(Call::new("com.t3tools.SnapShotTest", "/com/t3tools/SnapShot", "com.t3tools.SnapShot", "Fail", Vec::new()))
                .await
                .unwrap_err();
            assert!(error.is_dbus("InvalidArgs"), "{error:?}");
            let owner = client
                .call(Call::new(DBUS, DBUS_PATH, DBUS, "GetNameOwner", vec![Arg::str("com.t3tools.SnapShotTest")]))
                .await
                .unwrap();
            assert!(owner.body[0].as_str().is_some_and(|name| name.starts_with(':')));
            let properties = client
                .call(Call::new(DBUS, DBUS_PATH, PROPERTIES, "GetAll", vec![Arg::str(DBUS)]))
                .await
                .unwrap();
            assert!(properties.body[0].get("Features").is_some(), "{properties:?}");
            let missing = client
                .call(Call::new("org.example.Missing", "/", "org.example.Missing", "Nope", Vec::new()))
                .await
                .unwrap_err();
            assert!(missing.is_dbus("ServiceUnknown"), "{missing:?}");
            client.disconnect();
            assert!(client.closed().get().is_some());
        });
    }
}
