//! SSH environments (`packages/ssh`, `apps/desktop/src/ssh`): a T3 Code server this app starts on
//! a host over SSH (or finds running there), reached through a local port forward, and paired
//! once over SSH with a token later connects reuse. The remote scripts are `packages/ssh`'s own,
//! copied from its source at build time.

use super::catalog::SshTarget;
use super::{Failure, Hop, Reason, Via};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

mod scripts {
    include!(concat!(env!("OUT_DIR"), "/ssh_scripts.rs"));
}

const DEFAULT_REMOTE_PORT: u16 = 3773;
const REMOTE_PORT_SCAN_WINDOW: u16 = 200;
const SSH_READY_TIMEOUT: Duration = Duration::from_secs(20);
const SSH_READY_PROBE_TIMEOUT_MS: u64 = 1_000;
const SSH_TUNNEL_READY_PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const REMOTE_READY_TIMEOUT_MS: u64 = 60_000;
const REMOTE_REUSE_READY_TIMEOUT_MS: u64 = 2_000;
const REMOTE_PID_EXIT_WAIT_MS: u64 = 2_000;
const REMOTE_ARCHIVE_CHECKSUMS_SECONDS: u64 = 30;
const REMOTE_ARCHIVE_DOWNLOAD_SECONDS: u64 = 240;
const REMOTE_ARCHIVE_LOCK_WAIT_SECONDS: u64 = 360;
const REMOTE_ARCHIVE_LAUNCH_TIMEOUT: Duration = Duration::from_secs(900);
const REMOTE_RUNTIME_RECORD_WAIT_SECONDS: u64 = 10;
const SSH_TUNNEL_CONNECT_TIMEOUT: Duration = Duration::from_secs(90);
const DEFAULT_SSH_COMMAND_TIMEOUT: Duration = Duration::from_secs(60);
const DESKTOP_UPDATE_IN_PROGRESS_MARKER_FILE: &str = "desktop-update-in-progress";
const DESKTOP_UPDATE_IN_PROGRESS_TTL_MS: u64 = 60_000;
const CLI_RELEASE_DEFAULT_BASE_URL: &str = "https://github.com/pingdotgg/t3code/releases/download";
/// `DEFAULT_SSH_PASSWORD_PROMPT_TIMEOUT_MS`.
pub const PASSWORD_PROMPT_TIMEOUT: Duration = Duration::from_secs(3 * 60);

/// `REMOTE_LAUNCH_LOCK_WAIT_SECONDS`: a launch holds the home lock through two reuse probes,
/// readiness, two server exit waits, the runtime record wait, the update wait and the owner wait.
fn launch_lock_wait_seconds() -> u64 {
    let update_wait =
        DESKTOP_UPDATE_IN_PROGRESS_TTL_MS + 2 * (REMOTE_REUSE_READY_TIMEOUT_MS + SSH_READY_PROBE_TIMEOUT_MS) + 1_000;
    let owner_wait = REMOTE_READY_TIMEOUT_MS + REMOTE_REUSE_READY_TIMEOUT_MS + SSH_READY_PROBE_TIMEOUT_MS;
    (REMOTE_READY_TIMEOUT_MS
        + 2 * REMOTE_REUSE_READY_TIMEOUT_MS
        + 2 * REMOTE_PID_EXIT_WAIT_MS
        + REMOTE_RUNTIME_RECORD_WAIT_SECONDS * 1_000
        + 4 * SSH_READY_PROBE_TIMEOUT_MS
        + update_wait
        + owner_wait)
        .div_ceil(1_000)
}

/// `shellSingleQuote`.
pub fn shell_single_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn apply(template: &str, replacements: &[(&str, String)]) -> String {
    let mut result = template.to_owned();
    for (token, value) in replacements {
        result = result.replace(&format!("@@{token}@@"), value);
    }
    result
}

fn strip_trailing_newlines(value: &str) -> &str {
    value.trim_end_matches('\n')
}

/// `EXACT_ARCHIVE_VERSION`: the version names a directory the runner recreates.
fn exact_version(version: &str) -> bool {
    let (core, pre) = version.split_once('-').map_or((version, None), |(c, p)| (c, Some(p)));
    let parts: Vec<&str> = core.split('.').collect();
    let number = |p: &&str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) && (p.len() == 1 || !p.starts_with('0'));
    parts.len() == 3
        && parts.iter().all(number)
        && pre.is_none_or(|pre| {
            pre.split('.')
                .all(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
        })
}

/// `buildRemoteNodeEnvScript` for the archive runner, which needs no engine check.
fn node_env_script() -> String {
    strip_trailing_newlines(&apply(
        scripts::REMOTE_NODE_ENV_SCRIPT,
        &[
            ("T3_NODE_ENGINE_RANGE", shell_single_quote("")),
            ("T3_NODE_ENGINE_CHECK_SCRIPT", String::new()),
        ],
    ))
    .to_owned()
}

/// `buildRemoteT3RunnerScript`: runs the t3 release of this app's version on the host,
/// downloading it there the first time.
pub fn runner_script(version: &str) -> Result<String, Failure> {
    if !exact_version(version) {
        return Err(Failure::blocked(
            Reason::Configuration,
            format!("'{version}' is not an exact t3 version and cannot name a runtime directory."),
        ));
    }
    let release_base = std::env::var("T3CODE_CLI_RELEASE_BASE_URL")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| CLI_RELEASE_DEFAULT_BASE_URL.to_owned());
    Ok(strip_trailing_newlines(&apply(
        scripts::REMOTE_RUNNER_SCRIPT,
        &[
            ("T3_NODE_SCRIPT_PATH", shell_single_quote("")),
            ("T3_ARCHIVE_VERSION", shell_single_quote(version)),
            ("T3_RELEASE_BASE_URL", shell_single_quote(release_base.trim_end_matches('/'))),
            ("T3_ARCHIVE_LOCK_WAIT_SECONDS", REMOTE_ARCHIVE_LOCK_WAIT_SECONDS.to_string()),
            ("T3_ARCHIVE_DOWNLOAD_SECONDS", REMOTE_ARCHIVE_DOWNLOAD_SECONDS.to_string()),
            ("T3_ARCHIVE_CHECKSUMS_SECONDS", REMOTE_ARCHIVE_CHECKSUMS_SECONDS.to_string()),
            ("T3_NODE_ENV_SCRIPT", node_env_script()),
        ],
    ))
    .to_owned())
}

/// `buildRemoteLaunchScript`.
pub fn launch_script(version: &str) -> Result<String, Failure> {
    Ok(apply(
        scripts::REMOTE_LAUNCH_SCRIPT,
        &[
            ("T3_UPDATE_MARKER_FILE", DESKTOP_UPDATE_IN_PROGRESS_MARKER_FILE.to_owned()),
            ("T3_UPDATE_TTL_MS", DESKTOP_UPDATE_IN_PROGRESS_TTL_MS.to_string()),
            ("T3_UPDATE_TTL_SECONDS", (DESKTOP_UPDATE_IN_PROGRESS_TTL_MS / 1_000).to_string()),
            ("T3_ARCHIVE_MODE", "1".into()),
            ("T3_NODE_ENV_SCRIPT", node_env_script()),
            ("T3_RUNNER_SCRIPT", runner_script(version)?),
            ("T3_PICK_PORT_SCRIPT", strip_trailing_newlines(scripts::REMOTE_PICK_PORT_SCRIPT).to_owned()),
            ("T3_WAIT_READY_SCRIPT", strip_trailing_newlines(scripts::REMOTE_WAIT_READY_SCRIPT).to_owned()),
            ("T3_MANAGED_SERVER_RUNNING_SCRIPT", scripts::REMOTE_MANAGED_SERVER_RUNNING_SCRIPT.to_owned()),
            ("T3_ENSURE_T3_HOME_SCRIPT", scripts::REMOTE_ENSURE_T3_HOME_SCRIPT.to_owned()),
            ("T3_DEFAULT_REMOTE_PORT", DEFAULT_REMOTE_PORT.to_string()),
            ("T3_REMOTE_PORT_SCAN_WINDOW", REMOTE_PORT_SCAN_WINDOW.to_string()),
            ("T3_READY_TIMEOUT_MS", REMOTE_READY_TIMEOUT_MS.to_string()),
            ("T3_READY_TIMEOUT_SECONDS", (REMOTE_READY_TIMEOUT_MS / 1_000).to_string()),
            ("T3_REUSE_READY_TIMEOUT_MS", REMOTE_REUSE_READY_TIMEOUT_MS.to_string()),
            ("T3_READY_PROBE_TIMEOUT_MS", SSH_READY_PROBE_TIMEOUT_MS.to_string()),
            ("T3_PID_EXIT_WAIT_TICKS", (REMOTE_PID_EXIT_WAIT_MS / 100).to_string()),
            ("T3_LAUNCH_LOCK_WAIT_SECONDS", launch_lock_wait_seconds().to_string()),
            ("T3_RUNTIME_RECORD_WAIT_SECONDS", REMOTE_RUNTIME_RECORD_WAIT_SECONDS.to_string()),
        ],
    ))
}

