//! One framed connection to herdr-core through `hc connect`: JSON-RPC on
//! channel 0, terminal byte streams on their own channels.

use anyhow::{Context as _, Result, anyhow, bail};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const HEADER: usize = 9;
const WSL_HELLO_TIMEOUT: Duration = Duration::from_secs(45);
pub const DATA: u8 = 0;
pub const CREDIT: u8 = 1;
pub const CLOSE: u8 = 2;
pub const RESIZE: u8 = 3;
pub const FOCUS: u8 = 4;
pub const FACTS: u8 = 5;
pub const AUTOMATIC_INPUT: u8 = 6;
const SIZE_CONTROL: u8 = 7;

pub enum Stream {
    Data(Vec<u8>),
    SizeControl { cols: u16, rows: u16, leads: bool },
    /// The core ended the stream; the payload says why (e.g. the program exited).
    Closed(Value),
    /// The connection to the core dropped. The program is most likely still
    /// running (cores restart and their programs survive), so reattach later.
    Lost,
}

/// Waits for `timer`, or until `events` brings a doc event, whichever is
/// first; every item it takes goes to `taken` for the caller to process.
/// Returns whether the timer fired. A doc event split across two reads is
/// only noticed on the timer, as before.
pub async fn wait_for_doc(timer: impl std::future::Future<Output = ()>, events: async_channel::Receiver<Stream>, taken: &mut Vec<Stream>) -> bool {
    use std::task::Poll;
    const DOC: &[u8] = br#""type":"doc""#;
    let is_doc = |item: &Stream| matches!(item, Stream::Data(bytes) if bytes.windows(DOC.len()).any(|w| w == DOC));
    let mut timer = std::pin::pin!(timer);
    // None once the stream ended: the caller sees that on its next round.
    let mut next = Some(Box::pin(events.recv()));
    std::future::poll_fn(|cx| {
        if timer.as_mut().poll(cx).is_ready() {
            return Poll::Ready(true);
        }
        while let Some(recv) = next.as_mut() {
            match recv.as_mut().poll(cx) {
                Poll::Ready(Ok(item)) => {
                    let doc = is_doc(&item);
                    taken.push(item);
                    next = Some(Box::pin(events.recv()));
                    if doc {
                        return Poll::Ready(false);
                    }
                }
                Poll::Ready(Err(_)) => next = None,
                Poll::Pending => break,
            }
        }
        Poll::Pending
    })
    .await
}

// Keep inferred times separate from the core's raw status_ms exposed by terminals().
pub const AGENT_SINCE: &str = "agent_since";

pub fn status_word(report: &Value) -> &Value {
    report.get("state").unwrap_or(if report.is_string() { report } else { &Value::Null })
}

pub fn agent_since(record: &Value) -> Option<u64> {
    record[AGENT_SINCE].as_u64().or_else(|| record["status_ms"].as_u64()).filter(|&ms| ms > 0)
}

/// Event streams are lines; DATA frame boundaries can fall anywhere in a line.
#[derive(Default)]
pub struct EventLines {
    pending: Vec<u8>,
    /// The last event applied: older ones were in the snapshot.
    seq: u64,
    /// Every terminal the stream describes, in its order (schema/README.md, Events).
    terminals: Vec<Value>,
    /// Each terminal's highest `herdr.seen` among the label changes since the
    /// last `take_seen`: `terminals` keeps only the last, which may hide a
    /// write of ours under a later, lower one (docs/labels.md).
    seen: HashMap<String, u64>,
    /// A fresh snapshot replaced the terminals since the last `take_seen`.
    resynced: bool,
}

/// What a push changed.
#[derive(Default)]
pub struct Pushed {
    /// A layout document changed, or events were missed: read them again.
    pub docs: bool,
    pub terminals: bool,
}

impl EventLines {
    /// From `events.subscribe`'s reply: its `seq` and `terminals`.
    pub fn new(snapshot: &Value) -> Self {
        let terminals = snapshot["terminals"].as_array().cloned().unwrap_or_default();
        EventLines { seq: snapshot["seq"].as_u64().unwrap_or(0), terminals, resynced: true, ..Default::default() }
    }

    /// The `herdr.seen` values that went by, and whether a snapshot replaced everything.
    pub fn take_seen(&mut self) -> (HashMap<String, u64>, bool) {
        (std::mem::take(&mut self.seen), std::mem::take(&mut self.resynced))
    }

    fn note_seen(&mut self, address: &Value, labels: &Value) {
        let (Some(address), Some(seen)) = (address.as_str(), labels["herdr.seen"].as_str().and_then(|s| s.parse::<u64>().ok())) else { return };
        let high = self.seen.entry(address.to_owned()).or_default();
        *high = (*high).max(seen);
    }

    /// The live terminals, as `terminal.list` puts them.
    pub fn live(&self) -> Value {
        let live: Vec<&Value> = self.terminals.iter().filter(|t| t["state"] == "live").collect();
        json!({ "terminals": live })
    }

    /// Parent references from cores may still use host names. All app
    /// consumers need the same addresses as the terminal records themselves.
    pub fn live_for(&self, hello: &Value, machines: &Value) -> Value {
        let mut live = self.live();
        for terminal in live["terminals"].as_array_mut().into_iter().flatten() {
            let Some(parent) = terminal["parent"].as_str() else { continue };
            let Some((prefix, id)) = parent.split_once('/') else { continue };
            let local = [hello["core"]["id"].as_str(), hello["core"]["name"].as_str()].contains(&Some(prefix));
            if local {
                terminal["parent"] = id.into();
                continue;
            }
            let known = machines["machines"].as_array().into_iter().flatten();
            // Preserve normalized names before considering a core's host name.
            let machine = known.clone().find(|m| m["name"] == prefix || m["id"] == prefix)
                .or_else(|| {
                    let mut hosts = known.filter(|m| m["host"] == prefix);
                    match (hosts.next(), hosts.next()) {
                        (Some(machine), None) => Some(machine),
                        _ => None,
                    }
                });
            let Some(name) = machine.and_then(|m| m["name"].as_str()) else { continue };
            terminal["parent"] = format!("{name}/{id}").into();
        }
        live
    }

