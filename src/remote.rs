//! SSH and Docker exec transport for remote herdr-core.

use crate::hc::{self, Core};
use crate::settings::RemoteEntry;
use anyhow::{Context, Result};
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

pub use crate::settings::{RemoteEntry as Entry, validate_remote_entry as validate_entry};

const HELLO_TIMEOUT: Duration = Duration::from_secs(15);
const DEFAULT_TEST_TIMEOUT: Duration = Duration::from_secs(15);
const DOCKER_PS_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DockerContainer {
    pub id: String,
    pub name: String,
    pub image: String,
    pub status: String,
}

#[derive(Clone, Debug)]
pub enum ConnectedTarget {
    Local,
    Remote(RemoteEntry),
}

static CURRENT_TARGET: std::sync::Mutex<ConnectedTarget> = std::sync::Mutex::new(ConnectedTarget::Local);
// Holds the currently installed Core and its target atomically, for routing that must not see a half-updated state
static INSTALLED_CONNECTION: std::sync::Mutex<Option<(std::sync::Weak<Core>, ConnectedTarget)>> = std::sync::Mutex::new(None);
// Global lock that pairs target publication with Core installation, preventing worker reads in between
static PUBLISH_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
// Current live Core for immediate reconnect on switch
static CURRENT_CORE: std::sync::Mutex<Option<std::sync::Weak<Core>>> = std::sync::Mutex::new(None);

pub fn current_remote() -> Option<String> {
    match CURRENT_TARGET.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        ConnectedTarget::Local => None,
        ConnectedTarget::Remote(entry) => Some(entry.name().to_owned()),
    }
}

pub fn current_target() -> ConnectedTarget {
    CURRENT_TARGET.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn set_current_target(target: ConnectedTarget) {
    *CURRENT_TARGET.lock().unwrap_or_else(|e| e.into_inner()) = target;
}

pub fn set_installed_connection(core: &Arc<Core>, target: ConnectedTarget) {
    let mut guard = INSTALLED_CONNECTION.lock().unwrap_or_else(|e| e.into_inner());
    *guard = Some((Arc::downgrade(core), target.clone()));
    *CURRENT_TARGET.lock().unwrap_or_else(|e| e.into_inner()) = target;
    // Also update CURRENT_CORE for immediate reconnect
    *CURRENT_CORE.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::downgrade(core));
}

pub fn publish_connection_atomic(core: &Arc<Core>, target: ConnectedTarget) {
    with_publish_lock(|| {
        set_installed_connection(core, target);
        crate::update::reset_core();
    });
}

pub fn set_current_core(core: &Arc<Core>) {
    *CURRENT_CORE.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::downgrade(core));
}

pub fn trigger_reconnect() -> Result<(), String> {
    let core = CURRENT_CORE.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|w| w.upgrade()).ok_or("no core connected".to_owned())?;
    // Kill child to trigger core.closed() -> reconnect loop
    if let Ok(mut child) = core.child.lock() {
        let _ = child.kill();
        Ok(())
    } else {
        Err("core child not available".into())
    }
}

pub fn set_installed_connection_atomic(core: &Arc<Core>, target: ConnectedTarget) {
    let _publish_guard = PUBLISH_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut guard = INSTALLED_CONNECTION.lock().unwrap_or_else(|e| e.into_inner());
    *guard = Some((Arc::downgrade(core), target.clone()));
    *CURRENT_TARGET.lock().unwrap_or_else(|e| e.into_inner()) = target;
}

pub fn current_installed_target_with_lock() -> Option<ConnectedTarget> {
    let _publish_guard = PUBLISH_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let guard = INSTALLED_CONNECTION.lock().unwrap_or_else(|e| e.into_inner());
    guard.as_ref().and_then(|(weak, target)| weak.upgrade().map(|_| target.clone()))
}

pub fn current_installed_connection() -> Option<(Arc<Core>, ConnectedTarget)> {
    let _publish_guard = PUBLISH_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let guard = INSTALLED_CONNECTION.lock().unwrap_or_else(|e| e.into_inner());
    guard.as_ref().and_then(|(weak, target)| weak.upgrade().map(|core| (core, target.clone())))
}