fn pairing_script(state_key: &str, version: &str) -> Result<String, Failure> {
    Ok(apply(
        scripts::REMOTE_PAIRING_SCRIPT,
        &[
            ("T3_STATE_KEY", state_key.to_owned()),
            ("T3_ENSURE_T3_HOME_SCRIPT", scripts::REMOTE_ENSURE_T3_HOME_SCRIPT.to_owned()),
            ("T3_RUNNER_SCRIPT", runner_script(version)?),
        ],
    ))
}

fn stop_script(state_key: &str, launcher_id: Option<&str>) -> String {
    apply(
        scripts::REMOTE_STOP_SCRIPT,
        &[
            ("T3_STATE_KEY", state_key.to_owned()),
            ("T3_LAUNCHER_ID", launcher_id.unwrap_or_default().to_owned()),
            ("T3_MANAGED_SERVER_RUNNING_SCRIPT", scripts::REMOTE_MANAGED_SERVER_RUNNING_SCRIPT.to_owned()),
        ],
    )
}

/// `targetConnectionKey`.
pub fn connection_key(target: &SshTarget) -> String {
    format!(
        "{}\0{}\0{}\0{}",
        target.alias,
        target.hostname,
        target.username.as_deref().unwrap_or_default(),
        target.port.map(|p| p.to_string()).unwrap_or_default()
    )
}

/// `remoteStateKey`: where the host keeps this connection's runtime state.
pub fn remote_state_key(target: &SshTarget) -> String {
    use sha2::Digest;
    hex::encode(sha2::Sha256::digest(connection_key(target).as_bytes()))[..16].to_owned()
}

/// `formatDesktopSshTarget`: an IPv6 host is bracketed when a port follows it.
pub fn format_target(target: &SshTarget) -> String {
    let host = match target.port {
        Some(_) if target.hostname.contains(':') => format!("[{}]", target.hostname),
        _ => target.hostname.clone(),
    };
    let host = match &target.username {
        Some(user) => format!("{user}@{host}"),
        None => host,
    };
    match target.port {
        Some(port) => format!("{host}:{port}"),
        None => host,
    }
}

/// `buildSshHostSpec`.
fn host_spec(target: &SshTarget) -> Result<String, Failure> {
    let destination = if target.alias.trim().is_empty() {
        target.hostname.trim()
    } else {
        target.alias.trim()
    };
    if destination.is_empty() {
        return Err(Failure::blocked(Reason::Configuration, "SSH target is missing its alias/hostname."));
    }
    Ok(match &target.username {
        Some(user) => format!("{user}@{destination}"),
        None => destination.to_owned(),
    })
}

/// `baseSshArgs`.
fn base_args(target: &SshTarget, batch: bool) -> Vec<String> {
    let mut args: Vec<String> = [
        "-o",
        if batch { "BatchMode=yes" } else { "BatchMode=no" },
        "-o",
        "ConnectTimeout=10",
        // T3 supplies its own remote command or only forwards ports, so a host alias's
        // RemoteCommand or RequestTTY must not hijack the session.
        "-o",
        "RemoteCommand=none",
        "-o",
        "RequestTTY=no",
    ]
    .map(str::to_owned)
    .to_vec();
    if let Some(port) = target.port {
        args.extend(["-p".to_owned(), port.to_string()]);
    }
    args
}

/// `remoteLoginShellArgs`: the user's login shell reads its profile first, so a version
/// manager's node is on PATH.
fn login_shell_args(args: &str) -> Vec<String> {
    let tail = if args.is_empty() { String::new() } else { format!(" -- {args}") };
    vec![
        "sh".into(),
        "-c".into(),
        shell_single_quote(&format!(
            "case \"${{SHELL##*/}}\" in bash|zsh|ksh|fish|nu) exec \"$SHELL\" -l -c \"exec sh -s{tail}\" ;; *) exec sh -l -s{tail} ;; esac"
        )),
    ]
}

fn ssh_command() -> &'static str {
    if cfg!(windows) { "ssh.exe" } else { "ssh" }
}

/// `ASKPASS_POSIX_SCRIPT`: answers ssh's prompt with the password the user typed in the app.
const ASKPASS_SCRIPT: &str = "#!/bin/sh\n# Invoked by ssh via SSH_ASKPASS when T3 Code re-runs ssh with a cached password\n# from the app's prompt. If T3_SSH_AUTH_SECRET is missing, that's a caller bug.\nif [ \"${T3_SSH_AUTH_SECRET+x}\" = \"x\" ]; then\n  printf \"%s\\n\" \"$T3_SSH_AUTH_SECRET\"\n  exit 0\nfi\nprintf 'T3 Code ssh-askpass invoked without T3_SSH_AUTH_SECRET.\\n' >&2\nexit 1\n";

/// `ASKPASS_WINDOWS_NODE_SCRIPT`: Win32-OpenSSH starts a command, not a shell script. It never
/// reads its arguments, where ssh appends the prompt.
const ASKPASS_WINDOWS_NODE_SCRIPT: &str = "// Invoked by ssh via SSH_ASKPASS when T3 Code re-runs ssh with a cached password\n// from the app's prompt. Answers from T3_SSH_AUTH_SECRET only and never reads its\n// arguments; if the secret is missing, that's a caller bug and we fail loudly.\nif (\"T3_SSH_AUTH_SECRET\" in process.env) {\n  process.stdout.write((process.env.T3_SSH_AUTH_SECRET || \"\") + \"\\n\");\n  process.exit(0);\n}\nprocess.stderr.write(\"T3 Code ssh-askpass invoked without T3_SSH_AUTH_SECRET.\\n\");\nprocess.exit(1);\n";

/// The askpass helpers' folder: the shell helper everywhere, and on Windows the node one too.
static ASKPASS: LazyLock<Option<PathBuf>> = LazyLock::new(|| {
    let dir = std::env::temp_dir()
        .join(format!("t3code-ssh-runtime-{}", std::process::id()))
        .join("t3code-ssh-askpass");
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join("ssh-askpass.sh");
    std::fs::write(&path, ASKPASS_SCRIPT).ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).ok()?;
    }
    if cfg!(windows) {
        std::fs::write(dir.join("ssh-askpass.cjs"), ASKPASS_WINDOWS_NODE_SCRIPT).ok()?;
    }
    Some(path)
});

/// `isWin32OpenSsh`: anything else (Git for Windows' MSYS ssh) runs the shell helper itself.
#[cfg(windows)]
static WIN32_OPENSSH: LazyLock<bool> = LazyLock::new(|| {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    std::process::Command::new("ssh.exe")
        .arg("-V")
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .output()
        .is_ok_and(|output| String::from_utf8_lossy(&output.stderr).contains("OpenSSH_for_Windows"))
});

/// `SSH_ASKPASS` for `shell_helper`: Win32-OpenSSH runs a value that starts with a quote as
/// the command line it is, so node is named with the helper.
fn askpass_command(shell_helper: &Path, win32_openssh: bool) -> std::ffi::OsString {
    if !win32_openssh {
        return shell_helper.as_os_str().to_owned();
    }
    let node = std::env::var("T3CODE_NODE").unwrap_or_else(|_| "node".into());
    format!("\"{node}\" \"{}\"", shell_helper.with_extension("cjs").display()).into()
}

/// `buildSshChildEnvironment`: with a password, ssh asks the askpass helper for it.
fn auth_env(command: &mut tokio::process::Command, secret: Option<&str>) {
    let Some(secret) = secret else { return };
    if let Some(askpass) = ASKPASS.as_ref() {
        #[cfg(windows)]
        let win32 = *WIN32_OPENSSH;
        #[cfg(not(windows))]
        let win32 = false;
        command
            .env("SSH_ASKPASS", askpass_command(askpass, win32))
            .env("SSH_ASKPASS_REQUIRE", "force")
            .env("T3_SSH_AUTH_SECRET", secret);
        if !cfg!(windows) && std::env::var_os("DISPLAY").is_none() {
            command.env("DISPLAY", "t3code");
        }
    }
}

