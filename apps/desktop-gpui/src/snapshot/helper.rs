//! Native accessibility and Windows screen reads run in a child of this executable
//! (`SnapShotAccessibilityProcess.ts`, `RegionSnapShot.ts`): a stalled or crashing platform call
//! (cyclic trees cannot be interrupted) takes down the child, never the app. One warm standby
//! keeps a capture from paying for the start. On macOS the child is the app binary itself, so
//! it carries the app's Accessibility grant.

use super::accessibility::{self, Context, Request};
use super::runtime::Latch;
use std::io::{BufRead, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const FLAG: &str = "--snapshot-helper";
const ACCESSIBILITY_TIMEOUT: Duration = Duration::from_millis(3_000);
const START_TIMEOUT: Duration = Duration::from_millis(1_000);
const RESULT_TIMEOUT: Duration = Duration::from_millis(4_000);
const REGION_TIMEOUT: Duration = Duration::from_millis(15_000);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Accessibility,
    Region,
}

impl Kind {
    fn arg(self) -> &'static str {
        match self {
            Kind::Accessibility => "accessibility",
            Kind::Region => "region",
        }
    }
}

/// The handshake a helper child speaks on stdout, one line each.
#[derive(Debug, PartialEq)]
enum Line {
    Ready,
    Started,
    Result(String),
    Error(String),
}

fn parse_line(line: &str) -> Option<Line> {
    match line {
        "ready" => Some(Line::Ready),
        "started" => Some(Line::Started),
        _ => line
            .strip_prefix("result ")
            .map(|json| Line::Result(json.to_owned()))
            .or_else(|| line.strip_prefix("error ").map(|m| Line::Error(m.to_owned()))),
    }
}

enum Event {
    Line(Line),
    Exit,
    Request(String, Pending),
    Close,
}

/// A read in flight: `started` once the child has found its window (or given up), `result`
/// with the child's answer, `Err` when it failed or ran out of time.
#[derive(Clone, Default)]
pub struct Pending {
    pub started: Latch<()>,
    pub result: Latch<Result<String, String>>,
}

impl Pending {
    fn settled(result: Result<String, String>) -> Self {
        let pending = Pending::default();
        pending.started.set(());
        pending.result.set(result);
        pending
    }
}

/// How a helper child starts; tests swap in a script.
pub trait Spawner: Send + Sync + 'static {
    fn spawn(&self, kind: Kind) -> std::io::Result<Child>;
}

pub struct SelfSpawner;

impl Spawner for SelfSpawner {
    fn spawn(&self, kind: Kind) -> std::io::Result<Child> {
        Command::new(std::env::current_exe()?)
            .arg(FLAG)
            .arg(kind.arg())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
    }
}

/// One helper child, used for one request.
pub struct Process {
    events: mpsc::Sender<Event>,
    alive: Arc<AtomicBool>,
    settled: Arc<Mutex<Option<Result<String, String>>>>,
}

impl Process {
    pub fn start(spawner: &dyn Spawner, kind: Kind) -> Process {
        let (events, inbox) = mpsc::channel();
        let alive = Arc::new(AtomicBool::new(true));
        let settled = Arc::new(Mutex::new(None));
        let process = Process {
            events: events.clone(),
            alive: alive.clone(),
            settled: settled.clone(),
        };
        let unavailable = || {
            alive.store(false, Ordering::Release);
            if let Ok(mut slot) = settled.lock() {
                *slot = Some(Err(match kind {
                    Kind::Accessibility => String::new(),
                    Kind::Region => "Windows window capture is unavailable.".into(),
                }));
            }
        };
        let Ok(mut child) = spawner.spawn(kind) else {
            unavailable();
            return process;
        };
        let (Some(stdout), Some(stdin)) = (child.stdout.take(), child.stdin.take()) else {
            let _ = child.kill();
            unavailable();
            return process;
        };
        let reader = events.clone();
        let _ = std::thread::Builder::new()
            .name("snapshot-helper-read".into())
            .spawn(move || {
                for line in std::io::BufReader::new(stdout).lines() {
                    let Ok(line) = line else { break };
                    if let Some(line) = parse_line(line.trim_end())
                        && reader.send(Event::Line(line)).is_err()
                    {
                        return;
                    }
                }
                let _ = reader.send(Event::Exit);
            });
        let driven = std::thread::Builder::new()
            .name("snapshot-helper".into())
            .spawn(move || drive(kind, child, stdin, inbox, alive, settled));
        if driven.is_err() {
            process.alive.store(false, Ordering::Release);
        }
        process
    }