pub fn current_installed_remote_matches_unlocked(expected: &RemoteEntry, core: Option<&Arc<Core>>) -> bool {
    let guard = INSTALLED_CONNECTION.lock().unwrap_or_else(|e| e.into_inner());
    let Some((weak, target)) = guard.as_ref() else { return false; };
    let Some(installed) = weak.upgrade() else { return false; };
    if let Some(expected_core) = core && !Arc::ptr_eq(&installed, expected_core) {
        return false;
    }
    matches!(target, ConnectedTarget::Remote(cur) if cur == expected)
}

pub fn has_installed_connection_unlocked() -> bool {
    let guard = INSTALLED_CONNECTION.lock().unwrap_or_else(|e| e.into_inner());
    guard.as_ref().is_some_and(|(weak, _)| weak.strong_count() > 0)
}

pub fn with_publish_lock<F, R>(f: F) -> R
where
    F: FnOnce() -> R,
{
    let _guard = PUBLISH_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    f()
}

pub fn current_installed_target() -> Option<ConnectedTarget> {
    let guard = INSTALLED_CONNECTION.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((weak, target)) = guard.as_ref() {
        if weak.strong_count() > 0 {
            return Some(target.clone());
        }
    }
    None
}

pub fn current_remote_entry() -> Option<RemoteEntry> {
    match current_target() {
        ConnectedTarget::Remote(entry) => Some(entry),
        ConnectedTarget::Local => None,
    }
}

pub fn publish_connected_target(target: ConnectedTarget) {
    set_current_target(target);
}

pub(crate) fn expand_tilde(path: &str) -> String {
    if let Some(rest) = path.strip_prefix("~/") {
        if let Some(home) = dirs_home() {
            return format!("{}/{}", home.display(), rest);
        }
    } else if path == "~" {
        if let Some(home) = dirs_home() {
            return home.display().to_string();
        }
    }
    path.to_owned()
}

fn dirs_home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from).or_else(|| crate::mods::home().into())
}

fn is_valid_host_or_user(s: &str) -> bool {
    if s.is_empty() || s.starts_with('-') {
        return false;
    }
    if s.starts_with('[') && s.ends_with(']') {
        let inner = &s[1..s.len()-1];
        return !inner.is_empty() && inner.chars().all(|c| c.is_ascii_hexdigit() || c == ':' || c == '.');
    }
    s.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-')
}