/// `isSshAuthFailure`.
pub fn is_auth_failure(message: &str) -> bool {
    let normalized = message.to_lowercase();
    ["publickey", "password", "keyboard-interactive", "hostbased", "gssapi-with-mic"]
        .iter()
        .any(|method| normalized.contains(&format!("permission denied ({method}")))
        || normalized.contains("authentication failed")
        || normalized.contains("too many authentication failures")
}

/// `isSshAgentSigningFailure`: a local agent failure the account password cannot fix.
fn is_agent_signing_failure(message: &str) -> bool {
    message.contains("sign_and_send_pubkey: signing failed")
        && (message.contains("agent refused operation") || message.contains("communication with agent failed") || message.contains("from agent:"))
}

/// `hostKeyVerificationMessage`.
fn host_key_message(target: &SshTarget, spec: &str, stderr: &str) -> Option<String> {
    if !stderr.contains("Host key verification failed") {
        return None;
    }
    let mut command = vec!["ssh".to_owned()];
    if let Some(port) = target.port {
        command.extend(["-p".into(), port.to_string()]);
    }
    if spec.starts_with('-') {
        command.push("--".into());
    }
    command.push(spec.to_owned());
    let command = command
        .iter()
        .map(|arg| {
            if arg.chars().all(|c| c.is_alphanumeric() || "_@%+=:,./-".contains(c)) {
                arg.clone()
            } else {
                shell_single_quote(arg)
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    let guidance = if stderr.contains("REMOTE HOST IDENTIFICATION HAS CHANGED") {
        format!("The host key for {spec} has changed since it was trusted. Only if you expect this change, remove the old key with the `ssh-keygen -R` command in the output below, run `{command}` in a terminal, check that the new host key fingerprint is the one you expect, then try again.")
    } else {
        format!("SSH could not verify the host key for {spec}. Run `{command}` in a terminal, check that the host key fingerprint is the one you expect, then try again.")
    };
    Some(format!("{guidance}\n\n{}", stderr.trim()))
}

fn ssh_failure(message: impl Into<String>) -> Failure {
    Failure::transient(Reason::Network, message).at(Hop::Server).via(Via::Direct)
}

/// `runSshCommand`: one ssh run with its stdin; fails with ssh's own words.
async fn run(
    target: &SshTarget,
    pre_host: &[String],
    remote: &[String],
    stdin: Option<&str>,
    timeout: Duration,
    secret: Option<&str>,
) -> Result<String, Failure> {
    let spec = host_spec(target)?;
    let mut args = base_args(target, secret.is_none());
    args.extend(["-o", "ServerAliveInterval=15", "-o", "ServerAliveCountMax=3"].map(str::to_owned));
    args.extend(pre_host.iter().cloned());
    args.push("--".into());
    args.push(spec.clone());
    args.extend(remote.iter().cloned());
    let mut command = tokio::process::Command::new(ssh_command());
    command
        .args(&args)
        .stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    auth_env(&mut command, secret);
    let mut child = command
        .spawn()
        .map_err(|error| ssh_failure(format!("Failed to spawn SSH command for {spec}: {error}")))?;
    if let (Some(input), Some(mut pipe)) = (stdin, child.stdin.take()) {
        let input = input.to_owned();
        tokio::spawn(async move {
            let _ = pipe.write_all(input.as_bytes()).await;
            let _ = pipe.shutdown().await;
        });
    }
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let read = async {
        // Both pipes drain at once, so a chatty stderr never stalls stdout.
        let out = async {
            let mut out = String::new();
            if let Some(pipe) = stdout.as_mut() {
                let _ = pipe.read_to_string(&mut out).await;
            }
            out
        };
        let err = async {
            let mut err = String::new();
            if let Some(pipe) = stderr.as_mut() {
                let _ = pipe.read_to_string(&mut err).await;
            }
            err
        };
        let (out, err) = tokio::join!(out, err);
        let status = child.wait().await;
        (out, err, status)
    };
    let (out, err, status) = tokio::time::timeout(timeout, read)
        .await
        .map_err(|_| ssh_failure(format!("SSH command timed out for {spec}.")).because("timeout"))?;
    let succeeded = status.map(|s| s.success()).unwrap_or(false);
    if succeeded {
        return Ok(out);
    }
    if let Some(message) = host_key_message(target, &spec, &err) {
        return Err(Failure::blocked(Reason::Authentication, message).at(Hop::Server));
    }
    let message = if !err.trim().is_empty() {
        err.trim().to_owned()
    } else if !out.trim().is_empty() {
        out.trim().to_owned()
    } else {
        format!("SSH command failed for {spec}.")
    };
    Err(ssh_failure(message))
}

/// A password asked of the user for an SSH host (`DesktopSshPasswordPromptRequest`).
pub struct PasswordRequest {
    pub destination: String,
    pub username: Option<String>,
    pub prompt: String,
    pub expires_at_ms: i64,
    pub reply: async_channel::Sender<Option<String>>,
}

/// Where SSH password prompts go: the UI listens here.
pub static PROMPTS: LazyLock<(async_channel::Sender<PasswordRequest>, async_channel::Receiver<PasswordRequest>)> =
    LazyLock::new(async_channel::unbounded);

/// Passwords the user typed, kept in memory per host for this run.
static SECRETS: LazyLock<Mutex<HashMap<String, String>>> = LazyLock::new(Default::default);

async fn ask_password(target: &SshTarget) -> Result<String, Failure> {
    let spec = host_spec(target)?;
    let (reply, answer) = async_channel::bounded(1);
    let request = PasswordRequest {
        destination: if target.alias.trim().is_empty() { target.hostname.clone() } else { target.alias.clone() },
        username: target.username.clone(),
        prompt: format!("Enter the SSH password or verification code for {spec}."),
        expires_at_ms: crate::auth::now_ms() as i64 + PASSWORD_PROMPT_TIMEOUT.as_millis() as i64,
        reply,
    };
    if PROMPTS.0.send(request).await.is_err() {
        return Err(Failure::blocked(Reason::Authentication, format!("SSH authentication failed for {spec}.")));
    }
    match tokio::time::timeout(PASSWORD_PROMPT_TIMEOUT, answer.recv()).await {
        Ok(Ok(Some(password))) => Ok(password),
        Ok(_) => Err(Failure::blocked(Reason::Authentication, format!("SSH authentication cancelled for {spec}."))),
        Err(_) => Err(Failure::blocked(Reason::Authentication, format!("SSH authentication timed out for {spec}."))),
    }
}

/// `runWithSshAuth`: tries keys and the agent first; a refused login asks for the password
/// (twice at most) and keeps it for this host.
async fn with_auth<'a, T>(
    target: &SshTarget,
    mut operation: impl FnMut(Option<String>) -> futures_util::future::BoxFuture<'a, Result<T, Failure>>,
) -> Result<T, Failure> {
    let key = connection_key(target);
    let mut secret = SECRETS.lock().unwrap_or_else(|e| e.into_inner()).get(&key).cloned();
    let mut prompts = 0;
    loop {
        match operation(secret.clone()).await {
            Ok(value) => return Ok(value),
            Err(failure) if is_auth_failure(&failure.detail) => {
                if secret.is_some() {
                    SECRETS.lock().unwrap_or_else(|e| e.into_inner()).remove(&key);
                }
                if prompts >= 2 || is_agent_signing_failure(&failure.detail) {
                    return Err(Failure::blocked(Reason::Authentication, failure.detail).at(Hop::Server));
                }
                prompts += 1;
                let password = ask_password(target).await?;
                SECRETS
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(key.clone(), password.clone());
                secret = Some(password);
            }
            Err(failure) => return Err(failure),
        }
    }
}

/// `parseSshResolveOutput`.
pub fn parse_resolve_output(alias: &str, stdout: &str) -> SshTarget {
    let mut values: HashMap<String, String> = HashMap::new();
    for line in stdout.lines() {
        let trimmed = line.trim();
        let mut parts = trimmed.splitn(2, char::is_whitespace);
        let (Some(key), Some(rest)) = (parts.next(), parts.next()) else { continue };
        values.entry(key.to_lowercase()).or_insert_with(|| rest.trim().to_owned());
    }
    SshTarget {
        alias: alias.to_owned(),
        hostname: values.get("hostname").filter(|v| !v.is_empty()).cloned().unwrap_or_else(|| alias.to_owned()),
        username: values.get("user").filter(|v| !v.is_empty()).cloned(),
        port: values.get("port").and_then(|p| p.parse().ok()),
    }
}

/// `resolveSshTarget`: what `ssh -G` makes of an alias.
pub async fn resolve(alias: &str) -> Result<SshTarget, Failure> {
    let alias = alias.trim();
    if alias.is_empty() {
        return Err(Failure::blocked(Reason::Configuration, "Enter an SSH host."));
    }
    let output = tokio::process::Command::new(ssh_command())
        .args(["-G", "--", alias])
        .stdin(Stdio::null())
        .output()
        .await
        .map_err(|error| ssh_failure(format!("Failed to run ssh -G: {error}")))?;
    if !output.status.success() {
        return Err(ssh_failure(String::from_utf8_lossy(&output.stderr).trim().to_owned()));
    }
    Ok(parse_resolve_output(alias, &String::from_utf8_lossy(&output.stdout)))
}

/// The last JSON object a remote script printed.
fn last_json(stdout: &str) -> Option<Value> {
    stdout
        .lines()
        .rev()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .find_map(|line| line.find('{').and_then(|at| serde_json::from_str(&line[at..]).ok()))
}

/// Where this app records itself as the launcher of the servers it starts
/// (`readOrCreateLauncherId`), so it stops only those.
fn launcher_id() -> Option<String> {
    let path = super::catalog::prefs_dir()?.join("ssh-launcher-id");
    let stored = std::fs::read_to_string(&path).unwrap_or_default();
    let stored = stored.trim();
    if stored.len() == 32 && stored.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Some(stored.to_owned());
    }
    let id = uuid::Uuid::new_v4().simple().to_string();
    super::catalog::write_private(&path, format!("{id}\n").as_bytes());
    Some(id)
}

/// `launchOrReuseRemoteServer`: the host's server port, started by this app or found running.
async fn launch(target: &SshTarget, secret: Option<&str>) -> Result<(u16, String), Failure> {
    let state_key = remote_state_key(target);
    let args = match launcher_id() {
        Some(id) => format!("{state_key} {id}"),
        None => state_key,
    };
    let script = launch_script(env!("T3_APP_VERSION"))?;
    let stdout = run(target, &[], &login_shell_args(&args), Some(&script), REMOTE_ARCHIVE_LAUNCH_TIMEOUT, secret).await?;
    let parsed = last_json(&stdout)
        .ok_or_else(|| ssh_failure("SSH launch did not return a remote port."))?;
    let port = parsed
        .get("remotePort")
        .and_then(Value::as_u64)
        .and_then(|p| u16::try_from(p).ok())
        .ok_or_else(|| ssh_failure(format!("SSH launch returned an invalid remote port: {}.", parsed["remotePort"])))?;
    let kind = parsed.get("serverKind").and_then(Value::as_str).unwrap_or("managed").to_owned();
    Ok((port, kind))
}

/// `issueRemotePairingToken`.
async fn issue_pairing_token(target: &SshTarget, secret: Option<&str>) -> Result<String, Failure> {
    let script = pairing_script(&remote_state_key(target), env!("T3_APP_VERSION"))?;
    let stdout = run(target, &[], &login_shell_args(""), Some(&script), REMOTE_ARCHIVE_LAUNCH_TIMEOUT, secret).await?;
    last_json(&stdout)
        .and_then(|v| v.get("credential").and_then(Value::as_str).map(str::to_owned))
        .filter(|c| !c.trim().is_empty())
        .ok_or_else(|| ssh_failure("SSH pairing did not return a credential."))
}

struct Tunnel {
    child: tokio::process::Child,
    target: SshTarget,
    local_port: u16,
    server_kind: String,
    /// The user's signed-in ControlMaster carrying the forward, which outlives this client.
    control: Option<Control>,
}

struct Control {
    path: String,
    forward: String,
    /// Held open: the mux client exits, ending the tunnel, once its stdin closes.
    _stdin: Option<tokio::process::ChildStdin>,
}

/// `controlMasterArgs`: `-F none` keeps the user's configured forwards out of these requests,
/// and `ProxyCommand=false` fails closed instead of dialling the host once the master is gone.
fn control_master_args(path: &str) -> Vec<String> {
    vec![
        "-F".into(),
        "none".into(),
        "-o".into(),
        format!("ControlPath={path}"),
        "-o".into(),
        "ProxyCommand=false".into(),
    ]
}

/// `ssh -G`'s value for `key` (`parseSshConfigOutput`).
fn config_value(stdout: &str, key: &str) -> Option<String> {
    stdout.lines().find_map(|line| {
        let mut parts = line.trim().splitn(2, char::is_whitespace);
        let name = parts.next()?;
        name.eq_ignore_ascii_case(key).then(|| parts.next().unwrap_or("").trim().to_owned())
    })
}

/// `findLiveControlPath`: the control path of the user's signed-in ControlMaster for `target`,
/// when one is live.
async fn find_live_control_path(target: &SshTarget) -> Option<String> {
    let resolved = run(target, &["-G".into()], &[], None, DEFAULT_SSH_COMMAND_TIMEOUT, None).await.ok()?;
    let path = config_value(&resolved, "controlpath").filter(|p| !p.is_empty() && p != "none")?;
    let mut check = control_master_args(&path);
    check.extend(["-O".into(), "check".into()]);
    run(target, &check, &[], None, DEFAULT_SSH_COMMAND_TIMEOUT, None).await.ok()?;
    Some(path)
}

/// The master keeps a forward after the mux client that asked for it exits.
async fn cancel_forward(target: &SshTarget, control: &Control) {
    let mut args = control_master_args(&control.path);
    args.extend(["-O".into(), "cancel".into(), "-L".into(), control.forward.clone()]);
    let _ = run(target, &args, &[], None, DEFAULT_SSH_COMMAND_TIMEOUT, None).await;
}

/// Ends a tunnel: its ssh, and a forward it asked a ControlMaster for.
async fn close_tunnel(mut tunnel: Tunnel) -> Tunnel {
    let _ = tunnel.child.kill().await;
    if let Some(control) = &tunnel.control {
        cancel_forward(&tunnel.target, control).await;
    }
    tunnel
}

static TUNNELS: LazyLock<tokio::sync::Mutex<HashMap<String, Tunnel>>> = LazyLock::new(Default::default);

fn free_loopback_port() -> Result<u16, Failure> {
    std::net::TcpListener::bind(("127.0.0.1", 0))
        .and_then(|l| l.local_addr())
        .map(|a| a.port())
        .map_err(|error| ssh_failure(format!("Could not reserve a local port: {error}")))
}

async fn descriptor_answers(http: &reqwest::Client, base: &str, timeout: Duration) -> bool {
    crate::auth::descriptor(http, base, timeout).await.is_ok()
}

/// `startSshTunnel`: `ssh -N -L` to the host's server, up once the forward listens and the
/// server answers through it.
async fn start_tunnel(
    target: &SshTarget,
    remote_port: u16,
    http: &reqwest::Client,
    secret: Option<&str>,
    control_path: Option<&str>,
) -> Result<Tunnel, Failure> {
    let spec = host_spec(target)?;
    let local_port = free_loopback_port()?;
    let args = tunnel_args(target, &spec, local_port, remote_port, secret.is_none(), control_path);
    let mut command = tokio::process::Command::new(ssh_command());
    command
        .args(&args)
        .stdin(if control_path.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    auth_env(&mut command, secret);
    let mut child = command
        .spawn()
        .map_err(|error| ssh_failure(format!("Failed to spawn SSH tunnel for {}: {error}", target.alias)))?;
    let control = control_path.map(|path| Control {
        path: path.to_owned(),
        forward: format!("127.0.0.1:{local_port}:127.0.0.1:{remote_port}"),
        _stdin: child.stdin.take(),
    });
    let base = format!("http://127.0.0.1:{local_port}/");
    let ready = async {
        // ssh binds the forward only after it connects.
        let deadline = tokio::time::Instant::now() + SSH_TUNNEL_CONNECT_TIMEOUT;
        while tokio::net::TcpStream::connect(("127.0.0.1", local_port)).await.is_err() {
            if tokio::time::Instant::now() > deadline {
                return Err(ssh_failure(format!(
                    "SSH connection to {} did not come up within {}ms.",
                    target.alias,
                    SSH_TUNNEL_CONNECT_TIMEOUT.as_millis()
                )));
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let deadline = tokio::time::Instant::now() + SSH_READY_TIMEOUT;
        while !descriptor_answers(http, &base, SSH_TUNNEL_READY_PROBE_TIMEOUT).await {
            if tokio::time::Instant::now() > deadline {
                return Err(ssh_failure(format!(
                    "Timed out waiting {}ms for backend readiness at {base}.",
                    SSH_READY_TIMEOUT.as_millis()
                )));
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        Ok(())
    };
    let mut stderr = child.stderr.take();
    let exited = async {
        let mut tail = String::new();
        if let Some(pipe) = stderr.as_mut() {
            let _ = pipe.read_to_string(&mut tail).await;
        }
        tail
    };
    tokio::select! {
        result = ready => {
            if let Err(failure) = result {
                close_tunnel(Tunnel { child, target: target.clone(), local_port, server_kind: String::new(), control }).await;
                return Err(failure);
            }
            Ok(Tunnel { child, target: target.clone(), local_port, server_kind: String::new(), control })
        }
        tail = exited => {
            let _ = child.kill().await;
            if let Some(control) = &control {
                cancel_forward(target, control).await;
            }
            let tail = tail.trim();
            Err(ssh_failure(if tail.is_empty() {
                format!("SSH tunnel exited unexpectedly for {}.", target.alias)
            } else {
                tail.to_owned()
            }))
        }
    }
}

/// `startSshTunnel`'s command: a plain `ssh -N -L`, or, through a live ControlMaster, a mux
/// client that holds a session open on stdin so its exit means the tunnel is gone.
fn tunnel_args(
    target: &SshTarget,
    spec: &str,
    local_port: u16,
    remote_port: u16,
    batch: bool,
    control_path: Option<&str>,
) -> Vec<String> {
    let Some(path) = control_path else {
        let mut args = base_args(target, batch);
        args.extend(
            [
                "-o", "ExitOnForwardFailure=yes",
                "-o", "ControlMaster=no",
                "-o", "ControlPath=none",
                "-o", "ControlPersist=no",
                "-o", "ServerAliveInterval=15",
                "-o", "ServerAliveCountMax=3",
                "-n", "-N", "-L",
            ]
            .map(str::to_owned),
        );
        args.extend([format!("{local_port}:127.0.0.1:{remote_port}"), "--".into(), spec.to_owned()]);
        return args;
    };
    let mut args = base_args(target, true);
    args.extend(control_master_args(path));
    // The master's own GatewayPorts would otherwise decide the bind address.
    args.extend(
        [
            "-o".to_owned(),
            "ExitOnForwardFailure=yes".into(),
            "-o".into(),
            "ControlMaster=no".into(),
            "-T".into(),
            "-L".into(),
            format!("127.0.0.1:{local_port}:127.0.0.1:{remote_port}"),
            "--".into(),
            spec.to_owned(),
            "sh -c 'exec cat >/dev/null'".into(),
        ],
    );
    args
}

/// `DesktopSshEnvironmentBootstrap`.
pub struct Bootstrap {
    pub target: SshTarget,
    pub http_base_url: String,
    pub ws_base_url: String,
    pub pairing_token: Option<String>,
}

/// `ensureEnvironment`: a live forward to the host's server, reused while it answers.
pub async fn ensure(http: &reqwest::Client, target: &SshTarget, pairing: bool) -> Result<Bootstrap, Failure> {
    let base = resolve(if target.alias.is_empty() { &target.hostname } else { &target.alias }).await?;
    let resolved = SshTarget {
        username: target.username.clone().or(base.username.clone()),
        port: target.port.or(base.port),
        ..base
    };
    let key = connection_key(&resolved);
    let mut tunnels = TUNNELS.lock().await;
    let reusable = match tunnels.get_mut(&key) {
        Some(tunnel) => {
            let base = format!("http://127.0.0.1:{}/", tunnel.local_port);
            let running = tunnel.child.try_wait().ok().flatten().is_none();
            running && descriptor_answers(http, &base, SSH_TUNNEL_READY_PROBE_TIMEOUT).await
        }
        None => false,
    };
    if !reusable {
        if let Some(stale) = tunnels.remove(&key) {
            close_tunnel(stale).await;
        }
        let target = &resolved;
        let (remote_port, kind) =
            with_auth(target, |secret| Box::pin(async move { launch(target, secret.as_deref()).await })).await?;
        // A fresh login cannot answer a second factor such as Duo, but the user's signed-in
        // ControlMaster already has. Without one, the auth failure goes on to the password prompt.
        let mut tunnel = with_auth(target, |secret| {
            Box::pin(async move {
                match start_tunnel(target, remote_port, http, secret.as_deref(), None).await {
                    Err(failure) if is_auth_failure(&failure.detail) => match find_live_control_path(target).await {
                        Some(path) => start_tunnel(target, remote_port, http, secret.as_deref(), Some(&path)).await,
                        None => Err(failure),
                    },
                    other => other,
                }
            })
        })
        .await?;
        tunnel.server_kind = kind;
        tunnels.insert(key.clone(), tunnel);
    }
    let Some(tunnel) = tunnels.get(&key) else {
        return Err(ssh_failure("The SSH tunnel closed."));
    };
    let local_port = tunnel.local_port;
    drop(tunnels);
    let pairing_token = if pairing {
        let target = &resolved;
        Some(
            with_auth(target, |secret| {
                Box::pin(async move { issue_pairing_token(target, secret.as_deref()).await })
            })
            .await?,
        )
    } else {
        None
    };
    Ok(Bootstrap {
        // Callers save this target; a port `ssh -G` resolved would pin the alias's Port.
        target: SshTarget { port: target.port, ..resolved },
        http_base_url: format!("http://127.0.0.1:{local_port}/"),
        ws_base_url: format!("ws://127.0.0.1:{local_port}/"),
        pairing_token,
    })
}

/// `disconnectEnvironment`: closes the forward, and stops the host's server only when this app
/// started it; a server found running stays up.
pub async fn disconnect(target: &SshTarget) {
    let base = match resolve(if target.alias.is_empty() { &target.hostname } else { &target.alias }).await {
        Ok(base) => SshTarget {
            username: target.username.clone().or(base.username.clone()),
            port: target.port.or(base.port),
            ..base
        },
        Err(_) => target.clone(),
    };
    let Some(tunnel) = TUNNELS.lock().await.remove(&connection_key(&base)) else {
        return;
    };
    let tunnel = close_tunnel(tunnel).await;
    if tunnel.server_kind == "external" {
        return;
    }
    let secret = SECRETS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&connection_key(&tunnel.target))
        .cloned();
    let script = stop_script(&remote_state_key(&tunnel.target), launcher_id().as_deref());
    let _ = run(&tunnel.target, &[], &["sh".into(), "-s".into()], Some(&script), DEFAULT_SSH_COMMAND_TIMEOUT, secret.as_deref()).await;
}

/// `closeAllTunnels`: the forwards end with the app; the servers they reach keep running.
pub fn close_all() {
    if let Ok(mut tunnels) = TUNNELS.try_lock() {
        for tunnel in tunnels.values_mut() {
            let _ = tunnel.child.start_kill();
            // The app is quitting: the master drops the forward without waiting on us.
            if let (Some(control), Ok(spec)) = (&tunnel.control, host_spec(&tunnel.target)) {
                let mut args = base_args(&tunnel.target, true);
                args.extend(control_master_args(&control.path));
                args.extend(["-O".into(), "cancel".into(), "-L".into(), control.forward.clone(), "--".into(), spec]);
                let _ = std::process::Command::new(ssh_command())
                    .args(args)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn();
            }
        }
        tunnels.clear();
    }
}

/// `DesktopSshEnvironmentBootstrap` once paired: the forward's address and the saved token.
pub struct Prepared {
    pub http_base_url: String,
    pub ws_base_url: String,
    pub token: String,
}

/// The SSH broker (`makeSshBroker`): each pairing adds a session on the host, so connects
/// reuse the saved token and pair again only when there is none or the host refused it.
pub async fn prepare(
    http: &reqwest::Client,
    _environment_id: &str,
    _connection_id: &str,
    target: &SshTarget,
    token: Option<&str>,
) -> Result<Prepared, Failure> {
    let bootstrap = ensure(http, target, token.is_none()).await?;
    let token = match (token, bootstrap.pairing_token) {
        (Some(token), _) => token.to_owned(),
        (None, Some(code)) => crate::auth::pair(http, &bootstrap.http_base_url, &code).await?,
        (None, None) => return Err(ssh_failure("SSH pairing did not return a credential.")),
    };
    Ok(Prepared {
        http_base_url: bootstrap.http_base_url,
        ws_base_url: bootstrap.ws_base_url,
        token,
    })
}

/// `provisionSshRegistration`: starts or finds the server over SSH, pairs with a code minted
/// there, and names the saved route by the host it reaches. With `expected`, a host that answers
/// as another machine is refused.
pub async fn provision(
    http: &reqwest::Client,
    target: &SshTarget,
    expected: Option<&str>,
) -> Result<super::catalog::SavedEnvironment, String> {
    let bootstrap = ensure(http, target, true).await.map_err(|f| format_error(&f.detail))?;
    let descriptor = crate::auth::descriptor(http, &bootstrap.http_base_url, crate::auth::REMOTE_REQUEST_TIMEOUT)
        .await
        .map_err(|f| f.detail)?;
    let environment_id = descriptor
        .get("environmentId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let label = descriptor
        .get("label")
        .and_then(Value::as_str)
        .filter(|l| !l.trim().is_empty())
        .unwrap_or(&bootstrap.target.alias)
        .to_owned();
    if let Some(expected) = expected
        && expected != environment_id
    {
        return Err(format!(
            "That address reaches {label}, a different machine. Add it as its own environment instead."
        ));
    }
    let code = bootstrap.pairing_token.clone().unwrap_or_default();
    let token = crate::auth::pair(http, &bootstrap.http_base_url, &code)
        .await
        .map_err(|f| f.detail)?;
    let connection_id = format!(
        "ssh:{environment_id}:{}",
        super::routes::ssh_target_key(&bootstrap.target)
    );
    Ok(super::catalog::SavedEnvironment {
        environment_id,
        label,
        routes: vec![super::catalog::SavedRoute::Ssh {
            connection_id,
            target: bootstrap.target,
            token,
        }],
        enabled: true,
        descriptor: Some(descriptor),
    })
}

/// `formatDesktopSshConnectionError`.
pub fn format_error(message: &str) -> String {
    let trimmed = message.trim();
    if trimmed.is_empty() {
        "Failed to connect SSH host.".into()
    } else {
        trimmed.to_owned()
    }
}

/// `filterDiscoveredSshHosts`: aliases that start with the query, then those containing it.
pub fn filter_hosts<'a>(hosts: &'a [DiscoveredHost], query: &str) -> Vec<&'a DiscoveredHost> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return hosts.iter().collect();
    }
    let (prefix, rest): (Vec<&DiscoveredHost>, Vec<&DiscoveredHost>) = hosts
        .iter()
        .filter(|h| {
            let alias = h.target.alias.to_lowercase();
            alias.contains(&query) || h.target.hostname.to_lowercase().contains(&query)
        })
        .partition(|h| h.target.alias.to_lowercase().starts_with(&query));
    prefix.into_iter().chain(rest).collect()
}

/// `DesktopDiscoveredSshHost`.
#[derive(Clone, Debug, PartialEq)]
pub struct DiscoveredHost {
    pub target: SshTarget,
    /// `ssh-config` or `known-hosts`.
    pub from_config: bool,
}

/// `parseSshConfigLine`: the keyword, then arguments split as OpenSSH does. `None` arguments
/// mean the quoting was invalid.
fn parse_config_line(line: &str) -> Option<(String, Option<Vec<String>>)> {
    let line = line.trim_end_matches([' ', '\t', '\r', '\x0c']);
    let line = line.trim_start_matches([' ', '\t', '\r']);
    if line.is_empty() {
        return None;
    }
    let end = line.find([' ', '\t', '\r', '=']).unwrap_or(line.len());
    let directive = line[..end].to_lowercase();
    let mut rest = line[end..].trim_start_matches([' ', '\t', '\r']);
    rest = rest.strip_prefix('=').unwrap_or(rest).trim_start_matches([' ', '\t', '\r']);
    let mut args = Vec::new();
    let mut token: Option<String> = None;
    let mut quote: Option<char> = None;
    let chars: Vec<char> = rest.chars().collect();
    let mut index = 0;
    while index < chars.len() {
        let c = chars[index];
        let next = chars.get(index + 1).copied();
        if c == '\\' && matches!(next, Some('"' | '\'' | '\\')) || (c == '\\' && quote.is_none() && next == Some(' ')) {
            token.get_or_insert_default().push(next.unwrap_or_default());
            index += 2;
            continue;
        }
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => token.get_or_insert_default().push(c),
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                token.get_or_insert_default();
            }
            None if c == ' ' || c == '\t' => {
                if let Some(t) = token.take() {
                    args.push(t);
                }
            }
            None if c == '#' && token.is_none() => break,
            None => token.get_or_insert_default().push(c),
        }
        index += 1;
    }
    if quote.is_some() {
        return Some((directive, None));
    }
    if let Some(t) = token {
        args.push(t);
    }
    Some((directive, Some(args)))
}

fn has_pattern(value: &str) -> bool {
    value.contains('*') || value.contains('?') || value.starts_with('!')
}

fn glob_matches(pattern: &str, value: &str) -> bool {
    let (p, v) = (pattern.as_bytes(), value.as_bytes());
    let (mut pi, mut vi, mut star, mut mark) = (0, 0, None, 0);
    while vi < v.len() {
        if pi < p.len() && (p[pi] == b'?' || p[pi] == v[vi]) {
            pi += 1;
            vi += 1;
        } else if pi < p.len() && p[pi] == b'*' {
            star = Some(pi);
            mark = vi;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            vi = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}

fn matches_hosts(alias: &str, patterns: &[String]) -> bool {
    let mut matched = false;
    for pattern in patterns {
        let (negated, host) = match pattern.strip_prefix('!') {
            Some(rest) => (true, rest),
            None => (false, pattern.as_str()),
        };
        let hit = host == "*" || if has_pattern(host) { glob_matches(host, alias) } else { host == alias };
        if !hit {
            continue;
        }
        if negated {
            return false;
        }
        matched = true;
    }
    matched
}

/// A `HostName` or `Port` line and the `Host` blocks it is under; `None` conditions or value
/// make the answer uncertain, as a `Match` block or an unreadable `Include` does.
struct Rule {
    conditions: Vec<Option<Vec<String>>>,
    directive: Option<&'static str>,
    value: Option<String>,
}

fn collect_config(path: &Path, home: &Path, visited: &mut Vec<PathBuf>, aliases: &mut Vec<String>, rules: &mut Vec<Rule>, inherited: &[Option<Vec<String>>]) {
    let Ok(resolved) = path.canonicalize() else { return };
    if visited.contains(&resolved) {
        rules.push(Rule { conditions: inherited.to_vec(), directive: None, value: None });
        return;
    }
    let Ok(raw) = std::fs::read_to_string(&resolved) else { return };
    visited.push(resolved);
    let mut condition: Option<Vec<String>> = Some(vec!["*".into()]);
    for line in raw.lines() {
        let Some((directive, args)) = parse_config_line(line) else { continue };
        let mut conditions = inherited.to_vec();
        conditions.push(condition.clone());
        match directive.as_str() {
            "host" => {
                for alias in args.iter().flatten() {
                    if !alias.is_empty() && !has_pattern(alias) && !aliases.contains(alias) {
                        aliases.push(alias.clone());
                    }
                }
                condition = args;
            }
            "match" => condition = None,
            "hostname" => rules.push(Rule {
                conditions,
                directive: Some("hostname"),
                value: args.filter(|a| a.len() == 1).map(|a| a[0].clone()),
            }),
            "port" => rules.push(Rule {
                conditions,
                directive: Some("port"),
                value: args
                    .filter(|a| a.len() == 1)
                    .and_then(|a| a[0].parse::<u16>().ok())
                    .filter(|p| *p >= 1)
                    .map(|p| p.to_string()),
            }),
            "include" => {
                let Some(patterns) = args else {
                    rules.push(Rule { conditions, directive: None, value: None });
                    continue;
                };
                for pattern in patterns {
                    let expanded = if let Some(rest) = pattern.strip_prefix('~') {
                        home.join(rest.trim_start_matches('/'))
                    } else if Path::new(&pattern).is_absolute() {
                        PathBuf::from(&pattern)
                    } else {
                        home.join(".ssh").join(&pattern)
                    };
                    for file in expand_glob(&expanded) {
                        collect_config(&file, home, visited, aliases, rules, &conditions);
                    }
                }
            }
            _ => {}
        }
    }
}

fn expand_glob(pattern: &Path) -> Vec<PathBuf> {
    let text = pattern.to_string_lossy();
    if !text.contains('*') && !text.contains('?') {
        return if pattern.exists() { vec![pattern.to_owned()] } else { Vec::new() };
    }
    let (Some(dir), Some(base)) = (pattern.parent(), pattern.file_name().map(|b| b.to_string_lossy().to_string())) else {
        return Vec::new();
    };
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                    (!name.starts_with('.') || base.starts_with('.')) && glob_matches(&base, &name)
                })
                .collect()
        })
        .unwrap_or_default();
    found.sort();
    found
}