    pub fn push(&mut self, bytes: &[u8]) -> Pushed {
        self.pending.extend_from_slice(bytes);
        let mut consumed = 0;
        let mut pushed = Pushed::default();
        let lines: Vec<Value> = self
            .pending
            .iter()
            .enumerate()
            .filter(|(_, b)| **b == b'\n')
            .map(|(i, _)| {
                let line = serde_json::from_slice::<Value>(&self.pending[consumed..i]).unwrap_or_default();
                consumed = i + 1;
                line
            })
            .collect();
        self.pending.drain(..consumed);
        for line in lines {
            let p = &line["params"];
            match line["method"].as_str() {
                Some("missed") => {
                    self.terminals = p["terminals"].as_array().cloned().unwrap_or_default();
                    self.seq = p["seq"].as_u64().unwrap_or(self.seq);
                    self.resynced = true;
                    pushed.docs = true;
                    pushed.terminals = true;
                }
                Some("event") if p["seq"].as_u64().is_none_or(|s| s > self.seq) => {
                    self.seq = p["seq"].as_u64().unwrap_or(self.seq);
                    if p["type"] == "doc" {
                        pushed.docs = true;
                    } else {
                        pushed.terminals |= self.apply(p);
                    }
                }
                _ => {}
            }
        }
        pushed
    }

    /// One event's change to the terminal it names (schema/README.md, Events).
    fn apply(&mut self, p: &Value) -> bool {
        let (kind, address, data) = (p["type"].as_str().unwrap_or_default(), &p["terminal"], &p["data"]);
        if matches!(kind, "created" | "restarted" | "labels") {
            self.note_seen(address, &data["labels"]);
        }
        let at = self.terminals.iter().position(|t| &t["address"] == address);
        let whole = match kind {
            "created" | "restarted" => Some(data),
            "labels" => data.get("record"),
            _ => None,
        };
        if let Some(record) = whole {
            match at {
                Some(i) => {
                    let prev = &self.terminals[i];
                    let mut record = record.clone();
                    if kind == "labels"
                        && status_word(&prev["status"]) == status_word(&record["status"])
                        && let Some(since) = agent_since(prev)
                    {
                        record[AGENT_SINCE] = since.into();
                    }
                    self.terminals[i] = record;
                }
                None => self.terminals.push(record.clone()),
            }
            return true;
        }
        let Some(i) = at else { return false };
        if kind == "removed" {
            self.terminals.remove(i);
            return true;
        }
        let t = &mut self.terminals[i];
        let mut set = |keys: &[&str]| keys.iter().for_each(|k| t[*k] = data[*k].clone());
        match kind {
            "finished" | "lost" => {
                set(&["reason", "exit_code", "signal", "finished_ms"]);
                t["state"] = if kind == "lost" { "live" } else { "finished" }.into();
                if kind == "lost" {
                    t["pid"] = Value::Null;
                }
                t.as_object_mut().map(|r| r.remove("foreground"));
            }
            "status" => {
                let changed = status_word(&t["status"]) != status_word(&data["status"]);
                if let Some(ms) = data["status_ms"].as_u64().filter(|&ms| ms > 0) {
                    t[AGENT_SINCE] = ms.into();
                } else if changed {
                    t[AGENT_SINCE] = crate::model::now_ms().into();
                }
                for key in ["status", "records", "reported"] { t[key] = data[key].clone(); }
            }
            "turn" => set(&["turn"]),
            "title" => set(&["title"]),
            "labels" => set(&["labels"]),
            "keep" => set(&["keep"]),
            "size" => set(&["cols", "rows"]),
            "foreground" => t["foreground"] = data.clone(),
            _ => return false,
        }
        true
    }
}

#[derive(Default)]
struct Routes {
    closed: bool,
    automatic_input: HashSet<u32>,
    replies: HashMap<u64, mpsc::Sender<Result<Value, Value>>>,
    streams: HashMap<u32, async_channel::Sender<Stream>>,
    /// Frames for a channel whose attach reply hasn't been handled yet.
    early: HashMap<u32, Vec<Stream>>,
}

/// The supported core API generation; a generation change requires a matching app update.
pub const GENERATION: u64 = 1;
/// What the app calls on the core: a core without one of them can't run it.
pub const USES: &[&str] = &["terminal.run", "terminal.list", "terminal.kill", "terminal.label", "terminal.attach", "terminal.keep", "doc.get", "doc.set", "events.subscribe"];

#[derive(Debug)]
pub struct RpcError(pub Value);

impl RpcError {
    pub fn kind(&self) -> Option<&str> { self.0.pointer("/data/kind").and_then(Value::as_str) }
}
impl std::fmt::Display for RpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0.get("message").and_then(Value::as_str).unwrap_or("core call failed"))?;
        if let Some(hint) = self.0.pointer("/data/hint").and_then(Value::as_str) { write!(f, " ({hint})")?; }
        Ok(())
    }
}
impl std::error::Error for RpcError {}

pub fn error_kind(error: &anyhow::Error) -> Option<&str> {
    error.downcast_ref::<RpcError>().and_then(RpcError::kind)
}

/// Why a running core can't serve this app.
#[derive(Debug, Clone, PartialEq)]
pub enum Mismatch {
    /// Older than the oldest core this app works with: update the core.
    TooOld { have: String, need: String },
    /// A newer generation than this app speaks: update the app.
    Newer { generation: u64 },
    /// It lacks methods the app calls (an unusual build): update the core.
    Missing(Vec<String>),
}

/// The oldest core this app works with (distribution/core-version).
pub fn core_min() -> &'static str {
    include_str!("../distribution/core-version").trim()
}

fn semver(v: &str) -> (u64, u64, u64) {
    let mut p = v.trim().trim_start_matches("hc ").split(['.', '-']).map(|n| n.parse::<u64>().unwrap_or(0));
    (p.next().unwrap_or(0), p.next().unwrap_or(0), p.next().unwrap_or(0))
}

pub fn legacy_child_lifetime(version: &Value) -> bool {
    version.as_str().is_some_and(|v| semver(v) < (0, 1, 13))
}