/// POSIX single-quote escaping: ' -> '\''
pub fn quote_remote_arg(arg: &str) -> String {
    if arg.is_empty() {
        return "''".into();
    }
    let needs_quote = arg.chars().any(|c| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_' | '.' | '/' | ':'));
    if !needs_quote {
        return arg.to_owned();
    }
    let mut out = String::from("'");
    for ch in arg.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

pub fn ssh_args(entry: &RemoteEntry) -> Result<Vec<OsString>, String> {
    crate::settings::validate_remote_entry(entry)?;
    let RemoteEntry::Ssh { host, port, user, key, .. } = entry else {
        return Err("expected SSH remote entry".into());
    };
    let key = expand_tilde(key);
    if !is_valid_host_or_user(host) {
        return Err(format!("host {:?} is invalid or starts with '-'", host));
    }
    if !is_valid_host_or_user(user) {
        return Err(format!("user {:?} is invalid or starts with '-'", user));
    }
    let args: Vec<OsString> = vec![
        "-i".into(), key.into(),
        "-p".into(), port.to_string().into(),
        "-o".into(), "BatchMode=yes".into(),
        "-o".into(), "ConnectTimeout=10".into(),
        "-o".into(), "StrictHostKeyChecking=accept-new".into(),
        "-o".into(), "IdentitiesOnly=yes".into(),
        "-o".into(), "ServerAliveInterval=30".into(),
        "-o".into(), "ServerAliveCountMax=3".into(),
        "--".into(),
        format!("{}@{}", user, host).into(),
    ];
    Ok(args)
}

pub fn ssh_remote_command(entry: &RemoteEntry, args: &[String]) -> Result<Command, String> {
    let mut cmd = crate::spawn::detached_command("ssh");
    cmd.args(ssh_args(entry)?);
    if args.is_empty() {
        cmd.arg("hc");
        cmd.arg("connect");
    } else {
        // Build remote shell command with proper quoting
        let quoted: Vec<String> = args.iter().map(|a| quote_remote_arg(a)).collect();
        let remote_cmd = format!("hc {}", quoted.join(" "));
        cmd.arg(remote_cmd);
    }
    Ok(cmd)
}

pub fn docker_args(entry: &RemoteEntry, args: &[String]) -> Result<Vec<OsString>, String> {
    crate::settings::validate_remote_entry(entry)?;
    let RemoteEntry::Docker { container, user, .. } = entry else {
        return Err("expected Docker remote entry".into());
    };
    let mut out: Vec<OsString> = vec!["exec".into(), "-i".into()];
    if let Some(user) = user.as_deref().filter(|u| !u.is_empty()) {
        out.push("-u".into());
        out.push(user.into());
    }
    out.push(container.into());
    out.push("hc".into());
    if args.is_empty() {
        out.push("connect".into());
    } else {
        for arg in args {
            out.push(arg.into());
        }
    }
    Ok(out)
}

pub fn docker_remote_command(entry: &RemoteEntry, args: &[String]) -> Result<Command, String> {
    let mut cmd = crate::spawn::detached_command("docker");
    cmd.args(docker_args(entry, args)?);
    Ok(cmd)
}

pub fn remote_command(entry: &RemoteEntry, args: &[String]) -> Result<Command, String> {
    match entry {
        RemoteEntry::Ssh { .. } => ssh_remote_command(entry, args),
        RemoteEntry::Docker { .. } => docker_remote_command(entry, args),
    }
}

pub(crate) fn docker_ps_command() -> Command {
    let mut cmd = crate::spawn::detached_command("docker");
    cmd.args(["ps", "--format", "{{json .}}"]);
    cmd
}

pub(crate) fn parse_docker_ps_ndjson(stdout: &str) -> Result<Vec<DockerContainer>, String> {
    let mut containers = Vec::new();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let v: serde_json::Value = serde_json::from_str(trimmed)
            .map_err(|e| format!("invalid docker ps JSON output: {e}"))?;
        let id = v.get("ID").or_else(|| v.get("id")).and_then(|s| s.as_str()).unwrap_or("").trim().to_owned();
        let names = v.get("Names").or_else(|| v.get("names")).or_else(|| v.get("name")).and_then(|s| s.as_str()).unwrap_or("");
        let primary_name = names
            .split(',')
            .next()
            .unwrap_or("")
            .trim()
            .trim_start_matches('/')
            .to_owned();
        let name = if primary_name.is_empty() { id.clone() } else { primary_name };
        if name.is_empty() {
            continue;
        }
        let image = v.get("Image").or_else(|| v.get("image")).and_then(|s| s.as_str()).unwrap_or("").trim().to_owned();
        let status = v.get("Status").or_else(|| v.get("status")).and_then(|s| s.as_str()).unwrap_or("").trim().to_owned();
        containers.push(DockerContainer { id, name, image, status });
    }
    Ok(containers)
}

pub fn list_docker_containers() -> Result<Vec<DockerContainer>, String> {
    let mut cmd = docker_ps_command();
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let out = run_command_with_timeout(cmd, DOCKER_PS_TIMEOUT, "docker ps")
        .map_err(|e| if e == "not_found" { "docker not found — install Docker".to_owned() } else { e })?;
    if !out.success {
        let err = out.stderr.trim();
        return Err(if err.is_empty() { "docker ps failed".into() } else { err.to_owned() });
    }
    parse_docker_ps_ndjson(&out.stdout)
}

pub fn connect_target() -> Result<(Arc<Core>, ConnectedTarget), crate::setup::Need> {
    use crate::setup::Need;
    let choices = crate::settings::load_connection_choices().map_err(Need::Connect)?;
    // Check for malformed active_remote error first (non-string)
    if let Some(err) = &choices.active_remote_error {
        return Err(Need::Connect(format!("Active remote is invalid: {}", err.detail)));
    }
    if let Some(name) = &choices.active_remote {
        // Check if valid entry exists
        let has_valid = choices.remotes.iter().any(|r| r.name() == name);
        if !has_valid {
            if let Some(err) = choices.remote_errors.iter().find(|e| e.raw_name.as_deref() == Some(name.as_str())) {
                return Err(Need::Connect(format!("Active remote '{}' is invalid: {}", name, err.detail)));
            }
            // Not found at all
            return Err(Need::Connect(format!("Active remote '{}' not found", name)));
        }
        let entry = choices.remotes.iter().find(|r| r.name() == name).unwrap();
        crate::settings::validate_remote_entry(entry).map_err(|e| Need::Connect(format!("Active remote '{}' is invalid: {}", name, e)))?;
        let core = connect_remote(entry)?;
        return Ok((core, ConnectedTarget::Remote(entry.clone())));
    }
    // Local path: WSL-aware find → Core::connect
    // Skip local discovery if WSL active already handled, but we still need to find core
    let bin = crate::core_bin::find(choices.core.as_deref()).map_err(Need::Connect)?;
    match bin {
        None => Err(Need::Install),
        Some(bin) => {
            crate::core_bin::use_core(bin);
            let core = Core::connect().map_err(Need::connection)?;
            crate::hc::check(&core.hello).map_err(Need::Fix)?;
            Ok((core, ConnectedTarget::Local))
        }
    }
}

fn missing_program_message(entry: &RemoteEntry) -> &'static str {
    match entry {
        RemoteEntry::Ssh { .. } => "ssh not found — install OpenSSH",
        RemoteEntry::Docker { .. } => "docker not found — install Docker",
    }
}

