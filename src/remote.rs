//! SSH transport for remote herdr-core.

use crate::hc::{self, Core};
use crate::settings::RemoteEntry;
use anyhow::{Context, Result};
use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

pub use crate::settings::{RemoteEntry as Entry, validate_remote_entry as validate_entry};

const HELLO_TIMEOUT: Duration = Duration::from_secs(15);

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
        ConnectedTarget::Remote(entry) => Some(entry.name.clone()),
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
    let key = expand_tilde(&entry.key);
    if !PathBuf::from(&key).exists() {
        // We still return args; connect_remote will check existence separately for better error
    }
    if !is_valid_host_or_user(&entry.host) {
        return Err(format!("host {:?} is invalid or starts with '-'", entry.host));
    }
    if !is_valid_host_or_user(&entry.user) {
        return Err(format!("user {:?} is invalid or starts with '-'", entry.user));
    }
    let mut args: Vec<OsString> = vec![
        "-i".into(), key.into(),
        "-p".into(), entry.port.to_string().into(),
        "-o".into(), "BatchMode=yes".into(),
        "-o".into(), "ConnectTimeout=10".into(),
        "-o".into(), "StrictHostKeyChecking=accept-new".into(),
        "-o".into(), "IdentitiesOnly=yes".into(),
        "-o".into(), "ServerAliveInterval=30".into(),
        "-o".into(), "ServerAliveCountMax=3".into(),
        "--".into(),
        format!("{}@{}", entry.user, entry.host).into(),
    ];
    Ok(args)
}

pub fn ssh_remote_command(entry: &RemoteEntry, args: &[String]) -> Result<Command, String> {
    let mut cmd = Command::new("ssh");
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

pub fn connect_target() -> Result<(Arc<Core>, ConnectedTarget), crate::setup::Need> {
    use crate::setup::Need;
    let choices = crate::settings::load_connection_choices().map_err(Need::Connect)?;
    // Check for malformed active_remote error first (non-string)
    if let Some(err) = &choices.active_remote_error {
        return Err(Need::Connect(format!("Active remote is invalid: {}", err.detail)));
    }
    if let Some(name) = &choices.active_remote {
        // Check if valid entry exists
        let has_valid = choices.remotes.iter().any(|r| &r.name == name);
        if !has_valid {
            if let Some(err) = choices.remote_errors.iter().find(|e| e.raw_name.as_deref() == Some(name.as_str())) {
                return Err(Need::Connect(format!("Active remote '{}' is invalid: {}", name, err.detail)));
            }
            // Not found at all
            return Err(Need::Connect(format!("Active remote '{}' not found", name)));
        }
        let entry = choices.remotes.iter().find(|r| &r.name == name).unwrap();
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

pub fn connect_remote(entry: &RemoteEntry) -> Result<Arc<Core>, crate::setup::Need> {
    use crate::setup::Need;
    // Pre-checks
    if which_ssh().is_none() {
        return Err(Need::Connect("ssh not found — install OpenSSH".into()));
    }
    let key = expand_tilde(&entry.key);
    if !PathBuf::from(&key).exists() {
        return Err(Need::Connect(format!("Key file not found: {}", entry.key)));
    }
    // Validate
    if let Err(e) = crate::settings::validate_remote_entry(entry) {
        return Err(Need::Connect(format!("Active remote '{}' is invalid: {}", entry.name, e)));
    }
    let ssh_args = ssh_args(entry).map_err(Need::Connect)?;
    let target = format!("{}@{}", entry.user, entry.host);

    let mut child = Command::new("ssh")
        .args(&ssh_args[..ssh_args.len()-1]) // all but target
        .arg(&target)
        .arg("hc")
        .arg("connect")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                Need::Connect("ssh not found — install OpenSSH".into())
            } else {
                Need::Connect(format!("Failed to spawn ssh: {e}"))
            }
        })?;

    let mut stderr = child.stderr.take().unwrap();
    let (error_tx, errors) = std::sync::mpsc::channel();
    std::thread::Builder::new().name("ssh-stderr".into()).spawn(move || {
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
        match std::thread::Builder::new().name("ssh-hello".into()).spawn(move || {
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
                // Check for specific ssh errors but always fallback to generic
                if stderr_text.contains("Permission denied") || stderr_text.contains("Host key") || stderr_text.contains("No such file") {
                    return Err(Need::Connect(stderr_text.trim().to_owned()));
                }
                // Generic fallback: include stderr
                return Err(Need::Connect(format!("{}: {}", error, stderr_text.trim())));
            }
            // Check if hello was not hello JSON (remote hc missing)
            let msg = error.to_string();
            if msg.contains("bad hello") {
                return Err(Need::Connect(format!("herdr-core not installed on {}: {}", entry.host, msg)));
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

fn which_ssh() -> Option<PathBuf> {
    // Check PATH manually since `which` crate not used
    for dir in std::env::var_os("PATH").into_iter().flat_map(|p| std::env::split_paths(&p).collect::<Vec<_>>()) {
        let candidate = dir.join("ssh");
        if candidate.is_file() { return Some(candidate); }
        let candidate_exe = dir.join("ssh.exe");
        if candidate_exe.is_file() { return Some(candidate_exe); }
    }
    None
}

fn read_hello(stdin: &mut impl std::io::Write, stdout: &mut impl std::io::BufRead) -> Result<serde_json::Value> {
    use std::io::{BufRead, Write};
    stdin.write_all(b"{\"jsonrpc\":\"2.0\",\"id\":0,\"method\":\"hello\",\"params\":{\"framed\":true}}\n")?;
    let mut line = String::new();
    stdout.read_line(&mut line)?;
    serde_json::from_str(&line).context("bad hello reply from core")
}

pub fn test_connection(entry: &RemoteEntry) -> Result<String, String> {
    let mut cmd = ssh_remote_command(entry, &["--version".to_owned()]).map_err(|e| e.to_string())?;
    let out = cmd.output().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            "ssh not found — install OpenSSH".to_owned()
        } else {
            format!("cannot run ssh: {e}")
        }
    })?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        return Err(if err.is_empty() { "ssh probe failed".into() } else { err });
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_owned();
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
        RemoteEntry { name: "test".into(), host: host.into(), port: 22, user: user.into(), key: key.into() }
    }

    #[test]
    fn ssh_args_rejects_dash_prefix() {
        assert!(ssh_args(&entry("-bad", "user", "/tmp/key")).is_err());
        assert!(ssh_args(&entry("host", "-bad", "/tmp/key")).is_err());
        assert!(ssh_args(&entry("host", "user", "")).is_err());
    }

    #[test]
    fn ssh_args_includes_required_flags() {
        // Create temp key file for test
        let dir = std::env::temp_dir().join(format!("herdr-ssh-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let key = dir.join("id_test");
        std::fs::write(&key, "fake").unwrap();
        let e = RemoteEntry { name: "prod".into(), host: "example.com".into(), port: 2222, user: "alice".into(), key: key.to_string_lossy().into_owned() };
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