    pub fn alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    pub fn read(&self, request: String) -> Pending {
        if let Some(result) = self.settled.lock().ok().and_then(|slot| slot.clone()) {
            return Pending::settled(result);
        }
        let pending = Pending::default();
        if self.events.send(Event::Request(request, pending.clone())).is_err() {
            return Pending::settled(Err(String::new()));
        }
        pending
    }

    pub fn close(&self) {
        let _ = self.events.send(Event::Close);
    }
}

fn drive(
    kind: Kind,
    mut child: Child,
    mut stdin: ChildStdin,
    inbox: mpsc::Receiver<Event>,
    alive: Arc<AtomicBool>,
    settled: Arc<Mutex<Option<Result<String, String>>>>,
) {
    let mut ready = false;
    let mut request: Option<(String, Pending)> = None;
    let mut sent = false;
    let mut result_deadline: Option<Instant> = None;
    let mut start_deadline: Option<Instant> = None;
    let failure = |message: &str| -> Result<String, String> {
        Err(match kind {
            Kind::Accessibility => String::new(),
            Kind::Region => message.to_owned(),
        })
    };
    let outcome = loop {
        if ready
            && !sent
            && let Some((line, _)) = &request
        {
            sent = true;
            if kind == Kind::Accessibility {
                start_deadline = Some(Instant::now() + START_TIMEOUT);
            }
            if writeln!(stdin, "{line}").and_then(|_| stdin.flush()).is_err() {
                break failure("Windows window capture failed.");
            }
        }
        let deadline = [result_deadline, start_deadline].into_iter().flatten().min();
        let event = match deadline {
            Some(deadline) => {
                match inbox.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                    Ok(event) => event,
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        break failure("Windows window capture timed out. Try again.");
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break failure(""),
                }
            }
            None => match inbox.recv() {
                Ok(event) => event,
                Err(_) => break failure(""),
            },
        };
        match event {
            Event::Line(Line::Ready) => ready = true,
            Event::Line(Line::Started) => {
                start_deadline = None;
                if let Some((_, pending)) = &request {
                    pending.started.set(());
                }
            }
            Event::Line(Line::Result(json)) => break Ok(json),
            Event::Line(Line::Error(message)) => break failure(&message),
            Event::Exit => break failure("Windows window capture helper exited."),
            Event::Close => break failure("Windows window capture cancelled."),
            Event::Request(line, pending) => {
                if request.is_some() {
                    pending.started.set(());
                    pending
                        .result
                        .set(failure("Windows window capture helper already used."));
                    continue;
                }
                result_deadline = Some(
                    Instant::now()
                        + match kind {
                            Kind::Accessibility => RESULT_TIMEOUT,
                            Kind::Region => REGION_TIMEOUT,
                        },
                );
                request = Some((line, pending));
            }
        }
    };
    alive.store(false, Ordering::Release);
    if let Ok(mut slot) = settled.lock() {
        *slot = Some(outcome.clone());
    }
    if let Some((_, pending)) = request {
        pending.started.set(());
        pending.result.set(outcome);
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// A warm standby plus the children reading right now (`makeSnapShotAccessibilityProcessPool`).
pub struct Pool {
    kind: Kind,
    spawner: Arc<dyn Spawner>,
    inner: Mutex<PoolState>,
}

#[derive(Default)]
struct PoolState {
    standby: Option<Process>,
    active: Vec<Process>,
    closed: bool,
}

impl Pool {
    pub fn new(kind: Kind, spawner: Arc<dyn Spawner>) -> Self {
        Pool {
            kind,
            spawner,
            inner: Mutex::new(PoolState::default()),
        }
    }

    pub fn warm(&self) {
        let Ok(mut state) = self.inner.lock() else { return };
        if state.closed || state.standby.as_ref().is_some_and(Process::alive) {
            return;
        }
        state.standby = Some(Process::start(&*self.spawner, self.kind));
    }

    pub fn cool(&self) {
        let Ok(mut state) = self.inner.lock() else { return };
        if let Some(standby) = state.standby.take() {
            standby.close();
        }
    }

    pub fn read(&self, request: String) -> Pending {
        let process = {
            let Ok(mut state) = self.inner.lock() else {
                return Pending::settled(Err(String::new()));
            };
            if state.closed {
                return Pending::settled(Err(match self.kind {
                    Kind::Accessibility => String::new(),
                    Kind::Region => "Windows window capture is unavailable.".into(),
                }));
            }
            if self.kind == Kind::Region && state.active.iter().any(Process::alive) {
                return Pending::settled(Err(
                    "Windows window capture is still in progress. Try again.".into(),
                ));
            }
            state.active.retain(Process::alive);
            match state.standby.take().filter(Process::alive) {
                Some(process) => process,
                None => Process::start(&*self.spawner, self.kind),
            }
        };
        let pending = process.read(request);
        if let Ok(mut state) = self.inner.lock() {
            state.active.push(process);
        }
        self.warm();
        pending
    }

    pub fn close(&self) {
        let Ok(mut state) = self.inner.lock() else { return };
        if state.closed {
            return;
        }
        state.closed = true;
        if let Some(standby) = state.standby.take() {
            standby.close();
        }
        for process in state.active.drain(..) {
            process.close();
        }
    }
}

/// The accessibility read a capture waits on.
pub struct AccessibilityRead {
    pub started: Latch<()>,
    pub result: Latch<Option<Context>>,
}

pub fn read_accessibility(pool: &Pool, request: &Request) -> AccessibilityRead {
    let pending = match serde_json::to_string(request) {
        Ok(line) => pool.read(line),
        Err(_) => Pending::settled(Err(String::new())),
    };
    let result = Latch::default();
    let forward = result.clone();
    let raw = pending.result.clone();
    super::runtime::detach(async move {
        let context = raw
            .wait()
            .await
            .ok()
            .and_then(|json| serde_json::from_str::<Option<Context>>(&json).ok())
            .flatten();
        forward.set(context);
    });
    AccessibilityRead {
        started: pending.started,
        result,
    }
}

/// A region capture's PNG and its size.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct RegionShot {
    pub width: u32,
    pub height: u32,
    pub png: String,
}

