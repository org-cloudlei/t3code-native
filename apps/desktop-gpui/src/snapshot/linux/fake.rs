//! An event-driven fake of the session bus, as the Electron tests fake dbus-next.

use super::dbus::*;
use crate::snapshot::runtime::Latch;
use futures_lite::future::Boxed as BoxFuture;
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

type Answered = (Incoming, Result<Vec<Arg>, BusError>);
type Handler = Box<dyn FnMut(&FakeBus, &Call) -> Result<Vec<Arg>, BusError> + Send>;

pub struct FakeBus {
    pub calls: Mutex<Vec<Call>>,
    pub sends: Mutex<Vec<Call>>,
    pub replies: Mutex<Vec<Answered>>,
    pub disconnects: AtomicUsize,
    pub names: Mutex<Vec<String>>,
    pub name_reply: Mutex<Result<NameReply, BusError>>,
    /// Calls to these members wait for their latch before replying.
    pub gates: Mutex<HashMap<String, Latch<()>>>,
    pub destination: String,
    subscribers: Subscribers,
    closed: Latch<BusError>,
    handler: Mutex<Option<Handler>>,
}

impl FakeBus {
    pub fn new(
        handler: impl FnMut(&FakeBus, &Call) -> Result<Vec<Arg>, BusError> + Send + 'static,
    ) -> Arc<FakeBus> {
        Arc::new(FakeBus {
            calls: Mutex::default(),
            sends: Mutex::default(),
            replies: Mutex::default(),
            disconnects: AtomicUsize::new(0),
            names: Mutex::default(),
            name_reply: Mutex::new(Ok(NameReply::PrimaryOwner)),
            gates: Mutex::default(),
            destination: ":1.23".into(),
            subscribers: Subscribers::default(),
            closed: Latch::default(),
            handler: Mutex::new(Some(Box::new(handler))),
        })
    }

    pub fn signal(
        &self,
        sender: &str,
        path: &str,
        interface: &str,
        member: &str,
        signature: &str,
        body: Vec<Arg>,
    ) {
        self.subscribers.publish(Message::Signal(Signal {
            sender: sender.into(),
            path: path.into(),
            interface: interface.into(),
            member: member.into(),
            signature: signature.into(),
            body,
        }));
    }

    pub fn incoming(&self, call: Incoming) {
        self.subscribers.publish(Message::Call(call));
    }

    pub fn fail(&self, message: &str) {
        self.closed.set(BusError::new(message));
    }

    pub fn members(&self) -> Vec<String> {
        self.calls.lock().unwrap().iter().map(|c| c.member.clone()).collect()
    }

    pub fn disconnected(&self) -> usize {
        self.disconnects.load(Ordering::SeqCst)
    }

    pub fn gate(&self, member: &str) -> Latch<()> {
        let latch = Latch::default();
        self.gates.lock().unwrap().insert(member.into(), latch.clone());
        latch
    }
}

impl Bus for FakeBus {
    fn call(&self, call: Call) -> BoxFuture<Result<Reply, BusError>> {
        self.calls.lock().unwrap().push(call.clone());
        let mut handler = self.handler.lock().unwrap().take();
        let result = handler
            .as_mut()
            .map(|handler| handler(self, &call))
            .unwrap_or_else(|| Err(BusError::new("No handler")));
        *self.handler.lock().unwrap() = handler;
        let gate = self.gates.lock().unwrap().get(&call.member).cloned();
        let destination = self.destination.clone();
        Box::pin(async move {
            if let Some(gate) = gate {
                gate.wait().await;
            }
            result.map(|body| Reply { body, destination })
        })
    }

    fn send(&self, call: Call) {
        self.sends.lock().unwrap().push(call);
    }

    fn messages(&self) -> async_channel::Receiver<Message> {
        self.subscribers.subscribe()
    }

    fn reply(&self, to: &Incoming, result: Result<Vec<Arg>, BusError>) {
        self.replies.lock().unwrap().push((to.clone(), result));
    }

    fn request_name(&self, name: &str) -> BoxFuture<Result<NameReply, BusError>> {
        self.names.lock().unwrap().push(name.into());
        let reply = self.name_reply.lock().unwrap().clone();
        Box::pin(async move { reply })
    }

    fn closed(&self) -> Latch<BusError> {
        self.closed.clone()
    }

    fn disconnect(&self) {
        self.disconnects.fetch_add(1, Ordering::SeqCst);
        self.closed.set(BusError::new("Disconnected."));
    }
}

pub fn unknown(name: &str) -> BusError {
    BusError::named(&format!("{DBUS}.Error.{name}"), "Absent")
}
