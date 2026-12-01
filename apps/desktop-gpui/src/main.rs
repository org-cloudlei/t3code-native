mod assets;
mod auth;
mod backend;
mod client;
mod commands;
mod debug;
mod environment;
mod exposure;
mod i18n;
mod media;
mod model;
mod notifications;
mod prefs;
mod rpc;
mod snapshot;
mod sound;
mod state;
mod stats;
mod theme;
mod ui;
mod update;
mod voice;

use gpui_kit::*;
use std::borrow::Cow;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

actions!(t3, [Quit]);

static STARTED: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

/// `T3_DEBUG_STARTUP=1`: milliseconds since launch at the steps of a cold start.
pub fn startup_mark(step: &str) {
    if std::env::var_os("T3_DEBUG_STARTUP").is_some() {
        let ms = STARTED.get().map_or(0, |at| at.elapsed().as_millis());
        eprintln!("startup {ms}ms {step}");
    }
}

fn main() {
    STARTED.get_or_init(std::time::Instant::now);
    backend::stop_on_panic();
    stats::start();
    let args: Vec<String> = std::env::args().collect();
    if snapshot::helper::main(&args) {
        return;
    }
    if let Some(seconds) = args
        .iter()
        .position(|arg| arg == "--headless")
        .and_then(|i| args.get(i + 1)?.parse::<u64>().ok())
    {
        headless(seconds);
        return;
    }
    if args.iter().any(|arg| arg == "--smoke") {
        smoke();
        return;
    }
    let client = environment::store::start_client();
    let shutdown = client.commands.clone();
    let quit_commands = client.commands.clone();
    let app = application().with_assets(assets::Assets);
    // `window-all-closed` keeps a macOS app alive; the dock icon brings the window back.
    app.on_reopen(|cx| {
        if cx.windows().is_empty() {
            open_main_window(cx);
        }
    });
    startup_mark("application");
    app.run(move |cx: &mut App| {
            startup_mark("run");
            // Before init: the theme probes the UI font, and minimal Linux installs may have none.
            cx.text_system()
                .add_fonts(
                    assets::FONTS
                        .iter()
                        .map(|font| Cow::Borrowed(*font))
                        .collect(),
                )
                .expect("bundled fonts load");
            gpui_kit::init(cx);
            // Names the app in system notifications (and is Windows' AppUserModelID, which toasts
            // need), as Electron's `setAppUserModelId` does.
            cx.set_app_identity(env!("T3_APP_ID"), env!("T3_DISPLAY_NAME"));
            // Chromium antialiases text in grayscale on macOS and on Linux desktops that don't
            // ask for LCD rendering; only Windows gets ClearType-style subpixel text.
            if !cfg!(target_os = "windows") {
                cx.set_text_rendering_mode(TextRenderingMode::Grayscale);
            }
            let commands = quit_commands.clone();
            cx.on_action(move |_: &Quit, cx| {
                if QUITTING.load(Ordering::Acquire) {
                    // A second quit while the server stalls ends the wait, as in Electron.
                    cx.quit();
                } else {
                    quit(commands.clone(), cx);
                }
            });
            let quit_key = if cfg!(target_os = "macos") {
                "cmd-q"
            } else {
                "ctrl-q"
            };
            cx.bind_keys([KeyBinding::new(quit_key, Quit, None)]);
            ui::bind_keys(cx);
            state::Stores::init(client, cx);
            update::init(cx);
            ui::keys::init(cx);
            snapshot::app::init(cx);
            ui::sidebar::intercept_undo(cx).detach();
            let stores = state::Stores::get(cx);
            i18n::apply(&stores.prefs.read(cx).prefs);
            cx.observe(&stores.prefs, |prefs, cx| {
                if i18n::apply(&prefs.read(cx).prefs) {
                    cx.refresh_windows();
                }
            })
            .detach();
            theme::init(cx);
            media::recording_report::start(&stores, cx);
            startup_mark("stores");
            open_main_window(cx);
            startup_mark("window opened");
            cx.on_app_quit(move |_| {
                // Reached without `quit` when the OS ends the app (logout, a signal). Quit hooks
                // get 200ms, too short for the server's 5s grace, so block: quit must not orphan
                // the server.
                if QUITTING.load(Ordering::Acquire) {
                    // `quit` already asked; its stop finishes off the main thread.
                    let deadline = std::time::Instant::now() + Duration::from_secs(7);
                    while !SERVER_STOPPED.load(Ordering::Acquire)
                        && std::time::Instant::now() < deadline
                    {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                } else {
                    let (done, finished) = std::sync::mpsc::channel();
                    if shutdown.try_send(client::Command::Shutdown(done)).is_ok() {
                        let _ = finished.recv_timeout(Duration::from_secs(7));
                    }
                }
                async {}
            })
            .detach();
            let commands = quit_commands.clone();
            cx.on_window_closed(move |cx, _| {
                if cx.windows().is_empty() && !cfg!(target_os = "macos") {
                    quit(commands.clone(), cx);
                }
            })
            .detach();
        });
}

static QUITTING: AtomicBool = AtomicBool::new(false);
static SERVER_STOPPED: AtomicBool = AtomicBool::new(false);

fn open_main_window(cx: &mut App) {
    let options = ui::chrome::window_options(cx);
    gpui_kit::open_window(options, cx, |window, cx| {
        cx.new(|cx| ui::Workspace::new(window, cx))
    })
    .expect("open window");
}

/// Closes every window at once, then exits when the server has stopped (SIGTERM, up to 5s
/// grace): the app is gone for the user immediately, and the server is never orphaned.
fn quit(commands: async_channel::Sender<client::Command>, cx: &mut App) {
    if QUITTING.swap(true, Ordering::AcqRel) {
        return;
    }
    for window in cx.windows() {
        let _ = window.update(cx, |_, window, _| window.remove_window());
    }
    environment::ssh::close_all();
    let (done, finished) = std::sync::mpsc::channel();
    let sent = commands.try_send(client::Command::Shutdown(done)).is_ok();
    let wait = cx.background_executor().spawn(async move {
        if sent {
            let _ = finished.recv_timeout(Duration::from_secs(7));
        }
        SERVER_STOPPED.store(true, Ordering::Release);
        // A downloaded update installs once the server is down, then starts the new version.
        update::install::run_pending()
    });
    cx.spawn(async move |cx| {
        if !wait.await {
            relaunch_if_asked();
        }
        cx.update(|cx| cx.quit());
    })
    .detach();
}

/// `app.relaunch()`: turning the local environment on or off starts the app again, once its
/// server has stopped.
fn relaunch_if_asked() {
    if !environment::store::RELAUNCH.load(Ordering::Acquire) {
        return;
    }
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe)
            .args(std::env::args().skip(1))
            .spawn();
    }
}