/// The child's side: answers one request, then exits. Returns `false` for other arguments.
pub fn main(args: &[String]) -> bool {
    let Some(at) = args.iter().position(|arg| arg == FLAG) else {
        return false;
    };
    match args.get(at + 1).map(String::as_str) {
        Some("accessibility") => accessibility_child(),
        Some("region") => region_child(),
        _ => {}
    }
    true
}

fn say(line: &str) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}

fn request_line() -> Option<String> {
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line).ok()?;
    (!line.trim().is_empty()).then(|| line.trim_end().to_owned())
}

fn accessibility_child() {
    let desktop = Arc::new(native::Desktop::new());
    say("ready");
    let Some(line) = request_line() else { return };
    let mut started = false;
    let context = serde_json::from_str::<Request>(&line).ok().and_then(|request| {
        let located = accessibility::locate(&*desktop, &request);
        // The window is found while it is still in front; the walk may outlast the reveal.
        say("started");
        started = true;
        let (window, source, options) = located?;
        accessibility::read_window(desktop, window, source, options, &request, ACCESSIBILITY_TIMEOUT)
    });
    if !started {
        say("started");
    }
    say(&format!(
        "result {}",
        serde_json::to_string(&context).unwrap_or_else(|_| "null".into())
    ));
    // Walk threads may still be blocked inside a platform call; leave without joining them.
    std::process::exit(0);
}

fn region_child() {
    say("ready");
    let Some(line) = request_line() else { return };
    let region = serde_json::from_str::<accessibility::Rect>(&line);
    match region.map_err(|e| e.to_string()).and_then(native::capture_region) {
        Ok(shot) => say(&format!(
            "result {}",
            serde_json::to_string(&shot).unwrap_or_default()
        )),
        Err(message) => say(&format!(
            "error {}",
            if message.is_empty() {
                "Windows window capture failed.".to_owned()
            } else {
                message.replace('\n', " ")
            }
        )),
    }
    std::process::exit(0);
}

