//! The KDE and Hyprland helpers' capture overlay (`NativeCaptureFeedback.ts`): a short-lived
//! child that flashes the captured window and flies it into T3 Code. `ready` and `landed` are
//! compositor receipts; a requested animation is not proof it started.

use super::capture::{Bounds, Frame};
use crate::snapshot::runtime::{self, Latch};
use futures_lite::future::Boxed as BoxFuture;
use std::io::{BufRead, Read, Write};
use std::path::PathBuf;
use std::process::{ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
pub struct Options {
    pub bounds: BoundsJson,
    pub pid: u32,
    pub flash: bool,
    pub animate: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
pub struct BoundsJson {
    pub x: i64,
    pub y: i64,
    pub width: i64,
    pub height: i64,
}

impl From<Bounds> for BoundsJson {
    fn from(b: Bounds) -> Self {
        BoundsJson {
            x: b.x,
            y: b.y,
            width: b.width,
            height: b.height,
        }
    }
}

/// A started overlay.
pub trait Effects: Send + Sync {
    fn animation_started(&self) -> bool;
    /// Set once the child has exited.
    fn closed(&self) -> Latch<()>;
    fn animate_to(&self, title: String, frame: Frame) -> BoxFuture<()>;
    fn complete(&self) -> BoxFuture<()>;
    fn close(&self);
}

pub trait StartEffects: Send + Sync + 'static {
    fn start(&self, executable: PathBuf, directory: PathBuf, options: Options) -> BoxFuture<Option<Arc<dyn Effects>>>;
}

pub struct Native;

impl StartEffects for Native {
    fn start(&self, executable: PathBuf, directory: PathBuf, options: Options) -> BoxFuture<Option<Arc<dyn Effects>>> {
        Box::pin(async move {
            start(executable, directory, options)
                .await
                .map(|overlay| Arc::new(overlay) as Arc<dyn Effects>)
        })
    }
}

pub struct Overlay {
    stdin: Mutex<Option<ChildStdin>>,
    pid: u32,
    /// `Some(animate)` once ready; `None` when it closed first.
    ready: Latch<Option<bool>>,
    closing: AtomicBool,
    flying: AtomicBool,
    landed: Latch<()>,
    exited: Latch<()>,
}

impl Overlay {
    fn write(&self, line: &str) {
        if let Ok(mut stdin) = self.stdin.lock()
            && let Some(pipe) = stdin.as_mut()
        {
            let _ = writeln!(pipe, "{line}").and_then(|_| pipe.flush());
        }
    }

    fn shut(&self) {
        if self.exited.get().is_some() || self.closing.swap(true, Ordering::AcqRel) {
            return;
        }
        self.ready.set(None);
        self.landed.set(());
        self.write(r#"{"command":"close"}"#);
        if let Ok(mut stdin) = self.stdin.lock() {
            stdin.take();
        }
        let (exited, pid) = (self.exited.clone(), self.pid);
        runtime::detach(async move {
            runtime::sleep(Duration::from_secs(1)).await;
            if exited.get().is_none() {
                // The child is ours, captured at spawn.
                unsafe {
                    libc::kill(pid as libc::pid_t, libc::SIGTERM);
                }
            }
        });
    }
}

impl Effects for Arc<Overlay> {
    fn animation_started(&self) -> bool {
        self.ready.get().flatten().unwrap_or(false)
    }

    fn closed(&self) -> Latch<()> {
        self.exited.clone()
    }

    fn animate_to(&self, title: String, frame: Frame) -> BoxFuture<()> {
        let overlay = self.clone();
        Box::pin(async move {
            if overlay.closing.load(Ordering::Acquire)
                || overlay.exited.get().is_some()
                || !overlay.animation_started()
            {
                return;
            }
            if !overlay.flying.swap(true, Ordering::AcqRel) {
                let command = serde_json::json!({"command": "animate", "title": title, "frame": frame});
                overlay.write(&command.to_string());
            }
            overlay.landed.wait().await;
        })
    }

    fn complete(&self) -> BoxFuture<()> {
        let overlay = self.clone();
        Box::pin(async move {
            if overlay.flying.load(Ordering::Acquire) {
                overlay.landed.wait().await;
            }
            overlay.shut();
            overlay.exited.wait().await;
        })
    }

    fn close(&self) {
        self.shut();
    }
}

/// `startNativeCaptureFeedback`: `None` when the compositor never confirms the overlay.
pub async fn start(executable: PathBuf, directory: PathBuf, options: Options) -> Option<Arc<Overlay>> {
    let mut child = Command::new(&executable)
        .arg("feedback")
        .arg(&directory)
        .arg(serde_json::to_string(&options).ok()?)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let stdout = child.stdout.take()?;
    let overlay = Arc::new(Overlay {
        stdin: Mutex::new(child.stdin.take()),
        pid: child.id(),
        ready: Latch::default(),
        closing: AtomicBool::new(false),
        flying: AtomicBool::new(false),
        landed: Latch::default(),
        exited: Latch::default(),
    });
    let reading = overlay.clone();
    let spawned = std::thread::Builder::new()
        .name("snapshot-feedback".into())
        .spawn(move || {
            let mut reader = std::io::BufReader::new(stdout);
            let mut line = String::new();
            loop {
                line.clear();
                match reader.by_ref().take(4097).read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) if line.len() > 4096 || !line.ends_with('\n') => {
                        reading.shut();
                        break;
                    }
                    Ok(_) => {}
                }
                let event: Option<serde_json::Value> = serde_json::from_str(line.trim_end()).ok();
                let name = event.as_ref().and_then(|e| e.get("event")).and_then(|e| e.as_str());
                match name {
                    Some("ready") => match event.as_ref().and_then(|e| e.get("animate")).and_then(|a| a.as_bool()) {
                        Some(animate) => reading.ready.set(Some(animate)),
                        None => reading.shut(),
                    },
                    Some("landed") => reading.landed.set(()),
                    _ => reading.shut(),
                }
            }
            let _ = child.wait();
            reading.ready.set(None);
            reading.landed.set(());
            reading.exited.set(());
        });
    if spawned.is_err() {
        return None;
    }
    for (after, only_unready) in [(Duration::from_secs(2), true), (Duration::from_secs(10), false)] {
        let overlay = Arc::downgrade(&overlay);
        runtime::detach(async move {
            runtime::sleep(after).await;
            if let Some(overlay) = overlay.upgrade()
                && !(only_unready && overlay.ready.get().is_some())
            {
                overlay.shut();
            }
        });
    }
    if overlay.ready.wait().await.is_none() {
        overlay.shut();
        overlay.exited.wait().await;
        return None;
    }
    Some(overlay)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot::runtime::block_on;

    fn script(body: &str) -> (super::super::session::TempDir, PathBuf) {
        let dir = super::super::session::TempDir::new("t3-feedback-test-").unwrap();
        let path = dir.path.join("helper");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        (dir, path)
    }

    /// `start` on a script this test just wrote. Another test's fork can hold the new file open
    /// for a moment, and exec then fails with ETXTBSY, so a refused spawn is retried briefly.
    fn start_script(helper: PathBuf, directory: PathBuf) -> Option<std::sync::Arc<super::Overlay>> {
        for _ in 0..50 {
            if let Some(overlay) = block_on(start(helper.clone(), directory.clone(), options())) {
                return Some(overlay);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        None
    }

    fn options() -> Options {
        Options {
            bounds: BoundsJson {
                x: -800,
                y: 0,
                width: 800,
                height: 600,
            },
            pid: 123,
            flash: true,
            animate: true,
        }
    }

    #[test]
    fn waits_for_readiness_and_landing_then_cleanup() {
        let (dir, helper) = script(
            r#"echo '{"event":"ready","animate":true}'
read -r animate
echo "$animate" > "$2/commands"
echo '{"event":"landed"}'
read -r close
echo "$close" >> "$2/commands""#,
        );
        let started = start_script(helper, dir.path.clone()).unwrap();
        assert!(started.animation_started());
        let frame = Frame {
            x: 0.1,
            y: 0.7,
            width: 0.2,
            height: 0.1,
        };
        block_on(started.animate_to("My \"Draft\"".into(), frame));
        block_on(started.complete());
        assert!(started.closed().get().is_some());
        let commands: Vec<serde_json::Value> = std::fs::read_to_string(dir.path.join("commands"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(
            commands,
            vec![
                serde_json::json!({"command": "animate", "title": "My \"Draft\"", "frame": {"x": 0.1, "y": 0.7, "width": 0.2, "height": 0.1}}),
                serde_json::json!({"command": "close"}),
            ]
        );
    }

    #[test]
    fn releases_waiters_if_the_overlay_closes_during_flight() {
        let (dir, helper) = script(
            r#"echo '{"event":"ready","animate":true}'
read -r animate
echo '{"event":"done"}'
read close"#,
        );
        let started = start_script(helper, dir.path.clone()).unwrap();
        block_on(started.animate_to("Draft".into(), Frame { x: 0., y: 0., width: 1., height: 1. }));
        block_on(started.complete());
        assert!(started.closed().get().is_some());
    }

    #[test]
    fn an_overlay_that_never_becomes_ready_is_not_started() {
        let (dir, helper) = script("read close");
        let begun = std::time::Instant::now();
        assert!(block_on(start(helper, dir.path.clone(), options())).is_none());
        assert!(begun.elapsed() < Duration::from_secs(5));
    }
}