/// Keeps the server and session up without a window for `seconds`, then stops gracefully.
/// Lets CLI tools drive the server in tests.
fn headless(seconds: u64) {
    let handle = client::start();
    let events = handle.events.clone();
    std::thread::spawn(move || {
        while let Ok((_, event)) = events.recv_blocking() {
            match event {
                client::Event::Status(status) => eprintln!("status: {status}"),
                client::Event::Connected => eprintln!("connected"),
                client::Event::Error(error) => eprintln!("error: {error}"),
                _ => {}
            }
        }
    });
    std::thread::sleep(std::time::Duration::from_secs(seconds));
    let (done, finished) = std::sync::mpsc::channel();
    let _ = handle.commands.try_send(client::Command::Shutdown(done));
    let _ = finished.recv_timeout(std::time::Duration::from_secs(7));
}

/// Connects headlessly and prints what the sidebar would show; used to verify the protocol.
/// `--dump-thread <id> <file>` also writes that thread's first stream items as JSON.
fn smoke() {
    let args: Vec<String> = std::env::args().collect();
    let dump = args
        .iter()
        .position(|arg| arg == "--dump-thread")
        .and_then(|i| Some((args.get(i + 1)?.clone(), args.get(i + 2)?.clone())));
    let handle = client::start();
    let mut shell = model::Shell::default();
    let mut dumped = Vec::new();
    while let Ok((_, event)) = handle.events.recv_blocking() {
        match event {
            client::Event::Status(status) => eprintln!("status: {status}"),
            client::Event::Connected => {
                eprintln!("connected");
                if let Some((thread_id, _)) = &dump {
                    let _ = handle
                        .commands
                        .try_send(client::Command::OpenThread(thread_id.clone()));
                }
            }
            client::Event::Shell(item) => {
                shell.apply(&item);
                if dump.is_none() && item.get("kind").and_then(|k| k.as_str()) == Some("snapshot") {
                    println!(
                        "projects={} threads={}",
                        shell.projects.len(),
                        shell.threads.len()
                    );
                    for (section, threads) in shell.sections(chrono::Utc::now().timestamp_millis())
                    {
                        println!("{}={}", section.label(), threads.len());
                    }
                    if std::env::var_os("T3_SMOKE_LIST").is_some() {
                        for thread in &shell.threads {
                            println!("{}\t{}", thread.id, thread.title);
                        }
                    }
                    return;
                }
            }
            client::Event::Thread { item, .. } => {
                let synchronized =
                    item.get("kind").and_then(|k| k.as_str()) == Some("synchronized");
                dumped.push(item);
                if let Some((_, file)) = &dump {
                    std::fs::write(file, serde_json::to_string_pretty(&dumped).unwrap()).unwrap();
                    println!("wrote {} items to {file}", dumped.len());
                    if synchronized {
                        return;
                    }
                }
            }
            client::Event::Config(_)
            | client::Event::Disconnected(_)
            | client::Event::State(_)
            | client::Event::DirectEndpoints { .. }
            | client::Event::RouteCredential { .. }
            | client::Event::SshCredential { .. }
            | client::Event::Descriptor(_)
            | client::Event::Stream { .. } => {}
            client::Event::Error(error) => {
                eprintln!("error: {error}");
                std::process::exit(1);
            }
        }
    }
}