fn is_docker_hc_missing_stderr(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    lower.contains("executable file not found")
        || lower.contains("no such file or directory")
        || (lower.contains("hc") && lower.contains("not found"))
}

pub fn connect_remote(entry: &RemoteEntry) -> Result<Arc<Core>, crate::setup::Need> {
    use crate::setup::Need;
    // Validate first so malformed targets fail before spawning
    if let Err(e) = crate::settings::validate_remote_entry(entry) {
        return Err(Need::Connect(format!("Active remote '{}' is invalid: {}", entry.name(), e)));
    }
    // Pre-checks
    match entry {
        RemoteEntry::Ssh { key, .. } => {
            if which_program("ssh").is_none() {
                return Err(Need::Connect("ssh not found — install OpenSSH".into()));
            }
            let key_path = expand_tilde(key);
            if !PathBuf::from(&key_path).exists() {
                return Err(Need::Connect(format!("Key file not found: {}", key)));
            }
        }
        RemoteEntry::Docker { .. } => {
            if which_program("docker").is_none() {
                return Err(Need::Connect("docker not found — install Docker".into()));
            }
        }
    }

    let mut cmd = remote_command(entry, &[]).map_err(Need::Connect)?;
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());

    let mut child = cmd.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            Need::Connect(missing_program_message(entry).into())
        } else {
            Need::Connect(format!("Failed to spawn {}: {e}", match entry {
                RemoteEntry::Ssh { .. } => "ssh",
                RemoteEntry::Docker { .. } => "docker",
            }))
        }
    })?;

    let mut stderr = child.stderr.take().unwrap();
    let (error_tx, errors) = std::sync::mpsc::channel();
    std::thread::Builder::new().name("remote-stderr".into()).spawn(move || {
        let mut captured = Vec::new();
        let mut buf = [0u8; 4096];
        while let Ok(n) = std::io::Read::read(&mut stderr, &mut buf) {
            if n == 0 { break; }
            captured.extend_from_slice(&buf[..n.min(65536 - captured.len())]);
        }
        let _ = error_tx.send(String::from_utf8_lossy(&captured).into_owned());
    }).map_err(|e| Need::Connect(e.to_string()))?;

    let mut stdin = child.stdin.take().unwrap();
    let mut reader = std::io::BufReader::new(child.stdout.take().unwrap());

    let hello = {
        let (send, recv) = std::sync::mpsc::channel();
        match std::thread::Builder::new().name("remote-hello".into()).spawn(move || {
            let result = read_hello(&mut stdin, &mut reader).map(|hello| (stdin, reader, hello));
            let _ = send.send(result);
        }) {
            Ok(_) => match recv.recv_timeout(HELLO_TIMEOUT) {
                Ok(result) => result,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(Need::Connect(format!("Remote core did not respond within {} seconds", HELLO_TIMEOUT.as_secs())));
                },
                Err(e) => Err(anyhow::anyhow!(e).into()),
            },
            Err(e) => Err(e.into()),
        }
    };

    let (mut stdin, mut reader, hello) = match hello {
        Ok(c) => c,
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            if error.is::<hc::ConnectError>() {
                return Err(Need::Connect(error.to_string()));
            }
            if let Some(ce) = error.downcast_ref::<hc::ConnectError>() {
                return Err(Need::Connect(ce.to_string()));
            }
            let stderr_text = errors.recv_timeout(Duration::from_secs(1)).unwrap_or_default();
            if !stderr_text.is_empty() {
                let trimmed = stderr_text.trim();
                match entry {
                    RemoteEntry::Ssh { .. } => {
                        if trimmed.contains("Permission denied") || trimmed.contains("Host key") || trimmed.contains("No such file") {
                            return Err(Need::Connect(trimmed.to_owned()));
                        }
                        return Err(Need::Connect(format!("{}: {}", error, trimmed)));
                    }
                    RemoteEntry::Docker { container, .. } => {
                        if is_docker_hc_missing_stderr(trimmed) {
                            return Err(Need::Connect(format!("herdr-core (hc) not found on PATH in container '{container}': {trimmed}")));
                        }
                        return Err(Need::Connect(trimmed.to_owned()));
                    }
                }
            }
            let msg = error.to_string();
            if msg.contains("bad hello") {
                return Err(Need::Connect(match entry {
                    RemoteEntry::Ssh { host, .. } => format!("herdr-core not installed on {}: {}", host, msg),
                    RemoteEntry::Docker { container, .. } => format!("herdr-core (hc) not installed or failed in container '{}': {}", container, msg),
                }));
            }
            return Err(Need::Connect(msg));
        }
    };

    if let Some(err) = hello.get("error") {
        let _ = child.kill();
        let _ = child.wait();
        return Err(Need::Connect(format!("core refused hello: {err}")));
    }

    // Check generation/version via hc::check
    let result_hello = hello.get("result").cloned().unwrap_or(hello.clone());
    if let Err(mismatch) = hc::check(&result_hello) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(Need::Fix(mismatch));
    }

    // Build Core from ssh child (reuse hc.rs logic manually)
    // We need to construct Core with the ssh child’s stdin/stdout
    // For now, reuse Core::connect_remote internals via helper
    let (writer, frames) = std::sync::mpsc::channel::<Vec<u8>>();
    std::thread::Builder::new().name("ssh-writer".into()).spawn(move || {
        while let Ok(frame) = frames.recv() {
            if std::io::Write::write_all(&mut stdin, &frame).is_err() { break; }
        }
    }).map_err(|e| Need::Connect(e.to_string()))?;

    let routes = Arc::new(std::sync::Mutex::new(hc::Routes::default()));
    let (lost_tx, lost) = async_channel::bounded::<()>(1);
    let core = Arc::new(Core {
        hello: result_hello,
        writer,
        routes: routes.clone(),
        next_id: std::sync::atomic::AtomicU64::new(1),
        child: std::sync::Mutex::new(child),
        lost,
    });

    // Spawn reader thread (similar to hc.rs)
    let routes_clone = routes.clone();
    std::thread::Builder::new().name("ssh-reader".into()).spawn(move || {
        let _lost_tx = lost_tx;
        while let Some((channel, kind, payload)) = hc::read_frame(&mut reader) {
            let mut r = routes_clone.lock().unwrap();
            if channel == 0 {
                let Ok(msg) = serde_json::from_slice::<serde_json::Value>(&payload) else { continue };
                let Some(id) = msg.get("id").and_then(|v| v.as_u64()) else { continue };
                if let Some(tx) = r.replies.remove(&id) {
                    let _ = tx.send(match msg.get("error") {
                        Some(e) => Err(e.clone()),
                        None => Ok(msg.get("result").cloned().unwrap_or(serde_json::Value::Null)),
                    });
                }
                continue;
            }
            let item = match kind {
                hc::DATA => hc::Stream::Data(payload),
                hc::SIZE_CONTROL if let [c0, c1, r0, r1, flags] = payload.as_slice() => hc::Stream::SizeControl {
                    cols: u16::from_le_bytes([*c0, *c1]),
                    rows: u16::from_le_bytes([*r0, *r1]),
                    leads: flags & 1 != 0,
                },
                hc::CLOSE => hc::Stream::Closed(serde_json::from_slice(&payload).unwrap_or(serde_json::Value::Null)),
                _ => continue,
            };
            let closing = matches!(item, hc::Stream::Closed(_));
            match r.streams.get(&channel) {
                Some(tx) => { let _ = tx.try_send(item); },
                None => { r.early.entry(channel).or_default().push(item); },
            }
            if closing {
                r.automatic_input.remove(&channel);
                r.streams.remove(&channel);
            }
        }
        let mut r = routes_clone.lock().unwrap();
        r.closed = true;
        r.automatic_input.clear();
        for (_, tx) in r.streams.drain() { let _ = tx.try_send(hc::Stream::Lost); }
        for (_, tx) in r.replies.drain() { let _ = tx.send(Err(serde_json::json!({"message": "lost the core"}))); }
    }).map_err(|e| Need::Connect(e.to_string()))?;

    Ok(core)
}

