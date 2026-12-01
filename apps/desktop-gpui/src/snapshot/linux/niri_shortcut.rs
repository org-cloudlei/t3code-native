//! Niri's capture shortcut (`NiriCaptureShortcut.ts`): the user's Niri binding calls
//! `com.t3tools.SnapShot.Capture` on a bus name only this app owns.

use super::dbus::{BusError, Message, NameReply, SharedBus};
use super::session::{NIRI_CAPTURE_INTERFACE, NIRI_CAPTURE_PATH};
use crate::snapshot::runtime;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// A registered capture endpoint; dropping it releases the bus name.
pub struct Endpoint {
    bus: SharedBus,
    closed: Arc<AtomicBool>,
}

impl Endpoint {
    pub fn close(&self) {
        if !self.closed.swap(true, Ordering::AcqRel) {
            self.bus.disconnect();
        }
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        self.close();
    }
}

pub async fn start(
    app_id: &str,
    bus: SharedBus,
    on_capture: Arc<dyn Fn() + Send + Sync>,
    on_failure: Arc<dyn Fn() + Send + Sync>,
) -> Result<Endpoint, String> {
    let closed = Arc::new(AtomicBool::new(false));
    let endpoint = Endpoint {
        bus: bus.clone(),
        closed: closed.clone(),
    };
    let messages = bus.messages();
    {
        let (bus, closed) = (bus.clone(), closed.clone());
        runtime::detach(async move {
            while let Ok(message) = messages.recv().await {
                let Message::Call(call) = message else { continue };
                if call.path != NIRI_CAPTURE_PATH
                    || call.interface != NIRI_CAPTURE_INTERFACE
                    || call.member != "Capture"
                {
                    continue;
                }
                if !call.signature.is_empty() || !call.body.is_empty() {
                    bus.reply(
                        &call,
                        Err(BusError::named(
                            "org.freedesktop.DBus.Error.InvalidArgs",
                            "Capture takes no arguments.",
                        )),
                    );
                    continue;
                }
                if !closed.load(Ordering::Acquire) {
                    on_capture();
                }
                bus.reply(&call, Ok(Vec::new()));
            }
        });
    }
    {
        let (failure, closed) = (bus.closed(), closed.clone());
        runtime::detach(async move {
            failure.wait().await;
            if !closed.swap(true, Ordering::AcqRel) {
                on_failure();
            }
        });
    }
    let name = bus.request_name(&format!("{app_id}.SnapShot"));
    let failed = bus.closed();
    let raced = futures_lite::future::or(name, async move { Err(failed.wait().await) });
    match runtime::timeout(Duration::from_secs(5), raced).await {
        Some(Ok(NameReply::PrimaryOwner)) => Ok(endpoint),
        Some(Ok(NameReply::Other)) => {
            Err("Another T3 Code instance already owns the capture shortcut.".into())
        }
        Some(Err(error)) => Err(error.message),
        None => Err("Niri capture shortcut registration timed out.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::super::dbus::{Arg, Incoming};
    use super::super::fake::FakeBus;
    use super::*;
    use crate::snapshot::runtime::block_on;
    use std::sync::atomic::AtomicUsize;

    fn call(member: &str, body: Vec<Arg>) -> Incoming {
        Incoming {
            serial: 7,
            sender: ":1.50".into(),
            path: NIRI_CAPTURE_PATH.into(),
            interface: NIRI_CAPTURE_INTERFACE.into(),
            member: member.into(),
            signature: body.iter().map(Arg::signature).collect(),
            body,
        }
    }

    fn settle() {
        std::thread::sleep(Duration::from_millis(50));
    }

    #[test]
    fn captures_on_its_own_method_and_rejects_arguments() {
        let bus = FakeBus::new(|_, _| Ok(vec![]));
        let captures = Arc::new(AtomicUsize::new(0));
        let counted = captures.clone();
        let endpoint = block_on(start(
            "com.t3tools.T3Code",
            bus.clone(),
            Arc::new(move || {
                counted.fetch_add(1, Ordering::SeqCst);
            }),
            Arc::new(|| {}),
        ))
        .unwrap();
        assert_eq!(*bus.names.lock().unwrap(), vec!["com.t3tools.T3Code.SnapShot"]);
        bus.incoming(call("Capture", vec![]));
        bus.incoming(call("Capture", vec![Arg::str("x")]));
        bus.incoming(call("Other", vec![]));
        settle();
        assert_eq!(captures.load(Ordering::SeqCst), 1);
        let replies = bus.replies.lock().unwrap().clone();
        assert_eq!(replies.len(), 2);
        assert_eq!(replies[0].1, Ok(vec![]));
        assert!(replies[1].1.as_ref().unwrap_err().is_dbus("InvalidArgs"));
        endpoint.close();
        assert_eq!(bus.disconnected(), 1);
    }

    #[test]
    fn another_owner_keeps_the_name() {
        let bus = FakeBus::new(|_, _| Ok(vec![]));
        *bus.name_reply.lock().unwrap() = Ok(NameReply::Other);
        let error = block_on(start("com.t3tools.T3Code", bus.clone(), Arc::new(|| {}), Arc::new(|| {})))
            .err()
            .unwrap();
        assert!(error.contains("Another T3 Code instance"));
        assert_eq!(bus.disconnected(), 1);
    }

    #[test]
    fn reports_a_lost_bus() {
        let bus = FakeBus::new(|_, _| Ok(vec![]));
        let failures = Arc::new(AtomicUsize::new(0));
        let counted = failures.clone();
        let endpoint = block_on(start(
            "com.t3tools.T3Code",
            bus.clone(),
            Arc::new(|| {}),
            Arc::new(move || {
                counted.fetch_add(1, Ordering::SeqCst);
            }),
        ))
        .unwrap();
        bus.fail("Session bus disconnected");
        settle();
        assert_eq!(failures.load(Ordering::SeqCst), 1);
        drop(endpoint);
    }
}