/// Whether a core's hello says it can serve this app.
pub fn check(hello: &Value) -> Result<(), Mismatch> {
    let generation = hello.get("generation").and_then(Value::as_u64).unwrap_or(0);
    if generation > GENERATION {
        return Err(Mismatch::Newer { generation });
    }
    let have = hello.get("version").and_then(Value::as_str).unwrap_or("0.0.0").to_owned();
    if generation < GENERATION || semver(&have) < semver(core_min()) {
        return Err(Mismatch::TooOld { have, need: core_min().to_owned() });
    }
    let methods: Vec<&str> = hello.get("methods").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect();
    let missing: Vec<String> = USES.iter().filter(|m| !methods.contains(m)).map(|m| m.to_string()).collect();
    if missing.is_empty() { Ok(()) } else { Err(Mismatch::Missing(missing)) }
}

pub struct Core {
    /// What the core said when we connected (generation, version, methods).
    pub hello: Value,
    /// Frames for the writer thread: a core that stops reading never blocks the caller (the UI).
    writer: mpsc::Sender<Vec<u8>>,
    routes: Arc<Mutex<Routes>>,
    next_id: AtomicU64,
    child: Mutex<Child>,
    /// Closes when the connection to the core drops.
    lost: async_channel::Receiver<()>,
}

pub struct Attached {
    pub size_control: bool,
    pub channel: u32,
    pub stream: async_channel::Receiver<Stream>,
    pub terminal: Value,
}

fn encode(channel: u32, kind: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER + payload.len());
    out.extend_from_slice(&channel.to_le_bytes());
    out.push(kind);
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(payload);
    out
}

fn read_frame(r: &mut impl Read) -> Option<(u32, u8, Vec<u8>)> {
    let mut h = [0u8; HEADER];
    r.read_exact(&mut h).ok()?;
    let channel = u32::from_le_bytes(h[0..4].try_into().unwrap());
    let len = u32::from_le_bytes(h[5..9].try_into().unwrap()) as usize;
    let mut payload = vec![0; len];
    r.read_exact(&mut payload).ok()?;
    Some((channel, h[4], payload))
}

#[derive(Debug)]
pub struct ConnectError(pub String);

impl std::fmt::Display for ConnectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for ConnectError {}

fn connect_error(stderr: &str) -> Option<ConnectError> {
    let reply: Value = serde_json::from_str(stderr.trim()).ok()?;
    let error = reply.get("error")?;
    let message = error.get("message")?.as_str()?;
    Some(ConnectError(match error.get("hint").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        Some(hint) => format!("{message}\n\n{hint}"),
        None => message.to_owned(),
    }))
}

fn read_hello(stdin: &mut impl Write, stdout: &mut impl BufRead) -> Result<Value> {
    stdin.write_all(b"{\"jsonrpc\":\"2.0\",\"id\":0,\"method\":\"hello\",\"params\":{\"framed\":true}}\n")?;
    let mut line = String::new();
    stdout.read_line(&mut line)?;
    serde_json::from_str(&line).context("bad hello reply from core")
}

impl Core {
    /// Connects to the user's core (starting it if needed) and switches to framed mode.
    pub fn connect() -> Result<Arc<Core>> {
        let mut child = crate::core_bin::command()
            .arg("connect")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("cannot run `hc connect`: is herdr-core installed?")?;
        let mut stderr = child.stderr.take().unwrap();
        let (error_tx, errors) = mpsc::channel();
        std::thread::Builder::new().name("hc-stderr".into()).spawn(move || {
            let mut captured = Vec::new();
            let mut buffer = [0u8; 4096];
            while let Ok(n) = stderr.read(&mut buffer) {
                if n == 0 { break; }
                let _ = std::io::stderr().write_all(&buffer[..n]);
                captured.extend_from_slice(&buffer[..n.min(65536 - captured.len())]);
            }
            let _ = error_tx.send(String::from_utf8_lossy(&captured).into_owned());
        })?;
        let mut stdin = child.stdin.take().unwrap();
        let mut reader = BufReader::new(child.stdout.take().unwrap());
        let hello = if let Some(distro) = crate::wsl::active() {
            let (send, receive) = mpsc::channel();
            match std::thread::Builder::new().name("hc-wsl-hello".into()).spawn(move || {
                let result = read_hello(&mut stdin, &mut reader).map(|hello| (stdin, reader, hello));
                let _ = send.send(result);
            }) {
                Ok(_) => match receive.recv_timeout(WSL_HELLO_TIMEOUT) {
                    Ok(result) => result,
                    Err(mpsc::RecvTimeoutError::Timeout) => Err(ConnectError(format!(
                        "herdr-core in WSL ({distro}) did not respond within {} seconds. Try again once the distribution is ready.",
                        WSL_HELLO_TIMEOUT.as_secs(),
                    )).into()),
                    Err(error) => Err(error.into()),
                },
                Err(error) => Err(error.into()),
            }
        } else {
            read_hello(&mut stdin, &mut reader).map(|hello| (stdin, reader, hello))
        };
        let (mut stdin, mut reader, hello) = match hello {
            Ok(connected) => connected,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                if error.is::<ConnectError>() { return Err(error); }
                if let Some(error) = connect_error(&errors.recv_timeout(Duration::from_secs(1)).unwrap_or_default()) { return Err(error.into()); }
                return Err(error);
            }
        };
        if let Some(err) = hello.get("error") {
            bail!("core refused hello: {err}");
        }

        let (writer, frames) = mpsc::channel::<Vec<u8>>();
        std::thread::Builder::new().name("hc-writer".into()).spawn(move || {
            while let Ok(frame) = frames.recv() {
                if stdin.write_all(&frame).is_err() {
                    break;
                }
            }
        })?;