pub(crate) fn which_program(name: &str) -> Option<PathBuf> {
    let exe = format!("{name}.exe");
    for dir in std::env::var_os("PATH").into_iter().flat_map(|p| std::env::split_paths(&p).collect::<Vec<_>>()) {
        let candidate = dir.join(name);
        if candidate.is_file() { return Some(candidate); }
        let candidate_exe = dir.join(&exe);
        if candidate_exe.is_file() { return Some(candidate_exe); }
    }
    None
}

fn read_hello(stdin: &mut impl std::io::Write, stdout: &mut impl std::io::BufRead) -> Result<serde_json::Value> {
    stdin.write_all(b"{\"jsonrpc\":\"2.0\",\"id\":0,\"method\":\"hello\",\"params\":{\"framed\":true}}\n")?;
    let mut line = String::new();
    stdout.read_line(&mut line)?;
    serde_json::from_str(&line).context("bad hello reply from core")
}

struct CommandOutput {
    success: bool,
    stdout: String,
    stderr: String,
}

fn drain_pipe(mut pipe: impl std::io::Read + Send + 'static) -> std::sync::mpsc::Receiver<String> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        use std::io::Read as _;
        let mut buf = Vec::new();
        let _ = pipe.by_ref().take(1024 * 1024).read_to_end(&mut buf);
        let _ = std::io::copy(&mut pipe, &mut std::io::sink());
        let _ = tx.send(String::from_utf8_lossy(&buf).into_owned());
    });
    rx
}