/// xa11y's `App` and `Element` as the reader's desktop.
mod native {
    use super::super::accessibility::{
        self as a11y, Checked, ElementInfo, FlatNode, MatchMode, OsPlatform, Rect,
    };
    use super::RegionShot;
    use std::time::Duration;
    use xa11y::AppExt;

    #[derive(Clone)]
    pub struct Window(xa11y::Element);

    impl a11y::Element for Window {
        fn info(&self) -> ElementInfo {
            let data = self.0.data();
            let states = &data.states;
            ElementInfo {
                role: Some(data.role.to_snake_case().to_owned()),
                name: data.name.clone(),
                value: data.value.clone(),
                description: data.description.clone(),
                bounds: data.bounds.map(rect),
                actions: data.actions.clone(),
                active: states.active,
                busy: states.busy,
                checked: states.checked.map(|checked| match checked {
                    xa11y::Toggled::On => Checked::On,
                    xa11y::Toggled::Off => Checked::Off,
                    _ => Checked::Mixed,
                }),
                editable: states.editable,
                enabled: states.enabled,
                expanded: states.expanded,
                focused: states.focused,
                selected: states.selected,
                visible: states.visible,
            }
        }

        fn children(&self) -> Option<Result<Vec<Self>, ()>> {
            Some(
                self.0
                    .children()
                    .map(|children| children.into_iter().map(Window).collect())
                    .map_err(|_| ()),
            )
        }
    }

    impl a11y::WindowCandidate for Window {
        fn window_name(&self) -> Option<String> {
            self.0.data().name.clone()
        }
        fn window_bounds(&self) -> Option<Rect> {
            self.0.data().bounds.map(rect)
        }
        fn window_active(&self) -> bool {
            self.0.data().states.active
        }
    }

    fn rect(r: xa11y::Rect) -> Rect {
        Rect::new(r.x as f64, r.y as f64, r.width as f64, r.height as f64)
    }

    fn flat(node: xa11y::TreeNode) -> FlatNode {
        FlatNode {
            name: node.name,
            value: node.value,
            children: node.children.into_iter().map(flat).collect(),
        }
    }

    pub struct Desktop {
        wayland: bool,
    }

    impl Desktop {
        pub fn new() -> Self {
            Desktop {
                wayland: super::super::shortcut::is_wayland_session(&|name| {
                    std::env::var(name).ok()
                }),
            }
        }
    }

    impl a11y::Desktop for Desktop {
        type Window = Window;

        fn windows_for_pid(&self, pid: u32) -> Vec<Window> {
            xa11y::App::by_pid(pid, Duration::ZERO)
                .and_then(|app| app.children())
                .map(|children| children.into_iter().map(Window).collect())
                .unwrap_or_default()
        }

        fn windows_of_all_apps(&self) -> Vec<Window> {
            xa11y::App::list()
                .unwrap_or_default()
                .into_iter()
                .flat_map(|app| app.children().unwrap_or_default())
                .map(Window)
                .collect()
        }

        fn foreground(&self) -> (Option<u32>, Vec<Window>) {
            match xa11y::App::foreground(Duration::ZERO) {
                Ok(app) => (
                    app.pid,
                    app.children()
                        .map(|children| children.into_iter().map(Window).collect())
                        .unwrap_or_default(),
                ),
                Err(_) => (None, Vec::new()),
            }
        }

        fn flat_tree(&self, window: &Window, depth: usize) -> Option<FlatNode> {
            window.0.tree(Some(depth)).ok().map(flat)
        }

        fn match_mode(&self) -> MatchMode {
            if self.wayland {
                MatchMode::Wayland
            } else {
                MatchMode::ScreenBounds
            }
        }

        fn platform(&self) -> OsPlatform {
            if cfg!(target_os = "macos") {
                OsPlatform::Mac
            } else if cfg!(target_os = "windows") {
                OsPlatform::Windows
            } else {
                OsPlatform::Linux
            }
        }
    }