fn configured(alias: &str, directive: &str, rules: &[Rule]) -> Option<Option<String>> {
    for rule in rules {
        if rule.directive.is_some_and(|d| d != directive)
            || rule.conditions.iter().any(|c| c.as_ref().is_some_and(|c| !matches_hosts(alias, c)))
        {
            continue;
        }
        if rule.conditions.iter().any(Option::is_none) || rule.value.is_none() {
            return Some(None);
        }
        return Some(rule.value.clone());
    }
    None
}

/// `parseKnownHosts`: hostnames ssh has trusted, without hashed or wildcard entries.
pub fn parse_known_hosts(raw: &str) -> Vec<(String, Option<u16>)> {
    let mut hosts: Vec<(String, Option<u16>)> = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let trimmed = trimmed.strip_prefix("@cert-authority").map_or(trimmed, str::trim_start);
        let field = trimmed.split_whitespace().next().unwrap_or_default();
        if field.is_empty() || field.starts_with('|') || field.starts_with('@') {
            continue;
        }
        for raw_host in field.split(',') {
            let raw_host = raw_host.trim();
            let parsed = if let Some(inner) = raw_host.strip_prefix('[') {
                inner.split_once("]:").and_then(|(host, port)| {
                    port.parse::<u16>().ok().filter(|p| *p >= 1).map(|p| (host.to_owned(), Some(p)))
                })
            } else if !raw_host.contains(':') || raw_host.find(':') != raw_host.rfind(':') {
                Some((raw_host.to_owned(), None))
            } else {
                Some((raw_host[..raw_host.rfind(':').unwrap_or(raw_host.len())].to_owned(), None))
            };
            let Some((host, port)) = parsed else { continue };
            let host = host.trim().to_owned();
            if host.is_empty() || has_pattern(&host) || hosts.contains(&(host.clone(), port)) {
                continue;
            }
            hosts.push((host, port));
        }
    }
    hosts.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.unwrap_or(0).cmp(&b.1.unwrap_or(0))));
    hosts
}