fn recv_pipe_within(rx: Option<std::sync::mpsc::Receiver<String>>, deadline: std::time::Instant, timeout: Duration, label: &str) -> Result<String, String> {
    let Some(rx) = rx else { return Ok(String::new()) };
    let remaining = deadline.saturating_duration_since(std::time::Instant::now());
    match rx.recv_timeout(remaining) {
        Ok(text) => Ok(text),
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            Err(format!("{label} timed out after {:.1}s", timeout.as_secs_f64()))
        }
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => Ok(String::new()),
    }
}

fn run_command_with_timeout(mut cmd: Command, timeout: Duration, label: &str) -> Result<CommandOutput, String> {
    let mut child = cmd.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            "not_found".to_owned()
        } else {
            format!("cannot run {label}: {e}")
        }
    })?;
    let stdout = child.stdout.take().map(drain_pipe);
    let stderr = child.stderr.take().map(drain_pipe);
    let deadline = std::time::Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if std::time::Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{label} timed out after {:.1}s", timeout.as_secs_f64()));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{label} failed: {e}"));
            }
        }
    };
    let stdout = recv_pipe_within(stdout, deadline, timeout, label)?;
    let stderr = recv_pipe_within(stderr, deadline, timeout, label)?;
    Ok(CommandOutput {
        success: status.success(),
        stdout,
        stderr,
    })
}

pub fn test_connection(entry: &RemoteEntry) -> Result<String, String> {
    test_connection_with_timeout(entry, DEFAULT_TEST_TIMEOUT)
}