    pub fn capture_region(region: Rect) -> Result<RegionShot, String> {
        use base64::Engine;
        let shot = xa11y::screenshot_region(xa11y::Rect {
            x: region.x.round() as i32,
            y: region.y.round() as i32,
            width: region.width.round().max(1.) as u32,
            height: region.height.round().max(1.) as u32,
        })
        .map_err(|e| e.to_string())?;
        let png = shot.to_png().map_err(|e| e.to_string())?;
        Ok(RegionShot {
            width: shot.width,
            height: shot.height,
            png: base64::engine::general_purpose::STANDARD.encode(png),
        })
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// A helper child played by `sh`, so the handshake runs against a real process.
    struct Script(&'static str);

    impl Spawner for Script {
        fn spawn(&self, _: Kind) -> std::io::Result<Child> {
            Command::new("sh")
                .arg("-c")
                .arg(self.0)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
        }
    }

    fn pool(script: &'static str, kind: Kind) -> Pool {
        Pool::new(kind, Arc::new(Script(script)))
    }

    #[test]
    fn reads_once_the_child_is_ready_and_started() {
        let pool = pool(
            r#"echo ready; read line; echo started; echo "result {\"accessibleText\":\"Hi\"}""#,
            Kind::Accessibility,
        );
        let request = Request {
            active: accessibility::Identity {
                title: "Editor".into(),
                bounds: accessibility::Rect::new(0., 0., 10., 10.),
                client_bounds: None,
                process_id: 1,
                bundle_id: None,
                accessibility_bounds_reliable: true,
            },
            source_title: "Editor".into(),
            image_size: accessibility::ImageSize {
                width: 10,
                height: 10,
            },
        };
        let read = read_accessibility(&pool, &request);
        super::super::runtime::block_on(read.started.wait());
        let context = super::super::runtime::block_on(read.result.wait());
        assert_eq!(context.and_then(|c| c.accessible_text).as_deref(), Some("Hi"));
        pool.close();
    }

    #[test]
    fn a_child_that_never_starts_gives_up_after_the_start_timeout() {
        let pool = pool("echo ready; read line; sleep 30", Kind::Accessibility);
        let started = Instant::now();
        let pending = pool.read("{}".into());
        assert_eq!(super::super::runtime::block_on(pending.result.wait()), Err(String::new()));
        assert!(started.elapsed() < Duration::from_secs(3));
        pool.close();
    }

    #[test]
    fn region_failures_carry_the_childs_message() {
        let pool = pool("echo ready; read line; echo 'error Capture denied.'", Kind::Region);
        let pending = pool.read("{}".into());
        assert_eq!(
            super::super::runtime::block_on(pending.result.wait()),
            Err("Capture denied.".into())
        );
        pool.close();
    }

    #[test]
    fn a_child_that_exits_fails_the_read() {
        let pool = pool("exit 1", Kind::Region);
        let pending = pool.read("{}".into());
        assert!(super::super::runtime::block_on(pending.result.wait()).is_err());
    }

    #[test]
    fn keeps_one_warm_standby_and_replaces_it_after_use() {
        let pool = pool("echo ready; read line; echo 'result null'", Kind::Accessibility);
        pool.warm();
        pool.warm();
        let standby_alive = pool
            .inner
            .lock()
            .unwrap()
            .standby
            .as_ref()
            .is_some_and(Process::alive);
        assert!(standby_alive);
        let pending = pool.read("{}".into());
        assert_eq!(
            super::super::runtime::block_on(pending.result.wait()),
            Ok("null".into())
        );
        assert!(pool.inner.lock().unwrap().standby.is_some());
        pool.cool();
        assert!(pool.inner.lock().unwrap().standby.is_none());
        pool.close();
        assert_eq!(
            super::super::runtime::block_on(pool.read("{}".into()).result.wait()),
            Err(String::new())
        );
    }

    #[test]
    fn parses_the_handshake() {
        assert_eq!(parse_line("ready"), Some(Line::Ready));
        assert_eq!(parse_line("result {}"), Some(Line::Result("{}".into())));
        assert_eq!(parse_line("error Nope"), Some(Line::Error("Nope".into())));
        assert_eq!(parse_line("noise"), None);
    }
}