/// `discoverSshHosts`: the aliases of `~/.ssh/config`, then the `known_hosts` hosts no alias
/// already reaches.
pub fn discover(home: &Path) -> Vec<DiscoveredHost> {
    let ssh = home.join(".ssh");
    let mut aliases = Vec::new();
    let mut rules = Vec::new();
    collect_config(&ssh.join("config"), home, &mut Vec::new(), &mut aliases, &mut rules, &[]);
    let known = std::fs::read_to_string(ssh.join("known_hosts")).map(|raw| parse_known_hosts(&raw)).unwrap_or_default();
    let mut names: Vec<String> = Vec::new();
    let mut destinations: Vec<String> = Vec::new();
    let mut found: Vec<DiscoveredHost> = Vec::new();
    for alias in &aliases {
        let hostname = configured(alias, "hostname", &rules)
            .flatten()
            .filter(|h| !h.contains('$') && !h.replace("%h", "").contains('%'))
            .map(|h| h.replace("%h", alias));
        let port = match configured(alias, "port", &rules) {
            None => "22".to_owned(),
            Some(port) => port.unwrap_or_else(|| "*".into()),
        };
        for name in std::iter::once(alias.clone()).chain(hostname.clone()) {
            names.push(name.to_lowercase());
            destinations.push(format!("{}\0{port}", name.to_lowercase()));
        }
        found.push(DiscoveredHost {
            target: SshTarget {
                alias: alias.clone(),
                hostname: hostname.unwrap_or_else(|| alias.clone()),
                username: None,
                port: None,
            },
            from_config: true,
        });
    }
    for (hostname, port) in known {
        let name = hostname.to_lowercase();
        let covered = match port {
            None => names.contains(&name),
            Some(port) => {
                destinations.contains(&format!("{name}\0{port}")) || destinations.contains(&format!("{name}\0*"))
            }
        };
        if covered {
            continue;
        }
        found.push(DiscoveredHost {
            target: SshTarget {
                alias: hostname.clone(),
                hostname,
                username: None,
                port,
            },
            from_config: false,
        });
    }
    found.sort_by(|a, b| a.target.alias.cmp(&b.target.alias));
    found
}