pub fn test_connection_with_timeout(entry: &RemoteEntry, timeout: Duration) -> Result<String, String> {
    let mut cmd = remote_command(entry, &["--version".to_owned()])?;
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let label = match entry {
        RemoteEntry::Ssh { .. } => "ssh",
        RemoteEntry::Docker { .. } => "docker",
    };
    let out = run_command_with_timeout(cmd, timeout, label)
        .map_err(|e| if e == "not_found" { missing_program_message(entry).to_owned() } else { e })?;
    if !out.success {
        let err = out.stderr.trim().to_owned();
        if err.is_empty() {
            return Err(format!("{label} probe failed"));
        }
        if entry.is_docker() && is_docker_hc_missing_stderr(&err) {
            return Err(format!("hc not found in container: {err}"));
        }
        return Err(err);
    }
    let text = out.stdout.trim().to_owned();
    if text.starts_with("hc ") {
        Ok(text)
    } else {
        Err(format!("unexpected response: {text}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::RemoteEntry;

    fn entry(host: &str, user: &str, key: &str) -> RemoteEntry {
        RemoteEntry::Ssh { name: "test".into(), host: host.into(), port: 22, user: user.into(), key: key.into() }
    }

    fn docker_entry(container: &str, user: Option<&str>) -> RemoteEntry {
        RemoteEntry::Docker {
            name: "dock".into(),
            container: container.into(),
            user: user.map(str::to_owned),
        }
    }

    #[test]
    fn ssh_args_rejects_dash_prefix() {
        assert!(ssh_args(&entry("-bad", "user", "/tmp/key")).is_err());
        assert!(ssh_args(&entry("host", "-bad", "/tmp/key")).is_err());
        assert!(ssh_args(&entry("host", "user", "")).is_err());
        assert!(ssh_args(&docker_entry("dev", None)).is_err());
    }

    #[test]
    fn ssh_args_includes_required_flags() {
        // Create temp key file for test
        let dir = std::env::temp_dir().join(format!("herdr-ssh-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let key = dir.join("id_test");
        std::fs::write(&key, "fake").unwrap();
        let e = RemoteEntry::Ssh { name: "prod".into(), host: "example.com".into(), port: 2222, user: "alice".into(), key: key.to_string_lossy().into_owned() };
        let args = ssh_args(&e).unwrap();
        let args_str: Vec<String> = args.iter().map(|a| a.to_string_lossy().into_owned()).collect();
        assert!(args_str.contains(&"-i".to_owned()));
        assert!(args_str.contains(&"2222".to_owned()));
        assert!(args_str.contains(&"BatchMode=yes".to_owned()));
        assert!(args_str.contains(&"StrictHostKeyChecking=accept-new".to_owned()));
        assert!(args_str.contains(&"--".to_owned()));
        assert!(args_str.last().unwrap().ends_with("alice@example.com"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn docker_args_and_command_pass_direct_argv_without_tty_or_shell() {
        let without_user = docker_entry("dev-box", None);
        assert_eq!(
            docker_args(&without_user, &[]).unwrap(),
            vec![OsString::from("exec"), "-i".into(), "dev-box".into(), "hc".into(), "connect".into()]
        );

        let with_user = docker_entry("dev-box", Some("1000:1000"));
        assert_eq!(
            docker_args(&with_user, &["--version".into()]).unwrap(),
            vec![OsString::from("exec"), "-i".into(), "-u".into(), "1000:1000".into(), "dev-box".into(), "hc".into(), "--version".into()]
        );

        let special_args = vec![
            "run".into(),
            "--".into(),
            "sh".into(),
            "-c".into(),
            "echo 'hello world' && $HOME; `id`".into(),
        ];
        let cmd = docker_remote_command(&with_user, &special_args).unwrap();
        assert_eq!(cmd.get_program(), "docker");
        let argv: Vec<String> = cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(
            argv,
            vec![
                "exec",
                "-i",
                "-u",
                "1000:1000",
                "dev-box",
                "hc",
                "run",
                "--",
                "sh",
                "-c",
                "echo 'hello world' && $HOME; `id`",
            ]
        );
        assert!(!argv.contains(&"-t".to_owned()));

        // remote_command routes Docker without shell wrapper
        let routed = remote_command(&without_user, &["update".into(), "--json".into()]).unwrap();
        assert_eq!(routed.get_program(), "docker");
        let routed_argv: Vec<String> = routed.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(routed_argv, vec!["exec", "-i", "dev-box", "hc", "update", "--json"]);
    }

    #[test]
    fn docker_validation_rejects_bad_targets_before_spawning() {
        assert!(docker_args(&docker_entry("-bad", None), &[]).is_err());
        assert!(docker_args(&docker_entry("bad container", None), &[]).is_err());
        assert!(docker_args(&docker_entry("dev", Some("   ")), &[]).is_err());
        assert!(docker_args(&docker_entry("dev", Some("-root")), &[]).is_err());
        assert!(docker_args(&docker_entry("dev", Some("a:b:c")), &[]).is_err());
        assert!(test_connection(&docker_entry("bad;rm", None)).is_err());
    }

    #[test]
    fn docker_ps_command_runs_host_docker_directly_without_wsl() {
        let cmd = docker_ps_command();
        assert_eq!(cmd.get_program(), "docker");
        let argv: Vec<String> = cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(argv, vec!["ps", "--format", "{{json .}}"]);
    }

    #[test]
    fn parse_docker_ps_ndjson_handles_primary_names_and_empty_lines() {
        let ndjson = r#"
{"ID":"abc123def456","Names":"/dev-box,alias1","Image":"ubuntu:24.04","Status":"Up 2 hours"}

{"ID":"fedcba654321","Names":"agent-env","Image":"ghcr.io/herdr/dev:latest","Status":"Up 5 minutes"}
"#;
        let parsed = parse_docker_ps_ndjson(ndjson).unwrap();
        assert_eq!(parsed, vec![
            DockerContainer {
                id: "abc123def456".into(),
                name: "dev-box".into(),
                image: "ubuntu:24.04".into(),
                status: "Up 2 hours".into(),
            },
            DockerContainer {
                id: "fedcba654321".into(),
                name: "agent-env".into(),
                image: "ghcr.io/herdr/dev:latest".into(),
                status: "Up 5 minutes".into(),
            },
        ]);
        assert!(parse_docker_ps_ndjson("   \n\n").unwrap().is_empty());
        assert!(parse_docker_ps_ndjson("{not-json}").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn run_command_with_timeout_kills_and_reaps_hung_probe() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "sleep 30"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let start = std::time::Instant::now();
        let err = run_command_with_timeout(cmd, Duration::from_millis(80), "docker").err().unwrap();
        assert!(err.contains("timed out"), "unexpected error: {err}");
        assert!(start.elapsed() < Duration::from_secs(2), "timeout took too long: {:?}", start.elapsed());
    }

    #[cfg(unix)]
    #[test]
    fn run_command_with_timeout_bounds_descendant_holding_pipes() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "sleep 2 &"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let start = std::time::Instant::now();
        let err = run_command_with_timeout(cmd, Duration::from_millis(80), "docker").err().unwrap();
        assert!(err.contains("timed out"), "unexpected error: {err}");
        assert!(start.elapsed() < Duration::from_millis(1000), "pipe collection did not respect deadline: {:?}", start.elapsed());
    }

    #[test]
    fn quote_remote_arg_handles_special_chars() {
        assert_eq!(quote_remote_arg("simple"), "simple");
        assert_eq!(quote_remote_arg("a b"), "'a b'");
        assert_eq!(quote_remote_arg("a'b"), "'a'\\''b'");
        assert_eq!(quote_remote_arg("a; rm -rf"), "'a; rm -rf'");
        assert_eq!(quote_remote_arg(""), "''");
    }

    #[test]
    fn quote_survives_fake_shell() {
        let cases = vec!["hello world", "a'b\"c", "x; echo pwned", "$HOME", "`id`", "a&b| c"];
        for input in cases {
            let quoted = quote_remote_arg(input);
            // Simulate sh -c 'printf %s <quoted>'
            let out = std::process::Command::new("sh").args(["-c", &format!("printf '%s' {}", quoted)]).output().unwrap();
            assert_eq!(String::from_utf8_lossy(&out.stdout), input, "failed for {input:?} quoted as {quoted:?}");
        }
    }

    #[test]
    fn tilde_expansion() {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/home/test".into());
        assert_eq!(expand_tilde("~/key"), format!("{home}/key"));
        assert_eq!(expand_tilde("/absolute"), "/absolute");
    }
}