        let routes = Arc::new(Mutex::new(Routes::default()));
        let (lost_tx, lost) = async_channel::bounded::<()>(1);
        let core = Arc::new(Core {
            hello: hello.get("result").cloned().unwrap_or(Value::Null),
            writer,
            routes: routes.clone(),
            next_id: AtomicU64::new(1),
            child: Mutex::new(child),
            lost,
        });
        std::thread::Builder::new().name("hc-reader".into()).spawn(move || {
            let _lost_tx = lost_tx;
            while let Some((channel, kind, payload)) = read_frame(&mut reader) {
                let mut r = routes.lock().unwrap();
                if channel == 0 {
                    let Ok(msg) = serde_json::from_slice::<Value>(&payload) else { continue };
                    let Some(id) = msg.get("id").and_then(Value::as_u64) else { continue };
                    if let Some(tx) = r.replies.remove(&id) {
                        let _ = tx.send(match msg.get("error") {
                            Some(e) => Err(e.clone()),
                            None => Ok(msg.get("result").cloned().unwrap_or(Value::Null)),
                        });
                    }
                    continue;
                }
                let item = match kind {
                    DATA => Stream::Data(payload),
                    SIZE_CONTROL if let [c0, c1, r0, r1, flags] = payload.as_slice() => Stream::SizeControl {
                        cols: u16::from_le_bytes([*c0, *c1]),
                        rows: u16::from_le_bytes([*r0, *r1]),
                        leads: flags & 1 != 0,
                    },
                    CLOSE => Stream::Closed(serde_json::from_slice(&payload).unwrap_or(Value::Null)),
                    _ => continue,
                };
                let closing = matches!(item, Stream::Closed(_));
                match r.streams.get(&channel) {
                    Some(tx) => {
                        let _ = tx.try_send(item);
                    }
                    None => r.early.entry(channel).or_default().push(item),
                }
                if closing {
                    r.automatic_input.remove(&channel);
                    r.streams.remove(&channel);
                }
            }
            // The core went away: tell every pane, and fail calls still waiting.
            let mut r = routes.lock().unwrap();
            r.closed = true;
            r.automatic_input.clear();
            for (_, tx) in r.streams.drain() {
                let _ = tx.try_send(Stream::Lost);
            }
            for (_, tx) in r.replies.drain() {
                let _ = tx.send(Err(json!({"message": "lost the core"})));
            }
        })?;
        crate::wsl::keep_awake(true);
        Ok(core)
    }

    /// Resolves once the connection to the core is gone.
    pub async fn closed(&self) {
        let _ = self.lost.recv().await;
    }

    pub fn send(&self, channel: u32, kind: u8, payload: &[u8]) {
        let _ = self.writer.send(encode(channel, kind, payload));
    }

    pub fn call(&self, method: &str, params: Value) -> Result<Value> {
        self.call_timeout(method, params, Duration::from_secs(10))
    }

    pub fn call_timeout(&self, method: &str, params: Value, timeout: Duration) -> Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        {
            let mut routes = self.routes.lock().unwrap();
            if routes.closed { bail!("{method}: lost the core"); }
            routes.replies.insert(id, tx);
        }
        let req = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        self.send(0, DATA, req.to_string().as_bytes());
        match rx.recv_timeout(timeout) {
            Ok(Ok(v)) => Ok(v),
            Ok(Err(e)) => Err(anyhow::Error::new(RpcError(e)).context(method.to_owned())),
            Err(_) => {
                self.routes.lock().unwrap().replies.remove(&id);
                Err(anyhow!("{method}: no reply from core"))
            },
        }
    }

    /// Starts a program in a new core terminal and returns its address (`tN`).
    /// Starts a terminal, here or on another machine (`on`: its name in `hc machine ls`).
    pub fn run(&self, argv: Vec<String>, cwd: Option<String>, labels: Value, on: Option<&str>, size: Option<(u16, u16)>, display: Value) -> Result<String> {
        let env = json!({"TERM": "xterm-256color", "COLORTERM": "truecolor", "TERM_PROGRAM": "herdr"});
        let mut params = json!({"argv": argv, "cwd": cwd, "env": env, "labels": labels, "on": on, "keep": true, "display": display});
        // Released cores ignore unknown parameters, including when forwarding to another machine.
        if let Some((cols, rows)) = size {
            params["size"] = json!({"cols": cols, "rows": rows});
        }
        let r = self.call("terminal.run", params)?;
        r.get("address")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| anyhow!("terminal.run returned no address: {r}"))
    }

    /// One subscription includes local and forwarded remote events.
    /// The event stream, and its snapshot (`seq`, `terminals`) to apply it to.
    pub fn subscribe(&self) -> Result<(u32, async_channel::Receiver<Stream>, Value)> {
        let result = self.call("events.subscribe", json!({}))?;
        let channel = result["channel"].as_u64().ok_or_else(|| anyhow!("subscription returned no channel"))? as u32;
        let (tx, rx) = async_channel::unbounded();
        let mut r = self.routes.lock().unwrap();
        for item in r.early.remove(&channel).unwrap_or_default() { let _ = tx.try_send(item); }
        r.streams.insert(channel, tx);
        drop(r);
        self.credit(channel, 1024 * 1024);
        Ok((channel, rx, result))
    }

    pub fn supports_size_control(&self) -> bool {
        self.hello["features"].as_array().is_some_and(|features| features.iter().any(|f| f == "size_control"))
    }

    pub fn attach(&self, terminal: &str, cols: u16, rows: u16, display: Value, resumed: bool) -> Result<Attached> {
        let size_control = self.supports_size_control();
        let mut params = json!({"terminal": terminal, "cols": cols, "rows": rows, "history": 2000, "display": display});
        if size_control {
            params["size_control"] = true.into();
            params["resumed"] = resumed.into();
        }
        let channel_of = |result: &Value| {
            result["channel"].as_u64().map(|ch| ch as u32).ok_or_else(|| anyhow!("attach returned no channel"))
        };
        let mut result = self.call("terminal.attach", params.clone())?;
        let mut channel = channel_of(&result)?;
        if size_control && resumed && result["size_control"] != true {
            // The fallback paint may use another viewer's grid. Claim before
            // replay and keep a viewer attached while making the switch.
            params["resumed"] = false.into();
            params["size_control"] = false.into();
            let active = self.call("terminal.attach", params.clone());
            self.detach(channel);
            result = active?;
            channel = channel_of(&result)?;
        }
        let (tx, rx) = async_channel::unbounded();
        let mut r = self.routes.lock().unwrap();
        let mut closed = r.closed;
        for item in r.early.remove(&channel).unwrap_or_default() {
            closed |= matches!(item, Stream::Closed(_));
            let _ = tx.try_send(item);
        }
        if !closed {
            r.streams.insert(channel, tx);
        }
        if !closed && self.hello["features"].as_array().is_some_and(|features| features.iter().any(|f| f == "automatic_input")) && result["automatic_input"] == true {
            r.automatic_input.insert(channel);
        }
        Ok(Attached { channel, stream: rx, terminal: result["terminal"].clone(), size_control: params["size_control"] == true && result["size_control"] == true })
    }

    pub fn input(&self, channel: u32, bytes: &[u8]) {
        if !bytes.is_empty() {
            self.send(channel, DATA, bytes);
        }
    }

    /// Terminal-engine replies are not typing. Older paths require legacy DATA.
    pub fn automatic_input(&self, channel: u32, bytes: &[u8]) {
        if !bytes.is_empty() {
            let kind = if self.routes.lock().unwrap().automatic_input.contains(&channel) { AUTOMATIC_INPUT } else { DATA };
            self.send(channel, kind, bytes);
        }
    }

    pub fn credit(&self, channel: u32, n: usize) {
        self.send(channel, CREDIT, &(n as u32).to_le_bytes());
    }

    pub fn resize(&self, channel: u32, cols: u16, rows: u16) {
        let mut p = cols.to_le_bytes().to_vec();
        p.extend(rows.to_le_bytes());
        self.send(channel, RESIZE, &p);
    }

    /// This viewer's display facts changed (colors, cell size): the core
    /// answers the program's queries with them.
    pub fn facts(&self, channel: u32, display: &Value) {
        self.send(channel, FACTS, display.to_string().as_bytes());
    }

    pub fn focus(&self, channel: u32, focused: bool) {
        self.send(channel, FOCUS, &[focused as u8]);
    }

    pub fn detach(&self, channel: u32) {
        let mut routes = self.routes.lock().unwrap();
        if let Some(stream) = routes.streams.get(&channel) {
            stream.close();
        } else if !routes.closed && !routes.early.remove(&channel).is_some_and(|items| items.iter().any(|item| matches!(item, Stream::Closed(_)))) {
            // Discard frames already on the wire until CLOSE acknowledges the detach.
            let (discard, _) = async_channel::bounded(1);
            routes.streams.insert(channel, discard);
        }
        routes.automatic_input.remove(&channel);
        drop(routes);
        self.send(channel, CLOSE, &[]);
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        if let Ok(mut child) = self.child.lock() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// A core that is never there, for tests that open the window: every call
/// fails at once, and it never reports the loss (so nothing reconnects).
#[cfg(test)]
pub fn offline() -> Arc<Core> {
    test_core(true).0
}

#[cfg(test)]
fn test_core(closed: bool) -> (Arc<Core>, mpsc::Receiver<Vec<u8>>) {
    let (writer, frames) = mpsc::channel();
    let (lost_tx, lost) = async_channel::bounded(1);
    std::mem::forget(lost_tx);
    let child = std::process::Command::new(std::env::current_exe().unwrap()).arg("--help").stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    let core = Arc::new(Core {
        hello: Value::Null,
        writer,
        routes: Arc::new(Mutex::new(Routes { closed, ..Default::default() })),
        next_id: AtomicU64::new(1),
        child: Mutex::new(child),
        lost,
    });
    (core, frames)
}

#[cfg(test)]
pub fn with_test_rpc(mut rpc: impl FnMut(Value) -> Option<std::result::Result<Value, Value>> + Send + 'static) -> Arc<Core> {
    let (core, frames) = test_core(false);
    let routes = core.routes.clone();
    std::thread::spawn(move || {
        for frame in frames {
            if frame[..5] != [0, 0, 0, 0, DATA] { continue; }
            let request: Value = serde_json::from_slice(&frame[HEADER..]).unwrap();
            let id = request["id"].as_u64().unwrap();
            if let Some(result) = rpc(request)
                && let Some(reply) = routes.lock().unwrap().replies.remove(&id)
            {
                let _ = reply.send(result);
            }
        }
    });
    core
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn a_doc_event_ends_the_wait_and_other_events_do_not(cx: &mut gpui::TestAppContext) {
        use std::{cell::RefCell, rc::Rc};
        let event = |kind: &str| Stream::Data(format!("{}\n", json!({"method": "event", "params": {"seq": 1, "type": kind}})).into_bytes());
        let (tx, rx) = async_channel::unbounded();
        let done: Rc<RefCell<Option<(bool, usize)>>> = Rc::default();
        let out = done.clone();
        cx.foreground_executor().spawn(async move {
            let mut taken = Vec::new();
            let ticked = wait_for_doc(std::future::pending(), rx, &mut taken).await;
            *out.borrow_mut() = Some((ticked, taken.len()));
        }).detach();
        tx.try_send(event("status")).unwrap();
        cx.run_until_parked();
        assert_eq!(*done.borrow(), None, "a terminal event waits for the tick");
        tx.try_send(event("doc")).unwrap();
        cx.run_until_parked();
        assert_eq!(*done.borrow(), Some((false, 2)), "a doc event ends the wait, keeping what it took");
    }

    #[gpui::test]
    fn the_tick_still_ends_the_wait(cx: &mut gpui::TestAppContext) {
        let (_tx, rx) = async_channel::unbounded::<Stream>();
        let mut taken = Vec::new();
        let ticked = cx.foreground_executor().block_test(wait_for_doc(std::future::ready(()), rx, &mut taken));
        assert!(ticked);
        assert!(taken.is_empty());
    }

    #[test]
    fn startup_errors_keep_the_cores_message_and_recovery_hint() {
        let stderr = json!({"error": {
            "kind": "unavailable", "message": "the core pipe cannot be accessed",
            "hint": "stop it with hc server stop in an elevated terminal"
        }}).to_string();
        assert_eq!(connect_error(&stderr).unwrap().to_string(), "the core pipe cannot be accessed\n\nstop it with hc server stop in an elevated terminal");
        assert!(connect_error("not JSON").is_none());
    }

    #[test]
    fn the_event_stream_keeps_the_terminals_as_the_core_has_them() {
        let event = |seq: u64, kind: &str, t: &str, data: Value| {
            format!("{}\n", json!({"method": "event", "params": {"seq": seq, "type": kind, "terminal": t, "data": data}}))
        };
        let rec = |a: &str| json!({"address": a, "state": "live", "title": "", "labels": {}, "status": null});
        let mut lines = EventLines::new(&json!({"seq": 5, "terminals": [rec("t1")]}));
        let addresses = |l: &EventLines| l.live()["terminals"].as_array().unwrap().iter().map(|t| t["address"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
        assert_eq!(addresses(&lines), ["t1"]);
        assert!(!lines.push(event(5, "title", "t1", json!({"title": "old"})).as_bytes()).terminals, "not newer than the snapshot");
        let got = lines.push(format!("{}{}", event(6, "created", "t2", rec("t2")), event(7, "title", "t1", json!({"title": "hi"}))).as_bytes());
        assert!(got.terminals && !got.docs);
        assert_eq!(addresses(&lines), ["t1", "t2"]);
        assert_eq!(lines.live()["terminals"][0]["title"], "hi");
        lines.push(event(8, "status", "t2", json!({"status": {"state": "working"}, "records": {}, "reported": true})).as_bytes());
        lines.push(event(9, "foreground", "t2", json!({"pid": 7, "name": "vim", "argv": ["vim"], "cwd": "/src"})).as_bytes());
        assert_eq!(lines.live()["terminals"][1]["status"]["state"], "working");
        assert_eq!(lines.live()["terminals"][1]["foreground"]["cwd"], "/src");
        lines.push(event(10, "finished", "t1", json!({"reason": "exited", "exit_code": 0, "signal": null, "finished_ms": 1})).as_bytes());
        assert_eq!(addresses(&lines), ["t2"], "finished: no longer live");
        lines.push(event(11, "removed", "t2", json!({})).as_bytes());
        assert!(addresses(&lines).is_empty());
        let missed = format!("{}\n", json!({"method": "missed", "params": {"seq": 20, "terminals": [rec("t9")]}}));
        let got = lines.push(missed.as_bytes());
        assert!(got.terminals && got.docs, "missed: everything again");
        assert_eq!(addresses(&lines), ["t9"]);
        assert!(lines.push(format!("{}\n", json!({"method": "event", "params": {"seq": 21, "type": "doc"}})).as_bytes()).docs);
    }

    #[test]
    fn agent_times_follow_state_words_and_support_older_cores() {
        let mut lines = EventLines::new(&json!({"terminals": [
            {"address": "t1", "state": "live", "status": {"state": "working"}, "status_ms": 123},
            {"address": "remote/t1", "state": "live", "status": {"state": "working"}}
        ]}));
        assert_eq!(agent_since(&lines.terminals[0]), Some(123));
        assert_eq!(agent_since(&lines.terminals[1]), None);

        let status = |lines: &mut EventLines, address: &str, data: Value| {
            assert!(lines.apply(&json!({"terminal": address, "type": "status", "data": data})));
        };
        status(&mut lines, "t1", json!({"status": {"state": "working", "app": "pi"}}));
        assert_eq!(agent_since(&lines.terminals[0]), Some(123));
        status(&mut lines, "t1", json!({"status": {"state": "idle"}, "status_ms": 456}));
        assert_eq!(agent_since(&lines.terminals[0]), Some(456));
        status(&mut lines, "remote/t1", json!({"status": {"state": "blocked"}}));
        let observed = agent_since(&lines.terminals[1]).unwrap();
        assert!(observed > 0);
        assert!(lines.apply(&json!({"terminal": "remote/t1", "type": "labels", "data": {
            "record": {"address": "remote/t1", "state": "live", "status": {"state": "blocked"}, "labels": {"herdr.seen": "1"}}
        }})));
        assert_eq!(agent_since(&lines.terminals[1]), Some(observed));
        assert!(lines.apply(&json!({"terminal": "t1", "type": "labels", "data": {
            "record": {"address": "t1", "state": "live", "status": {"state": "idle"}, "status_ms": 455, "labels": {"herdr.seen": "1"}}
        }})));
        assert_eq!(agent_since(&lines.terminals[0]), Some(456));
    }

    #[test]
    fn a_seen_write_stays_known_under_a_later_lower_one() {
        let labels = |seq: u64, seen: &str| {
            format!("{}\n", json!({"method": "event", "params": {"seq": seq, "type": "labels", "terminal": "t1", "data": {"labels": {"herdr.seen": seen}}}}))
        };
        let mut lines = EventLines::new(&json!({"seq": 1, "terminals": [{"address": "t1", "state": "live", "labels": {}}]}));
        assert_eq!(lines.take_seen(), (HashMap::new(), true), "a snapshot: can't tell");
        // Ours (5), then another client's mark unread (4), in one drain.
        lines.push(format!("{}{}", labels(2, "5"), labels(3, "4")).as_bytes());
        assert_eq!(lines.live()["terminals"][0]["labels"]["herdr.seen"], "4");
        assert_eq!(lines.take_seen(), (HashMap::from([("t1".to_owned(), 5)]), false));
        assert_eq!(lines.take_seen(), (HashMap::new(), false));
        lines.push(format!("{}\n", json!({"method": "missed", "params": {"seq": 9, "terminals": []}})).as_bytes());
        assert!(lines.take_seen().1, "missed: can't tell");
    }

    #[test]
    fn parent_addresses_match_the_viewing_cores_terminal_addresses() {
        let lines = EventLines::new(&json!({"terminals": [
            {"address": "beta/t2", "state": "live", "parent": "host-local/t1"},
            {"address": "beta/t3", "state": "live", "parent": "host-alpha/t4"},
            {"address": "beta/t6", "state": "live", "parent": "t7"},
            {"address": "t10", "state": "live", "parent": "alpha-id/t4"},
            {"address": "t11", "state": "live", "parent": "local-id/t1"},
            {"address": "t12", "state": "live", "parent": "alpha/t4"},
            {"address": "t13", "state": "live", "parent": "unknown/t1"},
            {"address": "t14", "state": "live", "parent": null},
            {"address": "t15", "state": "live", "parent": "shared-host/t4"},
            {"address": "t16", "state": "live", "parent": "beta/t4"}
        ]}));
        let hello = json!({"core": {"id": "local-id", "name": "host-local"}});
        let machines = json!({"machines": [
            {"name": "alpha", "id": "alpha-id", "host": "host-alpha"},
            {"name": "beta", "id": "beta-id", "host": "host-beta"},
            {"name": "gamma", "id": "gamma-id", "host": "shared-host"},
            {"name": "delta", "id": "delta-id", "host": "shared-host"},
            {"name": "epsilon", "id": "epsilon-id", "host": "beta"}
        ]});
        let parents = |machines: &Value| lines.live_for(&hello, machines)["terminals"].as_array().unwrap()
            .iter().map(|t| t["parent"].clone()).collect::<Vec<_>>();
        assert_eq!(parents(&machines), vec![
            json!("t1"), json!("alpha/t4"), json!("t7"), json!("alpha/t4"),
            json!("t1"), json!("alpha/t4"), json!("unknown/t1"), Value::Null,
            json!("shared-host/t4"), json!("beta/t4"),
        ]);
    }

    #[test]
    fn document_and_missed_events_survive_arbitrary_frame_boundaries() {
        for line in [b"{\"method\":\"event\",\"params\":{\"type\":\"doc\"}}\n".as_slice(), b"{\"method\":\"missed\",\"params\":{\"terminals\":[]}}\n".as_slice()] {
            for at in 1..line.len() {
                let mut lines = EventLines::default();
                assert!(!lines.push(&line[..at]).docs);
                assert!(lines.push(&line[at..]).docs);
                assert!(lines.pending.is_empty());
            }
            let mut lines = EventLines::default();
            let mut refresh = false;
            for chunk in line.chunks(3) { refresh |= lines.push(chunk).docs; }
            assert!(refresh);
        }
        let mut old = EventLines::default();
        old.push(b"{\"method\":\"mis");
        let mut replacement = EventLines::default();
        assert!(replacement.push(b"{\"method\":\"missed\"}\n").docs);
    }

    #[test]
    fn calls_after_disconnect_fail_without_waiting_for_a_reply() {
        let (writer, _frames) = mpsc::channel();
        let (_lost_tx, lost) = async_channel::bounded(1);
        let child = std::process::Command::new(std::env::current_exe().unwrap()).arg("--help").stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        let core = Core {
            hello: Value::Null,
            writer,
            routes: Arc::new(Mutex::new(Routes { closed: true, ..Default::default() })),
            next_id: AtomicU64::new(1),
            child: Mutex::new(child),
            lost,
        };
        let start = std::time::Instant::now();
        assert!(core.call("doc.get", json!({"name":"herdr-app"})).unwrap_err().to_string().contains("lost the core"));
        assert!(start.elapsed() < Duration::from_secs(1));
        assert!(core.routes.lock().unwrap().replies.is_empty());
    }

    #[test]
    fn run_sends_initial_size_and_display_together() {
        let (writer, frames) = mpsc::channel();
        let (_lost_tx, lost) = async_channel::bounded(1);
        let child = std::process::Command::new(std::env::current_exe().unwrap()).arg("--help").stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        let core = Core {
            hello: Value::Null, writer, routes: Arc::new(Mutex::new(Routes::default())),
            next_id: AtomicU64::new(1), child: Mutex::new(child), lost,
        };
        let routes = core.routes.clone();
        let display = json!({"fg": "#25272c", "bg": "#ffffff", "cursor": "#25272c", "cell": [9, 18]});
        let expected = display.clone();
        let peer = std::thread::spawn(move || {
            let frame = frames.recv().unwrap();
            let request: Value = serde_json::from_slice(&frame[HEADER..]).unwrap();
            assert_eq!(request["method"], "terminal.run");
            assert_eq!(request["params"]["size"], json!({"cols": 80, "rows": 24}));
            assert_eq!(request["params"]["display"], expected);
            routes.lock().unwrap().replies.remove(&request["id"].as_u64().unwrap()).unwrap()
                .send(Ok(json!({"address": "t1"}))).unwrap();
        });
        assert_eq!(core.run(vec![], None, json!({}), None, Some((80, 24)), display).unwrap(), "t1");
        peer.join().unwrap();
    }

    #[test]
    fn an_older_relay_path_gets_an_active_attach_before_its_paint_is_drawn() {
        let (writer, frames) = mpsc::channel();
        let (_lost_tx, lost) = async_channel::bounded(1);
        let child = std::process::Command::new(std::env::current_exe().unwrap()).arg("--help").stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        let routes = Arc::new(Mutex::new(Routes::default()));
        let core = Core {
            hello: json!({"features": ["size_control"]}), writer, routes: routes.clone(),
            next_id: AtomicU64::new(1), child: Mutex::new(child), lost,
        };
        let peer = std::thread::spawn(move || {
            let request = || {
                let frame = frames.recv_timeout(Duration::from_secs(1)).unwrap();
                serde_json::from_slice::<Value>(&frame[HEADER..]).unwrap()
            };
            let first = request();
            assert_eq!(first["params"]["resumed"], true);
            assert_eq!(first["params"]["size_control"], true);
            let reply = |request: Value, channel, paint: &[u8]| {
                let mut routes = routes.lock().unwrap();
                routes.early.insert(channel, vec![Stream::Data(paint.to_vec())]);
                routes.replies.remove(&request["id"].as_u64().unwrap()).unwrap()
                    .send(Ok(json!({"channel": channel, "size_control": false}))).unwrap();
            };
            reply(first, 7, b"wrong grid");
            let second = request();
            assert_eq!(second["params"]["resumed"], false);
            assert_eq!(second["params"]["size_control"], false);
            assert_eq!(second["params"]["cols"], 120);
            assert_eq!(second["params"]["rows"], 40);
            reply(second, 8, b"fitted grid");
            assert_eq!(frames.recv_timeout(Duration::from_secs(1)).unwrap(), encode(7, CLOSE, &[]));
        });
        let attached = core.attach("older/t1", 120, 40, json!({}), true).unwrap();
        assert!(!attached.size_control);
        assert_eq!(attached.channel, 8);
        assert!(matches!(attached.stream.try_recv(), Ok(Stream::Data(bytes)) if bytes == b"fitted grid"));
        peer.join().unwrap();
    }

    #[test]
    fn replies_are_tagged_only_on_capable_attach_channels() {
        let (writer, frames) = mpsc::channel();
        let (_lost_tx, lost) = async_channel::bounded(1);
        let child = std::process::Command::new(std::env::current_exe().unwrap()).arg("--help").stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        let core = Core {
            hello: Value::Null, writer, routes: Arc::new(Mutex::new(Routes::default())),
            next_id: AtomicU64::new(1), child: Mutex::new(child), lost,
        };
        core.routes.lock().unwrap().automatic_input.insert(7);
        core.automatic_input(7, b"\x1b");
        core.automatic_input(7, b"[48;24;80t");
        core.input(7, b"x");
        core.automatic_input(8, b"old core reply");
        core.automatic_input(7, b"");
        let sent: Vec<_> = frames.try_iter().map(|frame| (frame[4], frame[HEADER..].to_vec())).collect();
        assert_eq!(sent, vec![
            (AUTOMATIC_INPUT, b"\x1b".to_vec()),
            (AUTOMATIC_INPUT, b"[48;24;80t".to_vec()),
            (DATA, b"x".to_vec()),
            (DATA, b"old core reply".to_vec()),
        ]);
    }

    #[test]
    #[ignore = "requires an isolated HC_SESSION=test-* and a running hc on PATH"]
    fn two_app_viewers_answer_queries_without_idle_size_theft() {
        assert!(std::env::var("HC_SESSION").unwrap().starts_with("test-"));
        let root = std::path::PathBuf::from(std::env::var_os("XDG_STATE_HOME").unwrap());
        std::fs::create_dir_all(&root).unwrap();
        let core = Core::connect().unwrap();
        let program = format!(
            "stty raw -echo; cat </dev/tty > {0}/received & printf ready; for n in 0 1 2; do \
             while [ ! -e {0}/query$n ]; do sleep 0.02; done; \
             printf '\\033[?2048l\\033[?2048h\\033_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\\033\\\\'; done; wait",
            root.display()
        );
        let result = core.call("terminal.run", json!({"argv": ["sh", "-c", program]})).unwrap();
        let t = result["address"].as_str().unwrap();
        let idle = core.attach(t, 80, 24, json!({}), false).unwrap();
        let leader = core.attach(t, 100, 30, json!({}), false).unwrap();
        let capable = core.routes.lock().unwrap().automatic_input.contains(&idle.channel);
        let mut idle_vt = crate::vt::Vt::new(80, 24);
        let mut leader_vt = crate::vt::Vt::new(100, 30);
        idle_vt.resize(80, 24, 10, 20);
        leader_vt.resize(100, 30, 10, 20);
        idle_vt.set_core_size_reports(idle.size_control);
        leader_vt.set_core_size_reports(leader.size_control);
        for round in 0..3 {
            std::fs::write(root.join(format!("query{round}")), "").unwrap();
            for (name, viewer, vt, expected) in [
                ("idle", &idle, &mut idle_vt, if capable { 100 } else { 80 }),
                ("leader", &leader, &mut leader_vt, 100),
            ] {
                let deadline = std::time::Instant::now() + Duration::from_secs(5);
                let mut replies = Vec::new();
                while !replies.windows(3).any(|w| w == b";OK") {
                    assert!(std::time::Instant::now() < deadline, "query never reached {name}");
                    match viewer.stream.try_recv() {
                        Ok(Stream::Data(bytes)) => {
                            vt.write(&bytes);
                            core.credit(viewer.channel, bytes.len());
                            replies.extend(vt.take_replies());
                        }
                        Ok(Stream::SizeControl { cols, rows, .. }) => vt.resize(cols, rows, 10, 20),
                        Ok(_) => panic!("viewer disconnected"),
                        Err(_) => std::thread::sleep(Duration::from_millis(10)),
                    }
                }
                core.automatic_input(viewer.channel, &replies);
                let size = core.call("terminal.get", json!({"terminal": t})).unwrap();
                eprintln!("round {round} {name}: {}x{}, replies {:?}", size["cols"], size["rows"], String::from_utf8_lossy(&replies));
                assert_eq!(size["cols"], expected);
            }
        }
        core.automatic_input(leader.channel, b"done");
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            let received = std::fs::read(root.join("received")).unwrap_or_default();
            if received.ends_with(b"done") {
                assert_eq!(received.windows(3).filter(|w| *w == b";OK").count(), 3, "{received:?}");
                break;
            }
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        core.call("terminal.kill", json!({"terminal": t})).unwrap();
    }

    fn hello(generation: u64, version: &str, methods: &[&str]) -> Value {
        json!({ "generation": generation, "version": version, "methods": methods })
    }

    #[test]
    fn a_core_serves_the_app_by_generation_version_and_methods() {
        assert_eq!(check(&hello(1, "9.9.9", USES)), Ok(()));
        assert_eq!(check(&hello(1, "0.0.1", USES)), Err(Mismatch::TooOld { have: "0.0.1".into(), need: core_min().into() }));
        assert_eq!(check(&hello(2, "9.9.9", USES)), Err(Mismatch::Newer { generation: 2 }));
        assert_eq!(check(&hello(1, "9.9.9", &["terminal.run"])), Err(Mismatch::Missing(USES[1..].iter().map(|m| m.to_string()).collect())));
        // 0.10 is newer than 0.9 (numbers, not text).
        assert!(semver("0.10.0") > semver("0.9.3"));
    }

    #[test]
    fn cores_without_the_new_child_lifetime_default_can_still_serve_the_app() {
        for have in ["0.1.11", "0.1.12"] {
            assert_eq!(check(&hello(GENERATION, have, USES)), Ok(()));
        }
        assert!(matches!(check(&hello(GENERATION, "0.1.10", USES)), Err(Mismatch::TooOld { .. })));
    }
}