/// `parseManualDesktopSshTarget`: `user@host:port` (or `[v6]:port`) or the separate fields.
pub fn parse_manual_target(host: &str, username: &str, port: &str) -> Result<SshTarget, String> {
    const REQUIRED: &str = "SSH host or alias is required.";
    const PORT: &str = "SSH port must be between 1 and 65535.";
    let mut hostname = host.trim().to_owned();
    if hostname.is_empty() {
        return Err(REQUIRED.into());
    }
    let mut user = Some(username.trim().to_owned()).filter(|u| !u.is_empty());
    let mut port_number: Option<Option<u32>> = None;
    if let Some(at) = hostname.rfind('@').filter(|at| *at > 0) {
        let inline = hostname[..at].trim().to_owned();
        hostname = hostname[at + 1..].trim().to_owned();
        if user.is_none() && !inline.is_empty() {
            user = Some(inline);
        }
    }
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if let Some(inner) = hostname.strip_prefix('[') {
        if let Some((host, rest)) = inner.split_once(']') {
            let port_part = rest.strip_prefix(':');
            if rest.is_empty() || port_part.is_some_and(digits) {
                port_number = port_part.map(|p| p.parse().ok());
                hostname = host.trim().to_owned();
            }
        }
    } else {
        let segments: Vec<&str> = hostname.split(':').collect();
        if segments.len() == 2 && digits(segments[1]) {
            port_number = Some(segments[1].parse().ok());
            hostname = segments[0].trim().to_owned();
        }
    }
    let raw_port = port.trim();
    if !raw_port.is_empty() {
        port_number = Some(if digits(raw_port) { raw_port.parse().ok() } else { None });
    }
    if hostname.is_empty() {
        return Err(REQUIRED.into());
    }
    let port = match port_number {
        None => None,
        Some(Some(p)) if (1..=65_535).contains(&p) => Some(p as u16),
        Some(_) => return Err(PORT.into()),
    };
    Ok(SshTarget {
        alias: hostname.clone(),
        hostname,
        username: user,
        port,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(alias: &str, user: Option<&str>, port: Option<u16>) -> SshTarget {
        SshTarget {
            alias: alias.into(),
            hostname: format!("{alias}.lan"),
            username: user.map(str::to_owned),
            port,
        }
    }

    #[test]
    fn a_live_control_master_carries_the_forward_on_loopback() {
        let host = target("devbox", Some("me"), Some(2222));
        let direct = tunnel_args(&host, "me@devbox", 41000, 3773, true, None);
        assert!(direct.windows(2).any(|w| w == ["-o", "ControlPath=none"]));
        assert_eq!(&direct[direct.len() - 3..], ["41000:127.0.0.1:3773", "--", "me@devbox"]);
        let mux = tunnel_args(&host, "me@devbox", 41000, 3773, false, Some("/tmp/cm-%C"));
        assert!(mux.windows(2).any(|w| w == ["-o", "BatchMode=yes"]), "a mux client never prompts");
        assert!(mux.windows(2).any(|w| w == ["-F", "none"]));
        assert!(mux.windows(2).any(|w| w == ["-o", "ControlPath=/tmp/cm-%C"]));
        assert!(mux.windows(2).any(|w| w == ["-o", "ProxyCommand=false"]));
        assert!(mux.windows(2).any(|w| w == ["-L", "127.0.0.1:41000:127.0.0.1:3773"]));
        assert_eq!(mux.last().unwrap(), "sh -c 'exec cat >/dev/null'");
        assert!(!mux.contains(&"-N".to_owned()), "a session holds the mux client open");
        let resolved = "user me\nhostname devbox.lan\ncontrolpath /home/me/.ssh/cm-abc\nport 2222\n";
        assert_eq!(config_value(resolved, "controlpath").as_deref(), Some("/home/me/.ssh/cm-abc"));
        assert_eq!(config_value("controlpath none\n", "controlpath").as_deref(), Some("none"));
        assert_eq!(config_value("user me\n", "controlpath"), None);
    }

    #[test]
    fn askpass_starts_node_for_win32_openssh_and_the_shell_helper_otherwise() {
        let helper = Path::new("C:/Temp/t3code-ssh-askpass/ssh-askpass.sh");
        assert_eq!(askpass_command(helper, false), helper.as_os_str());
        let node = askpass_command(helper, true).to_string_lossy().into_owned();
        assert!(node.starts_with('"'), "quoted, so Win32-OpenSSH runs it as written");
        assert!(node.ends_with("ssh-askpass.cjs\""));
        assert!(ASKPASS_WINDOWS_NODE_SCRIPT.contains("T3_SSH_AUTH_SECRET\" in process.env"));
    }

    #[test]
    fn the_remote_scripts_are_packages_ssh_own_with_their_placeholders_filled() {
        let launch = launch_script("1.2.3").unwrap();
        assert!(launch.starts_with("set -eu"));
        assert!(!launch.contains("@@"), "every placeholder is filled");
        assert!(launch.contains("'1.2.3'"));
        assert!(launch.contains("printf '{\"remotePort\":%s,\"serverKind\":\"%s\"}\\n'"));
        let pairing = pairing_script("abcd", "1.2.3").unwrap();
        assert!(!pairing.contains("@@"));
        assert!(!stop_script("abcd", Some("f".repeat(32).as_str())).contains("@@"));
        assert!(runner_script("1.2").is_err());
        assert!(runner_script("1.2.3-nightly.20261201").is_ok());
        assert!(runner_script("1.2.3;rm").is_err());
    }

    #[test]
    fn targets_key_and_format_like_packages_ssh() {
        let t = target("devbox", Some("julius"), Some(2222));
        assert_eq!(connection_key(&t), "devbox\0devbox.lan\0julius\u{0}2222");
        assert_eq!(remote_state_key(&t).len(), 16);
        assert_eq!(format_target(&t), "julius@devbox.lan:2222");
        assert_eq!(host_spec(&t).unwrap(), "julius@devbox");
        assert_eq!(base_args(&t, true)[1], "BatchMode=yes");
        assert_eq!(&base_args(&t, false)[8..], ["-p", "2222"]);
        assert_eq!(shell_single_quote("it's"), "'it'\\''s'");
        let shell = login_shell_args("key id");
        assert!(shell[2].contains("exec sh -s -- key id"));
    }

    #[test]
    fn ssh_g_output_resolves_the_alias() {
        let output = "user julius\nhostname 10.0.0.5\nport 2200\nhostname ignored\n";
        let resolved = parse_resolve_output("box", output);
        assert_eq!(resolved, SshTarget { alias: "box".into(), hostname: "10.0.0.5".into(), username: Some("julius".into()), port: Some(2200) });
        assert_eq!(parse_resolve_output("box", "").hostname, "box");
    }

    #[test]
    fn auth_failures_are_told_from_other_errors() {
        assert!(is_auth_failure("julius@box: Permission denied (publickey,password)."));
        assert!(is_auth_failure("Too many authentication failures"));
        assert!(!is_auth_failure("ssh: connect to host box port 22: Connection refused"));
        assert!(is_agent_signing_failure("sign_and_send_pubkey: signing failed for ED25519 \"x\" from agent: agent refused operation"));
        let message = host_key_message(&target("box", None, Some(2222)), "box", "Host key verification failed.").unwrap();
        assert!(message.contains("Run `ssh -p 2222 box` in a terminal"));
    }

    #[test]
    fn config_lines_split_like_openssh() {
        assert_eq!(parse_config_line("Host a b"), Some(("host".into(), Some(vec!["a".into(), "b".into()]))));
        assert_eq!(parse_config_line("  HostName=\"my host\""), Some(("hostname".into(), Some(vec!["my host".into()]))));
        assert_eq!(parse_config_line("Port 22 # comment"), Some(("port".into(), Some(vec!["22".into()]))));
        assert_eq!(parse_config_line("Host \"open").unwrap().1, None);
        assert!(glob_matches("*.lan", "box.lan"));
        assert!(!glob_matches("b?x", "bx"));
        assert!(matches_hosts("box", &["*".into(), "!other".into()]));
        assert!(!matches_hosts("box", &["*".into(), "!box".into()]));
    }

    #[test]
    fn discovery_lists_aliases_then_known_hosts_no_alias_covers() {
        let home = std::env::temp_dir().join(format!("t3-ssh-discovery-{}", std::process::id()));
        let ssh = home.join(".ssh");
        std::fs::create_dir_all(&ssh).unwrap();
        std::fs::write(
            ssh.join("config"),
            "Host devbox\n  HostName 10.0.0.5\n  Port 2200\nHost *.corp wild\nHost plain\n",
        )
        .unwrap();
        std::fs::write(
            ssh.join("known_hosts"),
            "10.0.0.5 ssh-ed25519 AAA\n[10.0.0.5]:2200 ssh-ed25519 AAA\nplain ssh-ed25519 AAA\nother.example.com ssh-rsa AAA\n|1|hashed ssh-rsa AAA\n[jump]:2022 ssh-ed25519 AAA\n",
        )
        .unwrap();
        let found = discover(&home);
        let aliases: Vec<&str> = found.iter().map(|h| h.target.alias.as_str()).collect();
        assert_eq!(aliases, vec!["devbox", "jump", "other.example.com", "plain", "wild"]);
        let devbox = found.iter().find(|h| h.target.alias == "devbox").unwrap();
        assert!(devbox.from_config);
        assert_eq!(devbox.target.hostname, "10.0.0.5");
        let jump = found.iter().find(|h| h.target.alias == "jump").unwrap();
        assert_eq!(jump.target.port, Some(2022));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn host_suggestions_put_prefix_matches_first() {
        let host = |alias: &str, hostname: &str| DiscoveredHost {
            target: SshTarget { alias: alias.into(), hostname: hostname.into(), username: None, port: None },
            from_config: true,
        };
        let hosts = vec![host("my-box", "10.0.0.1"), host("box", "box.lan"), host("vps", "box.example.com")];
        let names: Vec<&str> = filter_hosts(&hosts, "box").iter().map(|h| h.target.alias.as_str()).collect();
        assert_eq!(names, vec!["box", "my-box", "vps"]);
        assert_eq!(filter_hosts(&hosts, " ").len(), 3);
    }

    #[test]
    fn manual_targets_take_user_and_port_from_the_host() {
        assert_eq!(
            parse_manual_target("julius@box:2222", "", "").unwrap(),
            SshTarget { alias: "box".into(), hostname: "box".into(), username: Some("julius".into()), port: Some(2222) }
        );
        assert_eq!(parse_manual_target("box", "me", "22").unwrap().username.as_deref(), Some("me"));
        assert_eq!(parse_manual_target("", "", "").unwrap_err(), "SSH host or alias is required.");
        for port in ["22.5", "1e3", "2222garbage", "70000"] {
            assert_eq!(parse_manual_target("devbox", "", port).unwrap_err(), "SSH port must be between 1 and 65535.");
        }
    }

    #[test]
    fn ipv6_hosts_are_bracketed_when_a_port_is_shown() {
        let t = SshTarget { alias: "devbox".into(), username: Some("root".into()), hostname: "::1".into(), port: Some(2222) };
        assert_eq!(format_target(&t), "root@[::1]:2222");
        let parsed = parse_manual_target(&format_target(&t), "", "").unwrap();
        assert_eq!((parsed.username.as_deref(), parsed.hostname.as_str(), parsed.port), (Some("root"), "::1", Some(2222)));
        assert_eq!(format_target(&SshTarget { username: None, port: None, ..t.clone() }), "::1");
        assert_eq!(format_target(&SshTarget { hostname: "devbox".into(), ..t }), "root@devbox:2222");
    }
}
