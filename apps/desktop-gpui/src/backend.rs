//! Launches the bundled server the way `apps/desktop/src/backend/DesktopBackendManager.ts` does.

use anyhow::{Context, Result, bail};
use rand::RngCore;
use serde_json::json;
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::process::{Child, Command};

const DEFAULT_PORT: u16 = 3773;

/// Variables the Electron shell clears so a dev shell cannot redirect the child server.
const CLEARED_ENV: &[&str] = &[
    "T3CODE_PORT",
    "T3CODE_MODE",
    "T3CODE_NO_BROWSER",
    "T3CODE_HOST",
    "T3CODE_DESKTOP_WS_URL",
    "T3CODE_DESKTOP_LAN_HOST",
    "T3CODE_DESKTOP_HTTPS_ENDPOINTS",
    "T3CODE_TAILSCALE_SERVE",
    "T3CODE_TAILSCALE_SERVE_PORT",
];

pub struct Backend {
    pub http_base: String,
    pub ws_base: String,
    pub secret: String,
    child: Child,
}

impl Backend {
    /// Resolves when the server exits on its own.
    pub async fn exited(&mut self) -> std::io::Result<std::process::ExitStatus> {
        self.child.wait().await
    }

    /// SIGTERM, then SIGKILL after the same 5s grace Electron gives
    /// (`DEFAULT_BACKEND_TERMINATE_GRACE` in `DesktopBackendManager.ts`).
    pub async fn stop(mut self) {
        #[cfg(unix)]
        if let Some(pid) = self.child.id() {
            // SAFETY: signalling the child we spawned and still own.
            unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) };
            if tokio::time::timeout(Duration::from_secs(5), self.child.wait())
                .await
                .is_ok()
            {
                return;
            }
        }
        let _ = self.child.kill().await;
    }
}

static HTTP_BASE: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// The running server's address, as Sharing & access shows it.
pub fn http_base() -> Option<String> {
    HTTP_BASE.lock().ok()?.clone()
}

/// What the running server was started with: its bind host and Tailscale Serve choice.
static BOUND: std::sync::Mutex<Option<(&'static str, bool, u16)>> = std::sync::Mutex::new(None);

/// Whether the saved network access settings differ from the running server's
/// (`requiresBackendRelaunch`), so applying them takes a restart.
pub fn needs_restart(settings: &crate::exposure::Settings) -> bool {
    let wanted = crate::exposure::resolve(settings, 0, &crate::exposure::interfaces()).0;
    BOUND.lock().ok().and_then(|b| *b) != Some((
        wanted.bind_host,
        settings.tailscale_serve_enabled,
        settings.tailscale_serve_port,
    ))
}

/// The running server's port, which pairing links advertise.
pub fn port() -> Option<u16> {
    http_base()?.rsplit(':').next()?.parse().ok()
}

static CHILD_PID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// A panic skips `stop` and every drop, so the hook terminates the server it would orphan.
pub fn stop_on_panic() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        #[cfg(unix)]
        if let pid @ 1.. = CHILD_PID.load(std::sync::atomic::Ordering::Relaxed) {
            // SAFETY: signalling the child we spawned.
            unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) };
        }
        previous(info);
    }));
}

fn random_hex(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    rand::rng().fill_bytes(&mut buf);
    hex::encode(buf)
}

fn pick_port() -> Result<u16> {
    if let Ok(port) = std::env::var("T3CODE_PORT") {
        return port.parse().context("T3CODE_PORT");
    }
    // A restart for network access keeps the port that pairing links already name.
    if let Some(previous) = port()
        && TcpListener::bind(("127.0.0.1", previous)).is_ok()
    {
        return Ok(previous);
    }
    (DEFAULT_PORT..DEFAULT_PORT + 200)
        .find(|port| TcpListener::bind(("127.0.0.1", *port)).is_ok())
        .context("no free port")
}

pub fn t3_home() -> PathBuf {
    std::env::var_os("T3CODE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join(".t3"))
}

/// Absolute, since the server runs from the home folder. A packaged build runs the server it
/// ships; a checkout runs the workspace's source.
fn server_entry() -> PathBuf {
    let entry = std::env::var_os("T3CODE_SERVER_ENTRY")
        .map(PathBuf::from)
        .or_else(crate::update::package::server_entry)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../server/src/bin.ts"));
    std::path::absolute(&entry).unwrap_or(entry)
}

pub async fn launch(http: &reqwest::Client) -> Result<Backend> {
    let port = pick_port()?;
    let secret = random_hex(32);
    let readiness_secret = random_hex(32);
    let node = std::env::var_os("T3CODE_NODE")
        .map(PathBuf::from)
        .or_else(crate::update::package::node)
        .unwrap_or_else(|| "node".into());
    let mut command = Command::new(node);
    command
        .arg(server_entry())
        .args(["--bootstrap-fd", "0"])
        .env("T3CODE_DESKTOP_HOST_SCOPE", random_hex(16))
        // `backendCwd` of a packaged Electron app: should the server miss the bootstrap and
        // start standalone, it must not adopt the launcher's folder as a project.
        .current_dir(dirs::home_dir().unwrap_or_else(std::env::temp_dir))
        .stdin(Stdio::piped())
        .kill_on_drop(true);
    for key in CLEARED_ENV {
        command.env_remove(key);
    }
    let mut child = command.spawn().context("spawn server")?;
    CHILD_PID.store(
        child.id().unwrap_or(0),
        std::sync::atomic::Ordering::Relaxed,
    );

    // Network access binds every interface, while some address can reach it
    // (`DesktopServerExposure.backendConfig`); Tailscale Serve is the server's to run.
    let exposure = crate::exposure::Settings::load();
    let (state, _) = crate::exposure::resolve(&exposure, port, &crate::exposure::interfaces());
    // The server reads this line with a 1s timeout, so write it immediately.
    let bootstrap = json!({
        "mode": "desktop",
        "noBrowser": true,
        "port": port,
        "host": state.bind_host,
        "desktopBootstrapToken": crate::auth::bootstrap_token(&secret, crate::auth::now_ms()),
        "desktopBootstrapSecret": secret,
        "desktopReadinessSecret": readiness_secret,
        "tailscaleServeEnabled": exposure.tailscale_serve_enabled,
        "tailscaleServePort": exposure.tailscale_serve_port,
        "t3Home": t3_home(),
    });
    let mut stdin = child.stdin.take().context("server stdin")?;
    stdin.write_all(format!("{bootstrap}\n").as_bytes()).await?;
    drop(stdin);

    let http_base = format!("http://127.0.0.1:{port}");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
    loop {
        if let Some(status) = child.try_wait()? {
            bail!("server exited before it was ready: {status}");
        }
        // A proof, not a 200: another server may already answer on this port.
        let challenge = random_hex(16);
        let url = format!("{http_base}/.well-known/t3/desktop-readiness?challenge={challenge}");
        if let Ok(res) = http.get(&url).send().await
            && res.status().is_success()
            && res.text().await.is_ok_and(|body| {
                body.trim() == crate::auth::readiness_proof(&readiness_secret, &challenge)
            })
        {
            break;
        }
        if tokio::time::Instant::now() > deadline {
            bail!("server did not become ready");
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }

    if let Ok(mut base) = HTTP_BASE.lock() {
        *base = Some(http_base.clone());
    }
    if let Ok(mut bound) = BOUND.lock() {
        *bound = Some((state.bind_host, exposure.tailscale_serve_enabled, exposure.tailscale_serve_port));
    }
    Ok(Backend {
        ws_base: format!("ws://127.0.0.1:{port}"),
        http_base,
        secret,
        child,
    })
}
