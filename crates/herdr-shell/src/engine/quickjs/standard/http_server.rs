//! Bounded-concurrency HTTP/1 listener for mod-owned requests.
//! The listener and its active connection tasks live in the scheduler's
//! cancellable future, not in a JS object; retaining an old generation's object
//! cannot keep its port or any client connection open.
use std::{
    convert::Infallible,
    future::Future,
    io,
    net::{IpAddr, SocketAddr, TcpListener, TcpStream},
    pin::Pin,
    sync::{
        Arc, Mutex, MutexGuard, OnceLock,
        atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering},
    },
    task::{Context, Poll},
    time::{Duration, Instant},
};

use async_channel::{Receiver, Sender};
use http_body_util::{BodyExt, LengthLimitError, Limited};
use hyper::{
    Method, Request, Response, StatusCode,
    body::{Body, Bytes, Frame, Incoming, SizeHint},
    header::{self, HeaderMap, HeaderName, HeaderValue},
    rt::{Read, ReadBufCursor, Sleep, Timer as HyperTimer, Write},
    server::conn::http1,
    service::service_fn,
};
use smol::{
    Async, Executor, Task, Timer, future,
    io::{AsyncRead, AsyncWrite},
    stream::Stream as _,
};

pub(super) const BODY_LIMIT: usize = 1024 * 1024;
const HEADER_LIMIT: usize = 16 * 1024;
const MAX_HEADERS: usize = 64;
const MAX_CONCURRENT_CONNECTIONS: usize = 16;
const INCOMING_QUEUE_CAPACITY: usize = 16;
const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(10);
const BODY_READ_TIMEOUT: Duration = Duration::from_secs(10);
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(120);
const RESPONSE_WRITE_TIMEOUT: Duration = Duration::from_secs(10);
pub(super) const MAX_DRAIN_MS: u64 = 10_000;

pub(super) const HOST_ERROR: &str = "http.listen host must be a loopback or private IP address";

/// Active HTTP listener snapshot for host observability (`herdr-app status`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpListenerStatus {
    pub application: String,
    pub host: String,
    pub port: u16,
    pub active_connections: usize,
}

#[derive(Clone, Debug, Default)]
pub(super) struct ListenerMeta {
    pub runtime_id: usize,
    pub application: String,
    pub allow_cross_origin: bool,
}

#[derive(Clone, Copy, Debug)]
struct Timeouts {
    header_read: Duration,
    body_read: Duration,
    response: Duration,
    write: Duration,
    #[cfg(test)]
    max_connections: usize,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            header_read: HEADER_READ_TIMEOUT,
            body_read: BODY_READ_TIMEOUT,
            response: RESPONSE_TIMEOUT,
            write: RESPONSE_WRITE_TIMEOUT,
            #[cfg(test)]
            max_connections: MAX_CONCURRENT_CONNECTIONS,
        }
    }
}

impl Timeouts {
    fn max_connections(self) -> usize {
        #[cfg(test)]
        {
            self.max_connections.max(1)
        }
        #[cfg(not(test))]
        {
            MAX_CONCURRENT_CONNECTIONS
        }
    }

    fn hard_cap(self) -> Duration {
        let receive = self.header_read.max(self.body_read);
        let sum = receive
            .saturating_add(self.response)
            .saturating_add(self.write);
        let slack = (sum / 10).clamp(Duration::from_millis(25), Duration::from_secs(5));
        sum.saturating_add(slack)
    }
}

static NEXT_LISTENER_ID: AtomicU64 = AtomicU64::new(1);

struct ActiveListenerEntry {
    id: u64,
    runtime_id: usize,
    application: String,
    addr: SocketAddr,
    active: Arc<AtomicUsize>,
}

static ACTIVE_LISTENERS: OnceLock<Mutex<Vec<ActiveListenerEntry>>> = OnceLock::new();

fn active_listeners() -> MutexGuard<'static, Vec<ActiveListenerEntry>> {
    ACTIVE_LISTENERS
        .get_or_init(|| Mutex::new(Vec::new()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn register_active(
    runtime_id: usize,
    application: String,
    addr: SocketAddr,
    active: Arc<AtomicUsize>,
) -> u64 {
    let id = NEXT_LISTENER_ID.fetch_add(1, Ordering::Relaxed);
    active_listeners().push(ActiveListenerEntry {
        id,
        runtime_id,
        application,
        addr,
        active,
    });
    id
}

fn unregister_active(id: u64) {
    if let Some(mutex) = ACTIVE_LISTENERS.get() {
        mutex
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .retain(|entry| entry.id != id);
    }
}

pub(crate) fn active_listeners_for_runtime(runtime_id: usize) -> Vec<HttpListenerStatus> {
    let mut out: Vec<HttpListenerStatus> = active_listeners()
        .iter()
        .filter(|entry| entry.runtime_id == runtime_id)
        .map(|entry| HttpListenerStatus {
            application: entry.application.clone(),
            host: entry.addr.ip().to_string(),
            port: entry.addr.port(),
            active_connections: entry.active.load(Ordering::Acquire),
        })
        .collect();
    out.sort_by(|a, b| a.host.cmp(&b.host).then(a.port.cmp(&b.port)));
    out
}

static CLOSING_LISTENERS: OnceLock<Mutex<Vec<(SocketAddr, Receiver<()>)>>> = OnceLock::new();

fn closing_listeners() -> MutexGuard<'static, Vec<(SocketAddr, Receiver<()>)>> {
    CLOSING_LISTENERS
        .get_or_init(|| Mutex::new(Vec::new()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn register_closing(addr: SocketAddr, done: Receiver<()>) {
    let mut list = closing_listeners();
    list.retain(|(_, existing)| !existing.is_closed());
    if !done.is_closed() {
        list.push((addr, done));
    }
}

fn prune_closing() {
    if let Some(mutex) = CLOSING_LISTENERS.get() {
        mutex
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .retain(|(_, done)| !done.is_closed());
    }
}

async fn wait_for_closing(addr: SocketAddr) {
    loop {
        let pending = {
            let mut list = closing_listeners();
            list.retain(|(_, done)| !done.is_closed());
            list.iter()
                .find(|(closing_addr, _)| *closing_addr == addr)
                .map(|(_, done)| done.clone())
        };
        let Some(done) = pending else { break };
        let _ = done.recv().await;
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Lifecycle {
    Running,
    Closed,
    Failed(String),
}

fn lock_lifecycle(lifecycle: &Mutex<Lifecycle>) -> MutexGuard<'_, Lifecycle> {
    lifecycle
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

enum ReplyBody {
    Full(Option<Bytes>),
    Stream {
        rx: Pin<Box<Receiver<Bytes>>>,
        idle_timeout: Duration,
        idle_timer: Pin<Box<Timer>>,
        idle_timed_out: Arc<AtomicBool>,
    },
}

impl Body for ReplyBody {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        match &mut *self {
            ReplyBody::Full(slot) => match slot.take() {
                Some(bytes) if !bytes.is_empty() => Poll::Ready(Some(Ok(Frame::data(bytes)))),
                _ => Poll::Ready(None),
            },
            ReplyBody::Stream {
                rx,
                idle_timeout,
                idle_timer,
                idle_timed_out,
            } => match rx.as_mut().poll_next(cx) {
                Poll::Ready(Some(chunk)) => {
                    idle_timer.as_mut().set_at(Instant::now() + *idle_timeout);
                    Poll::Ready(Some(Ok(Frame::data(chunk))))
                }
                Poll::Ready(None) => Poll::Ready(None),
                Poll::Pending => match idle_timer.as_mut().poll(cx) {
                    Poll::Ready(_) => {
                        idle_timed_out.store(true, Ordering::Release);
                        rx.close();
                        Poll::Ready(Some(Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "HTTP stream idle timed out",
                        ))))
                    }
                    Poll::Pending => Poll::Pending,
                },
            },
        }
    }

    fn is_end_stream(&self) -> bool {
        match self {
            ReplyBody::Full(slot) => slot.as_ref().is_none_or(Bytes::is_empty),
            ReplyBody::Stream { .. } => false,
        }
    }

    fn size_hint(&self) -> SizeHint {
        match self {
            ReplyBody::Full(slot) => {
                SizeHint::with_exact(slot.as_ref().map_or(0, Bytes::len) as u64)
            }
            ReplyBody::Stream { .. } => SizeHint::default(),
        }
    }
}

pub(super) struct ReplyHead {
    status: StatusCode,
    headers: Vec<(HeaderName, HeaderValue)>,
}

enum ModReply {
    Buffered(Response<ReplyBody>),
    Stream {
        head: ReplyHead,
        rx: Receiver<Bytes>,
    },
}

/// Shared terminal outcome for one HTTP exchange. Closing wakes every waiter
/// (`respond`, `stream.write`, `stream.close`, and `waitDisconnect`).
#[derive(Clone)]
pub(super) struct ExchangeOutcome {
    result: Arc<Mutex<Option<Result<(), String>>>>,
    closed: Receiver<()>,
}

struct OutcomeWriter {
    result: Arc<Mutex<Option<Result<(), String>>>>,
    close_tx: Sender<()>,
}

impl OutcomeWriter {
    fn new() -> (Self, ExchangeOutcome) {
        let result = Arc::new(Mutex::new(None));
        let (close_tx, closed) = async_channel::bounded(1);
        (
            Self {
                result: Arc::clone(&result),
                close_tx,
            },
            ExchangeOutcome { result, closed },
        )
    }

    fn record(&self, outcome: Result<(), String>) {
        let mut slot = self
            .result
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if slot.is_none() {
            *slot = Some(outcome);
        }
    }

    fn finish(&self, outcome: Result<(), String>) {
        self.record(outcome);
        self.close_tx.close();
    }
}

impl Drop for OutcomeWriter {
    fn drop(&mut self) {
        self.close_tx.close();
    }
}

impl ExchangeOutcome {
    pub async fn wait_result(&self) -> Option<Result<(), String>> {
        let _ = self.closed.recv().await;
        self.result
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Resolves to `true` if the peer disconnected, timed out, or the listener
    /// closed before the response finished; `false` on clean completion.
    pub async fn wait_disconnect(&self) -> bool {
        !matches!(self.wait_result().await, Some(Ok(())))
    }
}

pub(super) struct PendingRequest {
    pub method: String,
    pub path: String,
    pub remote_ip: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
    pub outcome: ExchangeOutcome,
    pub exchange: RequestExchange,
}

/// The mod's side of one request: hand over a buffered reply or open a response
/// stream, and learn how delivery ended. Single-use.
pub(super) struct RequestExchange {
    reply: Sender<ModReply>,
    outcome: ExchangeOutcome,
}

impl RequestExchange {
    fn is_open(&self) -> bool {
        !self.reply.is_closed()
    }

    pub async fn respond(self, head: ReplyHead, body: Vec<u8>) -> Result<(), String> {
        let response = build_response(head, ReplyBody::Full(Some(Bytes::from(body))))?;
        let delivered = self.reply.send(ModReply::Buffered(response)).await.is_ok();
        drop(self.reply);
        match (delivered, self.outcome.wait_result().await) {
            (true, Some(outcome)) => outcome,
            (true, None) => Err("HTTP listener closed".to_owned()),
            (false, Some(Err(cause))) => Err(cause),
            (false, _) => Err("HTTP request is no longer open".to_owned()),
        }
    }

    pub async fn start_stream(self, head: ReplyHead) -> Result<ResponseStream, String> {
        let (tx, rx) = async_channel::bounded(1);
        let delivered = self.reply.send(ModReply::Stream { head, rx }).await.is_ok();
        drop(self.reply);
        if delivered {
            Ok(ResponseStream {
                chunks: tx,
                outcome: self.outcome,
            })
        } else {
            match self.outcome.wait_result().await {
                Some(Err(cause)) => Err(cause),
                _ => Err("HTTP request is no longer open".to_owned()),
            }
        }
    }
}

#[derive(Clone)]
pub(super) struct ResponseStream {
    chunks: Sender<Bytes>,
    outcome: ExchangeOutcome,
}

impl ResponseStream {
    pub async fn write(&self, chunk: Vec<u8>) -> Result<(), String> {
        if chunk.len() > BODY_LIMIT {
            return Err("http.stream chunk exceeds 1 MiB".into());
        }
        if chunk.is_empty() {
            return if self.chunks.is_closed() {
                self.closed_error().await
            } else {
                Ok(())
            };
        }
        match self.chunks.send(Bytes::from(chunk)).await {
            Ok(()) => Ok(()),
            Err(_) => self.closed_error().await,
        }
    }

    pub async fn close(&self) -> Result<(), String> {
        self.chunks.close();
        match self.outcome.wait_result().await {
            Some(outcome) => outcome,
            None => Err("HTTP listener closed".to_owned()),
        }
    }

    async fn closed_error(&self) -> Result<(), String> {
        match self.outcome.wait_result().await {
            Some(Err(cause)) => Err(cause),
            Some(Ok(())) => Err("HTTP stream is already closed".to_owned()),
            None => Err("HTTP listener closed".to_owned()),
        }
    }
}

#[derive(Clone)]
pub(super) struct Server {
    pub port: u16,
    bound: Option<SocketAddr>,
    requests: Receiver<PendingRequest>,
    stop: Sender<Duration>,
    done: Receiver<()>,
    lifecycle: Arc<Mutex<Lifecycle>>,
}

impl Server {
    fn terminal_state(&self) -> Option<Result<Option<PendingRequest>, String>> {
        match self.lifecycle_state() {
            Lifecycle::Closed => Some(Ok(None)),
            Lifecycle::Failed(error) => Some(Err(error)),
            Lifecycle::Running => None,
        }
    }

    pub async fn next(&self) -> Result<Option<PendingRequest>, String> {
        loop {
            if let Some(terminal) = self.terminal_state() {
                return terminal;
            }
            match self.requests.recv().await {
                Ok(request) => {
                    if let Some(terminal) = self.terminal_state() {
                        return terminal;
                    }
                    if request.exchange.is_open() {
                        return Ok(Some(request));
                    }
                }
                Err(_) => {
                    return self
                        .terminal_state()
                        .unwrap_or_else(|| Err("HTTP listener stopped unexpectedly".to_owned()));
                }
            }
        }
    }

    pub fn note_closing(&self) {
        if let Some(addr) = self.bound {
            register_closing(addr, self.done.clone());
        }
    }

    pub fn stop(&self, drain: Duration) {
        let mut state = lock_lifecycle(&self.lifecycle);
        if matches!(*state, Lifecycle::Running) {
            *state = Lifecycle::Closed;
        }
        drop(state);
        self.note_closing();
        let _ = self.stop.try_send(drain);
        self.stop.close();
        self.requests.close();
        // Drop queued requests the mod has not pulled so they answer 503
        // immediately instead of stalling graceful drain.
        while self.requests.try_recv().is_ok() {}
    }

    pub async fn closed(&self) {
        let _ = self.done.recv().await;
    }

    fn lifecycle_state(&self) -> Lifecycle {
        lock_lifecycle(&self.lifecycle).clone()
    }
}

enum Listener {
    Tcp(Async<TcpListener>),
    #[cfg(test)]
    Mock(Receiver<io::Result<(Async<TcpStream>, SocketAddr)>>),
}

impl Listener {
    async fn accept(&self) -> io::Result<(Async<TcpStream>, SocketAddr)> {
        match self {
            Listener::Tcp(listener) => listener.accept().await,
            #[cfg(test)]
            Listener::Mock(rx) => match rx.recv().await {
                Ok(result) => result,
                Err(_) => future::pending().await,
            },
        }
    }
}

/// Owns the only listening socket. Dropping this future during view/generation
/// cancellation cancels every active connection task and closes the listening
/// port as well.
pub(super) struct Actor {
    listener: Option<Listener>,
    bound: Option<SocketAddr>,
    listener_id: Option<u64>,
    active_connections: Arc<AtomicUsize>,
    allow_cross_origin: bool,
    requests: Sender<PendingRequest>,
    stop: Receiver<Duration>,
    done: Sender<()>,
    lifecycle: Arc<Mutex<Lifecycle>>,
    timeouts: Timeouts,
}

impl Actor {
    fn record_failure(&self, message: String) {
        let mut state = lock_lifecycle(&self.lifecycle);
        if matches!(*state, Lifecycle::Running) {
            *state = Lifecycle::Failed(message);
        }
    }

    fn is_stopped(&self) -> bool {
        self.stop.is_closed() || !matches!(*lock_lifecycle(&self.lifecycle), Lifecycle::Running)
    }
}

impl Drop for Actor {
    fn drop(&mut self) {
        drop(self.listener.take());
        if let Some(id) = self.listener_id.take() {
            unregister_active(id);
        }
        self.record_failure("HTTP listener stopped unexpectedly".to_owned());
        self.stop.close();
        self.requests.close();
        self.done.close();
        prune_closing();
    }
}

/// No wildcard or public binding. Allows loopback, RFC 1918 private IPv4,
/// RFC 6598 shared/overlay IPv4 (100.64.0.0/10, e.g. Tailscale), and IPv6 ULA
/// (fc00::/7, e.g. WireGuard/Tailscale IPv6).
pub(super) fn allowed_host(host: IpAddr) -> bool {
    match host {
        IpAddr::V4(ip) => {
            let [a, b, ..] = ip.octets();
            ip.is_loopback() || ip.is_private() || (a == 100 && (b & 0xc0) == 64)
        }
        IpAddr::V6(ip) => ip.is_loopback() || (ip.segments()[0] & 0xfe00) == 0xfc00,
    }
}

pub(super) async fn bind(
    host: IpAddr,
    port: u16,
    meta: ListenerMeta,
) -> Result<(Server, Actor), String> {
    if port != 0 && allowed_host(host) {
        wait_for_closing(SocketAddr::new(host, port)).await;
    }
    bind_with_timeouts(host, port, Timeouts::default(), meta)
}

fn bind_with_timeouts(
    host: IpAddr,
    port: u16,
    timeouts: Timeouts,
    meta: ListenerMeta,
) -> Result<(Server, Actor), String> {
    if !allowed_host(host) {
        return Err(HOST_ERROR.into());
    }
    let address = SocketAddr::new(host, port);
    let socket = socket2::Socket::new(
        socket2::Domain::for_address(address),
        socket2::Type::STREAM,
        Some(socket2::Protocol::TCP),
    )
    .map_err(|e| format!("http.listen: {e}"))?;
    // Permit immediate rebinding after a mod's completed connections enter
    // TIME_WAIT. Windows' SO_REUSEADDR has different, unsafe sharing semantics.
    #[cfg(unix)]
    socket
        .set_reuse_address(true)
        .map_err(|e| format!("http.listen: {e}"))?;
    socket
        .bind(&address.into())
        .map_err(|e| format!("http.listen: {e}"))?;
    socket.listen(16).map_err(|e| format!("http.listen: {e}"))?;
    let listener: TcpListener = socket.into();
    let local_addr = listener.local_addr().map_err(|e| e.to_string())?;
    let listener = Async::new(listener).map_err(|e| e.to_string())?;
    Ok(from_listener(
        local_addr.port(),
        Some(local_addr),
        Listener::Tcp(listener),
        timeouts,
        meta,
    ))
}

fn from_listener(
    port: u16,
    bound: Option<SocketAddr>,
    listener: Listener,
    timeouts: Timeouts,
    meta: ListenerMeta,
) -> (Server, Actor) {
    let (requests, incoming) = async_channel::bounded(INCOMING_QUEUE_CAPACITY);
    let (stop, stopped) = async_channel::bounded(1);
    let (done, closed) = async_channel::bounded(1);
    let lifecycle = Arc::new(Mutex::new(Lifecycle::Running));
    let active_connections = Arc::new(AtomicUsize::new(0));
    let listener_id = bound.map(|addr| {
        register_active(
            meta.runtime_id,
            meta.application,
            addr,
            Arc::clone(&active_connections),
        )
    });
    (
        Server {
            port,
            bound,
            requests: incoming,
            stop,
            done: closed,
            lifecycle: Arc::clone(&lifecycle),
        },
        Actor {
            listener: Some(listener),
            bound,
            listener_id,
            active_connections,
            allow_cross_origin: meta.allow_cross_origin,
            requests,
            stop: stopped,
            done,
            lifecycle,
            timeouts,
        },
    )
}

struct SlotGuard {
    slot: usize,
    free: Sender<usize>,
    active: Arc<AtomicUsize>,
    slot_freed: Sender<()>,
}

impl Drop for SlotGuard {
    fn drop(&mut self) {
        self.active.fetch_sub(1, Ordering::AcqRel);
        let _ = self.slot_freed.try_send(());
        let _ = self.free.try_send(self.slot);
    }
}

fn is_transient_accept_error(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::Interrupted
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::ConnectionReset
    )
}

impl Actor {
    /// Drives the listener and its bounded connection pool inside an owned
    /// `smol::Executor`. Fatal accept errors are recorded in shared terminal
    /// state for `Server::next()`.
    pub async fn run(mut self) {
        // Drop order is load-bearing for both explicit close and external
        // view/generation cancellation:
        // 1. `slots` drops, cancelling every active connection task.
        // 2. `executor` drops and drains queued runnables, synchronously
        //    dropping every connection future and its `TcpStream`.
        // 3. `self` (`Actor`) drops, releasing the listening socket (if still
        //    held), unregistering status, and closing `requests` and `done`.
        let executor = Executor::new();
        let max_connections = self.timeouts.max_connections();
        let mut slots: Vec<Option<Task<()>>> = (0..max_connections).map(|_| None).collect();
        let (free_tx, free_rx) = async_channel::bounded::<usize>(max_connections);
        for slot in 0..max_connections {
            let _ = free_tx.try_send(slot);
        }
        let (slot_freed_tx, slot_freed_rx) = async_channel::bounded::<()>(1);

        let stop = self.stop.clone();
        let stop_wait = async move {
            match stop.recv().await {
                Ok(drain) => Some(drain),
                Err(_) => Some(Duration::ZERO),
            }
        };
        let drain = executor
            .run(future::or(stop_wait, async {
                self.accept(&executor, &mut slots, &free_tx, &free_rx, &slot_freed_tx)
                    .await;
                None
            }))
            .await
            .unwrap_or(Duration::ZERO);

        // Stop accepting new connections before draining active ones.
        drop(self.listener.take());
        if !drain.is_zero() {
            let active = Arc::clone(&self.active_connections);
            executor
                .run(future::or(
                    async move {
                        while active.load(Ordering::Acquire) > 0 {
                            if slot_freed_rx.recv().await.is_err() {
                                break;
                            }
                        }
                    },
                    async move {
                        Timer::after(drain).await;
                    },
                ))
                .await;
        }

        drop(slots);
        drop(executor);
        drop(self);
    }

    async fn accept(
        &self,
        executor: &Executor<'_>,
        slots: &mut [Option<Task<()>>],
        free_tx: &Sender<usize>,
        free_rx: &Receiver<usize>,
        slot_freed_tx: &Sender<()>,
    ) {
        let listener = self.listener.as_ref().expect("listener owned by actor");

        loop {
            let Ok(slot) = free_rx.recv().await else {
                break;
            };
            slots[slot] = None;

            if self.is_stopped() {
                break;
            }

            let (stream, peer) = match listener.accept().await {
                Ok(pair) => pair,
                Err(error) if is_transient_accept_error(&error) => {
                    let _ = free_tx.try_send(slot);
                    continue;
                }
                Err(error) => {
                    self.record_failure(format!("http.accept: {error}"));
                    break;
                }
            };

            if self.is_stopped() {
                drop(stream);
                break;
            }

            self.active_connections.fetch_add(1, Ordering::AcqRel);
            let requests = self.requests.clone();
            let timeouts = self.timeouts;
            let bound = self.bound;
            let allow_cross_origin = self.allow_cross_origin;
            let guard = SlotGuard {
                slot,
                free: free_tx.clone(),
                active: Arc::clone(&self.active_connections),
                slot_freed: slot_freed_tx.clone(),
            };
            slots[slot] = Some(executor.spawn(async move {
                let _guard = guard;
                let _ = serve_stream(
                    Io::new(stream),
                    peer.ip().to_string(),
                    bound,
                    allow_cross_origin,
                    requests,
                    timeouts,
                )
                .await;
            }));
        }
    }
}

fn parse_authority_host(raw: &str) -> Option<(&str, Option<u16>)> {
    let raw = raw.trim();
    if let Some(rest) = raw.strip_prefix('[') {
        let end = rest.find(']')?;
        let host = &rest[..end];
        let after = &rest[end + 1..];
        if after.is_empty() {
            return Some((host, None));
        }
        let port = after.strip_prefix(':')?.parse::<u16>().ok()?;
        return Some((host, Some(port)));
    }
    if let Some((host, port_str)) = raw.rsplit_once(':') {
        if host.contains(':') {
            return None;
        }
        let port = port_str.parse::<u16>().ok()?;
        return Some((host, Some(port)));
    }
    if raw.is_empty() {
        return None;
    }
    Some((raw, None))
}

fn is_loopback_host_name(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost")
        || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

fn is_same_origin(origin: &str, bound: Option<SocketAddr>, request_host: Option<&str>) -> bool {
    let Some(rest) = origin.strip_prefix("http://").or_else(|| {
        origin
            .get(..7)
            .filter(|p| p.eq_ignore_ascii_case("http://"))
            .map(|_| &origin[7..])
    }) else {
        return false;
    };
    if rest.contains('/') || rest.contains('?') || rest.contains('#') {
        return false;
    }
    let Some((origin_host, origin_port)) = parse_authority_host(rest) else {
        return false;
    };
    let origin_port = origin_port.unwrap_or(80);
    let Some(bound) = bound else {
        return is_loopback_host_name(origin_host);
    };
    if origin_port != bound.port() {
        return false;
    }
    if bound.ip().is_loopback() {
        is_loopback_host_name(origin_host)
    } else {
        origin_host.parse::<IpAddr>().ok() == Some(bound.ip())
            || request_host.is_some_and(|h| origin_host.eq_ignore_ascii_case(h))
    }
}

/// Guards against loopback DNS rebinding and cross-site browser requests.
fn request_allowed(
    bound: Option<SocketAddr>,
    allow_cross_origin: bool,
    method: &Method,
    headers: &HeaderMap,
) -> bool {
    let mut request_host_name = None;
    if let Some(host_val) = headers.get(header::HOST) {
        let Ok(host_str) = host_val.to_str() else {
            return false;
        };
        let Some((host, _)) = parse_authority_host(host_str) else {
            return false;
        };
        if bound.is_some_and(|a| a.ip().is_loopback()) && !is_loopback_host_name(host) {
            return false;
        }
        request_host_name = Some(host);
    }

    if !allow_cross_origin {
        for origin_val in headers.get_all(header::ORIGIN) {
            let Ok(origin_str) = origin_val.to_str() else {
                return false;
            };
            if !is_same_origin(origin_str, bound, request_host_name) {
                return false;
            }
        }
        for site_val in headers.get_all("sec-fetch-site") {
            let Ok(site) = site_val.to_str() else {
                return false;
            };
            if site.eq_ignore_ascii_case("cross-site") {
                let mut modes = headers.get_all("sec-fetch-mode").iter();
                let is_safe_nav = matches!(*method, Method::GET | Method::HEAD)
                    && modes
                        .next()
                        .and_then(|v| v.to_str().ok())
                        .is_some_and(|m| m.eq_ignore_ascii_case("navigate"))
                    && modes.next().is_none();
                if !is_safe_nav {
                    return false;
                }
            }
        }
    }

    true
}

const PHASE_IDLE: u8 = 0;
const PHASE_BUFFERED: u8 = 1;
const PHASE_STREAM: u8 = 2;

/// Tracks the connection's write phase in atomics and wakes the deadline loop
/// through a coalescing 1-slot channel so rapid write-progress oscillations can
/// never drop transitions.
struct WritePhase {
    entered: AtomicBool,
    phase: AtomicU8,
    stalled: AtomicBool,
    progress: AtomicU64,
    notify: Sender<()>,
}

impl WritePhase {
    fn new() -> (Arc<Self>, Receiver<()>) {
        let (notify, rx) = async_channel::bounded(1);
        (
            Arc::new(Self {
                entered: AtomicBool::new(false),
                phase: AtomicU8::new(PHASE_IDLE),
                stalled: AtomicBool::new(false),
                progress: AtomicU64::new(0),
                notify,
            }),
            rx,
        )
    }

    fn wake(&self) {
        let _ = self.notify.try_send(());
    }

    fn enter_service(&self) {
        self.entered.store(true, Ordering::Release);
    }

    fn is_streaming(&self) -> bool {
        self.phase.load(Ordering::Acquire) == PHASE_STREAM
    }

    fn start_buffered(&self) {
        if self
            .phase
            .compare_exchange(PHASE_IDLE, PHASE_BUFFERED, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            self.wake();
        }
    }

    fn enter_stream(&self) {
        self.phase.store(PHASE_STREAM, Ordering::Release);
        self.wake();
    }

    fn observe_pre_service_write(&self) {
        if !self.entered.load(Ordering::Acquire) {
            self.start_buffered();
        }
    }

    fn observe_stream_pending(&self) {
        if self.is_streaming() && !self.stalled.swap(true, Ordering::AcqRel) {
            self.wake();
        }
    }

    fn observe_stream_progress(&self) {
        if self.is_streaming() {
            self.progress.fetch_add(1, Ordering::AcqRel);
            if self.stalled.swap(false, Ordering::AcqRel) {
                self.wake();
            }
        }
    }
}

async fn serve_stream<I>(
    io: I,
    remote_ip: String,
    bound: Option<SocketAddr>,
    allow_cross_origin: bool,
    requests: Sender<PendingRequest>,
    timeouts: Timeouts,
) -> Result<(), String>
where
    I: Read + Write + Unpin,
{
    let accepted_at = Instant::now();
    let (outcome_writer, outcome_reader) = OutcomeWriter::new();
    let outcome_writer = Arc::new(outcome_writer);
    let (write_phase, write_events_rx) = WritePhase::new();
    let mod_reply_accepted = Arc::new(AtomicBool::new(false));
    let stream_idle_timed_out = Arc::new(AtomicBool::new(false));
    let io = TrackedIo {
        inner: io,
        write_phase: Arc::clone(&write_phase),
    };

    let connection = {
        let outcome_writer = Arc::clone(&outcome_writer);
        let mod_reply_accepted = Arc::clone(&mod_reply_accepted);
        let stream_idle_timed_out = Arc::clone(&stream_idle_timed_out);
        let write_phase = Arc::clone(&write_phase);
        let service_idle = Arc::clone(&stream_idle_timed_out);
        async move {
            let service = service_fn(move |request| {
                write_phase.enter_service();
                let write_phase = Arc::clone(&write_phase);
                let handled = handle(
                    request,
                    remote_ip.clone(),
                    bound,
                    allow_cross_origin,
                    requests.clone(),
                    Arc::clone(&outcome_writer),
                    outcome_reader.clone(),
                    Arc::clone(&mod_reply_accepted),
                    Arc::clone(&service_idle),
                    Arc::clone(&write_phase),
                    accepted_at,
                    timeouts,
                );
                async move {
                    let response = handled.await;
                    write_phase.start_buffered();
                    response
                }
            });
            http1::Builder::new()
                .timer(SmolTimer)
                .keep_alive(false)
                .max_buf_size(HEADER_LIMIT)
                .max_headers(MAX_HEADERS)
                .header_read_timeout(timeouts.header_read)
                .serve_connection(io, service)
                .await
                .map_err(|error| {
                    if stream_idle_timed_out.load(Ordering::Acquire) {
                        "HTTP stream idle timed out".to_owned()
                    } else if error.is_incomplete_message() {
                        "HTTP client disconnected".to_owned()
                    } else {
                        format!("HTTP connection ended: {error}")
                    }
                })
        }
    };

    let write_deadline = {
        let write_phase = Arc::clone(&write_phase);
        async move {
            let mut deadline: Option<Instant> = None;
            let mut last_progress = 0u64;
            loop {
                match write_phase.phase.load(Ordering::Acquire) {
                    PHASE_BUFFERED => {
                        deadline.get_or_insert_with(|| Instant::now() + timeouts.write);
                    }
                    PHASE_STREAM => {
                        let progress = write_phase.progress.load(Ordering::Acquire);
                        if progress != last_progress {
                            last_progress = progress;
                            deadline = None;
                        }
                        if write_phase.stalled.load(Ordering::Acquire) {
                            deadline.get_or_insert_with(|| Instant::now() + timeouts.write);
                        } else {
                            deadline = None;
                        }
                    }
                    _ => deadline = None,
                }
                match deadline {
                    Some(at) => {
                        enum Step {
                            Wake(bool),
                            Expired,
                        }
                        match future::race(
                            async { Step::Wake(write_events_rx.recv().await.is_ok()) },
                            async {
                                Timer::at(at).await;
                                Step::Expired
                            },
                        )
                        .await
                        {
                            Step::Expired => return Err("HTTP response write timed out".to_owned()),
                            Step::Wake(true) => {}
                            Step::Wake(false) => {
                                return future::pending::<Result<(), String>>().await;
                            }
                        }
                    }
                    None => {
                        if write_events_rx.recv().await.is_err() {
                            return future::pending::<Result<(), String>>().await;
                        }
                    }
                }
            }
        }
    };

    let hard_cap = {
        let write_phase = Arc::clone(&write_phase);
        async move {
            Timer::after(timeouts.hard_cap()).await;
            if write_phase.is_streaming() {
                future::pending::<Result<(), String>>().await
            } else {
                Err("HTTP connection timed out".to_owned())
            }
        }
    };

    let outcome = future::race(connection, future::race(write_deadline, hard_cap)).await;
    let completion_outcome = match &outcome {
        Ok(()) if mod_reply_accepted.load(Ordering::Acquire) => Ok(()),
        // Hyper ended cleanly before the mod's reply: the client hung up.
        Ok(()) => Err("HTTP client disconnected".to_owned()),
        Err(error) => Err(error.clone()),
    };
    outcome_writer.finish(completion_outcome);
    outcome
}

fn simple(status: StatusCode) -> Response<ReplyBody> {
    Response::builder()
        .status(status)
        .body(ReplyBody::Full(None))
        .expect("valid status")
}

fn build_response(head: ReplyHead, body: ReplyBody) -> Result<Response<ReplyBody>, String> {
    let mut response = Response::builder().status(head.status);
    for (name, value) in head.headers {
        response = response.header(name, value);
    }
    response.body(body).map_err(|e| e.to_string())
}

enum BodyReadOutcome {
    Done(Result<Bytes, Box<dyn std::error::Error + Send + Sync>>),
    TimedOut,
}

enum ModReplyOutcome {
    Reply(ModReply),
    ListenerClosed,
    Dropped,
    TimedOut,
}

#[allow(clippy::too_many_arguments)]
async fn handle(
    request: Request<Incoming>,
    remote_ip: String,
    bound: Option<SocketAddr>,
    allow_cross_origin: bool,
    requests: Sender<PendingRequest>,
    outcome_writer: Arc<OutcomeWriter>,
    outcome_reader: ExchangeOutcome,
    mod_reply_accepted: Arc<AtomicBool>,
    stream_idle_timed_out: Arc<AtomicBool>,
    write_phase: Arc<WritePhase>,
    accepted_at: Instant,
    timeouts: Timeouts,
) -> Result<Response<ReplyBody>, Infallible> {
    let (parts, body) = request.into_parts();
    if !request_allowed(bound, allow_cross_origin, &parts.method, &parts.headers) {
        return Ok(simple(StatusCode::FORBIDDEN));
    }
    if body
        .size_hint()
        .upper()
        .is_some_and(|size| size > BODY_LIMIT as u64)
    {
        return Ok(simple(StatusCode::PAYLOAD_TOO_LARGE));
    }
    let mut headers = Vec::new();
    for (name, value) in &parts.headers {
        let Ok(value) = value.to_str() else {
            return Ok(simple(StatusCode::BAD_REQUEST));
        };
        headers.push((name.as_str().to_owned(), value.to_owned()));
    }

    let read_body = async {
        match Limited::new(body, BODY_LIMIT).collect().await {
            Ok(collected) => BodyReadOutcome::Done(Ok(collected.to_bytes())),
            Err(error) => BodyReadOutcome::Done(Err(error)),
        }
    };
    // Combined headers + body receive deadline: defaults keep total receive
    // within 10s, while tests can tighten `body_read` independently.
    let body_deadline =
        (accepted_at + timeouts.header_read).min(Instant::now() + timeouts.body_read);
    let body_timeout = async {
        Timer::at(body_deadline).await;
        BodyReadOutcome::TimedOut
    };
    let body_bytes = match future::race(read_body, body_timeout).await {
        BodyReadOutcome::Done(Ok(bytes)) => bytes,
        BodyReadOutcome::Done(Err(error)) => {
            let status = if error.downcast_ref::<LengthLimitError>().is_some() {
                StatusCode::PAYLOAD_TOO_LARGE
            } else {
                StatusCode::BAD_REQUEST
            };
            return Ok(simple(status));
        }
        BodyReadOutcome::TimedOut => {
            return Ok(simple(StatusCode::REQUEST_TIMEOUT));
        }
    };

    let Ok(body) = String::from_utf8(body_bytes.to_vec()) else {
        return Ok(simple(StatusCode::BAD_REQUEST));
    };

    let (reply_tx, reply_rx) = async_channel::bounded(1);
    let pending = PendingRequest {
        method: parts.method.to_string(),
        path: parts
            .uri
            .path_and_query()
            .map(|p| p.as_str())
            .unwrap_or("/")
            .to_owned(),
        remote_ip,
        headers,
        body,
        outcome: outcome_reader.clone(),
        exchange: RequestExchange {
            reply: reply_tx,
            outcome: outcome_reader,
        },
    };

    let wait_for_reply = async {
        if requests.send(pending).await.is_err() {
            return ModReplyOutcome::ListenerClosed;
        }
        match reply_rx.recv().await {
            Ok(reply) => ModReplyOutcome::Reply(reply),
            Err(_) => ModReplyOutcome::Dropped,
        }
    };
    let response_timeout = async {
        Timer::after(timeouts.response).await;
        ModReplyOutcome::TimedOut
    };

    match future::race(wait_for_reply, response_timeout).await {
        ModReplyOutcome::Reply(ModReply::Buffered(response)) => {
            mod_reply_accepted.store(true, Ordering::Release);
            Ok(response)
        }
        ModReplyOutcome::Reply(ModReply::Stream { head, rx }) => {
            let stream_body = ReplyBody::Stream {
                rx: Box::pin(rx),
                idle_timeout: timeouts.response,
                idle_timer: Box::pin(Timer::after(timeouts.response)),
                idle_timed_out: stream_idle_timed_out,
            };
            match build_response(head, stream_body) {
                Ok(response) => {
                    mod_reply_accepted.store(true, Ordering::Release);
                    write_phase.enter_stream();
                    Ok(response)
                }
                Err(error) => {
                    outcome_writer.record(Err(error));
                    Ok(simple(StatusCode::INTERNAL_SERVER_ERROR))
                }
            }
        }
        ModReplyOutcome::ListenerClosed => {
            outcome_writer.record(Err("HTTP listener closed".to_owned()));
            reply_rx.close();
            Ok(simple(StatusCode::SERVICE_UNAVAILABLE))
        }
        ModReplyOutcome::Dropped => {
            outcome_writer.record(Err("HTTP request was not answered".to_owned()));
            reply_rx.close();
            Ok(simple(StatusCode::SERVICE_UNAVAILABLE))
        }
        ModReplyOutcome::TimedOut => {
            outcome_writer.record(Err("HTTP response timed out".to_owned()));
            reply_rx.close();
            Ok(simple(StatusCode::GATEWAY_TIMEOUT))
        }
    }
}

pub(super) fn reply_head(
    status: u16,
    headers: Vec<(String, String)>,
) -> Result<ReplyHead, String> {
    if !(200..=599).contains(&status) {
        return Err("http.respond requires status 200-599".into());
    }
    let status = StatusCode::from_u16(status).map_err(|_| "http.respond requires status 200-599")?;
    if headers.len() > MAX_HEADERS {
        return Err("http.respond exceeds 64 headers".into());
    }
    let header_bytes = headers
        .iter()
        .try_fold(0usize, |sum, (k, v)| {
            sum.checked_add(k.len())
                .and_then(|n| n.checked_add(v.len()))
                .and_then(|n| n.checked_add(4))
        })
        .unwrap_or(usize::MAX);
    if header_bytes > HEADER_LIMIT {
        return Err("http.respond headers exceed 16 KiB".into());
    }
    let mut parsed = Vec::with_capacity(headers.len());
    for (name, value) in headers {
        let name = HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| "http.respond has an invalid header name")?;
        // Hyper owns message framing. Scripts cannot override it.
        if matches!(
            name,
            header::CONTENT_LENGTH
                | header::TRANSFER_ENCODING
                | header::CONNECTION
                | header::UPGRADE
        ) {
            return Err("http.respond cannot set a framing header".into());
        }
        let value = HeaderValue::from_str(&value)
            .map_err(|_| "http.respond has an invalid header value")?;
        parsed.push((name, value));
    }
    Ok(ReplyHead {
        status,
        headers: parsed,
    })
}

pub(super) fn validate_body_len(len: usize) -> Result<(), String> {
    if len > BODY_LIMIT {
        return Err("http.respond body exceeds 1 MiB".into());
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Default)]
struct SmolTimer;

struct SmolSleep(Timer);

impl Future for SmolSleep {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        Pin::new(&mut self.0).poll(cx).map(|_| ())
    }
}

impl Sleep for SmolSleep {}

impl HyperTimer for SmolTimer {
    fn sleep(&self, duration: Duration) -> Pin<Box<dyn Sleep>> {
        Box::pin(SmolSleep(Timer::after(duration)))
    }

    fn sleep_until(&self, deadline: Instant) -> Pin<Box<dyn Sleep>> {
        Box::pin(SmolSleep(Timer::at(deadline)))
    }

    fn reset(&self, sleep: &mut Pin<Box<dyn Sleep>>, new_deadline: Instant) {
        if let Some(mut existing) = sleep.as_mut().downcast_mut_pin::<SmolSleep>() {
            existing.0.set_at(new_deadline);
        } else {
            *sleep = self.sleep_until(new_deadline);
        }
    }
}

struct TrackedIo<I> {
    inner: I,
    write_phase: Arc<WritePhase>,
}

impl<I: Read + Unpin> Read for TrackedIo<I> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: ReadBufCursor<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl<I: Write + Unpin> Write for TrackedIo<I> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.write_phase.observe_pre_service_write();
        match Pin::new(&mut self.inner).poll_write(cx, buf) {
            Poll::Pending => {
                self.write_phase.observe_stream_pending();
                Poll::Pending
            }
            Poll::Ready(Ok(n)) if n > 0 => {
                self.write_phase.observe_stream_progress();
                Poll::Ready(Ok(n))
            }
            other => other,
        }
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match Pin::new(&mut self.inner).poll_flush(cx) {
            Poll::Pending => {
                self.write_phase.observe_stream_pending();
                Poll::Pending
            }
            Poll::Ready(Ok(())) => {
                self.write_phase.observe_stream_progress();
                Poll::Ready(Ok(()))
            }
            other => other,
        }
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match Pin::new(&mut self.inner).poll_shutdown(cx) {
            Poll::Pending => {
                self.write_phase.observe_stream_pending();
                Poll::Pending
            }
            Poll::Ready(Ok(())) => {
                self.write_phase.observe_stream_progress();
                Poll::Ready(Ok(()))
            }
            other => other,
        }
    }
}

/// The shell already uses smol for network I/O; adapt Hyper's own IO traits
/// without pulling Tokio into the mod executor or writing an HTTP parser.
struct Io {
    stream: Async<TcpStream>,
    read_buf: Box<[u8]>,
}

impl Io {
    fn new(stream: Async<TcpStream>) -> Self {
        Self {
            stream,
            read_buf: vec![0u8; 8192].into_boxed_slice(),
        }
    }
}

impl Read for Io {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        mut buf: ReadBufCursor<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let len = buf.remaining().min(this.read_buf.len());
        match Pin::new(&mut this.stream).poll_read(cx, &mut this.read_buf[..len]) {
            Poll::Ready(Ok(n)) => {
                buf.put_slice(&this.read_buf[..n]);
                Poll::Ready(Ok(()))
            }
            Poll::Ready(Err(e)) => Poll::Ready(Err(e)),
            Poll::Pending => Poll::Pending,
        }
    }
}

impl Write for Io {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.get_mut().stream).poll_write(cx, buf)
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().stream).poll_flush(cx)
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().stream).poll_close(cx)
    }
}

#[cfg(test)]
mod tests {
    use std::{
        io::{Read as _, Write as _},
        net::Ipv4Addr,
        thread,
    };

    use super::*;

    const TEST_WAIT: Duration = Duration::from_secs(3);

    fn fast_timeouts() -> Timeouts {
        Timeouts {
            header_read: Duration::from_secs(4),
            body_read: Duration::from_secs(4),
            response: Duration::from_secs(4),
            write: Duration::from_secs(4),
            max_connections: 4,
        }
    }

    fn raw_request_bytes(port: u16, request: &[u8]) -> String {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).expect("connect");
        stream.set_write_timeout(Some(TEST_WAIT)).expect("write timeout");
        stream.set_read_timeout(Some(TEST_WAIT)).expect("read timeout");
        stream.write_all(request).expect("write request");
        let mut out = String::new();
        stream.read_to_string(&mut out).expect("read response");
        out
    }

    fn raw_request(port: u16, request: &str) -> String {
        raw_request_bytes(port, request.as_bytes())
    }

    fn is_peer_closed(error: &io::Error) -> bool {
        matches!(
            error.kind(),
            io::ErrorKind::ConnectionReset
                | io::ErrorKind::ConnectionAborted
                | io::ErrorKind::BrokenPipe
        )
    }

    fn assert_closed(result: io::Result<usize>, context: &str) {
        match result {
            Ok(0) => {}
            Err(error) if is_peer_closed(&error) => {}
            other => panic!("{context}: {other:?}"),
        }
    }

    fn with_server_meta<F, Fut>(timeouts: Timeouts, meta: ListenerMeta, body: F)
    where
        F: FnOnce(Server, u16) -> Fut,
        Fut: Future<Output = ()>,
    {
        smol::block_on(async {
            let (server, actor) =
                bind_with_timeouts(IpAddr::V4(Ipv4Addr::LOCALHOST), 0, timeouts, meta)
                    .expect("bind loopback");
            let port = server.port;
            let ex = Executor::new();
            let actor_task = ex.spawn(actor.run());
            ex.run(async {
                body(server.clone(), port).await;
                server.stop(Duration::ZERO);
                server.closed().await;
            })
            .await;
            actor_task.await;
        });
    }

    fn with_server<F, Fut>(timeouts: Timeouts, body: F)
    where
        F: FnOnce(Server, u16) -> Fut,
        Fut: Future<Output = ()>,
    {
        with_server_meta(timeouts, ListenerMeta::default(), body);
    }

    async fn assert_healthy(server: &Server, port: u16, path: &str) {
        let raw = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
        let client = thread::spawn(move || raw_request(port, &raw));
        let request = server.next().await.expect("next ok").expect("live request");
        assert_eq!(request.path, path);
        assert_eq!(request.remote_ip, "127.0.0.1");
        request
            .exchange
            .respond(reply_head(200, vec![]).unwrap(), b"ok".to_vec())
            .await
            .unwrap();
        let response = smol::unblock(move || client.join().unwrap()).await;
        assert!(response.starts_with("HTTP/1.1 200") && response.contains("ok"), "{response}");
    }

    #[test]
    fn allowed_host_and_reply_limits() {
        let host_cases = [
            // Allowed: loopback, RFC 1918 private IPv4, RFC 6598 CGNAT (Tailscale), IPv6 ULA
            ("127.0.0.1", true), ("127.0.0.2", true), ("127.255.255.254", true), ("::1", true),
            ("10.0.0.1", true), ("10.255.255.254", true),
            ("172.16.0.1", true), ("172.31.255.254", true),
            ("192.168.0.1", true), ("192.168.1.42", true),
            ("100.64.0.1", true), ("100.127.255.254", true),
            ("fc00::1", true), ("fd12:3456:789a::1", true),
            // Denied: wildcard, public/boundary/link-local/multicast/v4-mapped
            ("0.0.0.0", false), ("::", false),
            ("1.1.1.1", false), ("8.8.8.8", false), ("9.255.255.255", false), ("11.0.0.1", false),
            ("100.63.255.255", false), ("100.128.0.0", false),
            ("172.15.255.255", false), ("172.32.0.1", false), ("192.167.255.255", false), ("192.169.0.1", false),
            ("169.254.1.1", false), ("224.0.0.1", false), ("255.255.255.255", false),
            ("2001:db8::1", false), ("2606:4700:4700::1111", false), ("fbff::1", false),
            ("fe00::1", false), ("fe80::1", false), ("ff02::1", false),
            ("::ffff:127.0.0.1", false), ("::ffff:192.168.1.1", false),
        ];
        for (addr, expected) in host_cases {
            let ip: IpAddr = addr.parse().unwrap();
            assert_eq!(allowed_host(ip), expected, "allowed_host({addr})");
        }
        for host in ["0.0.0.0", "::", "8.8.8.8", "fe80::1"] {
            assert_eq!(
                bind_with_timeouts(host.parse().unwrap(), 0, fast_timeouts(), ListenerMeta::default()).err(),
                Some(HOST_ERROR.into()),
            );
        }

        for status in [200, 204, 599] {
            assert_eq!(reply_head(status, vec![]).unwrap().status.as_u16(), status);
        }
        for status in [0, 100, 199, 600, 999] {
            assert_eq!(reply_head(status, vec![]).err(), Some("http.respond requires status 200-599".into()));
        }
        assert!(validate_body_len(BODY_LIMIT).is_ok());
        assert_eq!(validate_body_len(BODY_LIMIT + 1).unwrap_err(), "http.respond body exceeds 1 MiB");

        let max_count: Vec<_> = (0..MAX_HEADERS).map(|i| (format!("x-h-{i}"), "v".into())).collect();
        assert!(reply_head(200, max_count).is_ok());
        let too_many: Vec<_> = (0..=MAX_HEADERS).map(|i| (format!("x-h-{i}"), "v".into())).collect();
        assert_eq!(reply_head(200, too_many).err(), Some("http.respond exceeds 64 headers".into()));

        let half = HEADER_LIMIT / 2;
        assert!(reply_head(200, vec![("x-pad".into(), "v".repeat(HEADER_LIMIT - 9))]).is_ok());
        assert!(reply_head(200, vec![("x-a".into(), "v".repeat(half - 7)), ("x-b".into(), "v".repeat(HEADER_LIMIT - half - 7))]).is_ok());
        for over in [
            vec![("x-pad".into(), "v".repeat(HEADER_LIMIT - 8))],
            vec![("x-a".into(), "v".repeat(half - 7)), ("x-b".into(), "v".repeat(HEADER_LIMIT - half - 6))],
        ] {
            assert_eq!(reply_head(200, over).err(), Some("http.respond headers exceed 16 KiB".into()));
        }

        for name in ["Content-Length", "content-length", "Transfer-Encoding", "transfer-encoding", "Connection", "CONNECTION", "Upgrade", "upgrade"] {
            assert_eq!(reply_head(200, vec![(name.into(), "v".into())]).err(), Some("http.respond cannot set a framing header".into()));
        }
        for name in ["", "bad header", "x-bad\r\n", "bad:name"] {
            assert_eq!(reply_head(200, vec![(name.into(), "ok".into())]).err(), Some("http.respond has an invalid header name".into()));
        }
        for value in ["ok\r\nX-Injected: 1", "has\nnewline", "nul\0byte", "del\x7fchar"] {
            assert_eq!(reply_head(200, vec![("x-test".into(), value.into())]).err(), Some("http.respond has an invalid header value".into()));
        }
    }

    #[test]
    fn loopback_blocks_dns_rebinding_and_cross_site_browser_requests_by_default() {
        with_server(fast_timeouts(), |server, port| async move {
            // DNS rebinding Host header -> 403
            let rebind = thread::spawn(move || {
                raw_request(port, &format!("GET /secret HTTP/1.1\r\nHost: evil.example:{port}\r\nConnection: close\r\n\r\n"))
            });
            let resp = smol::unblock(move || rebind.join().unwrap()).await;
            assert!(resp.starts_with("HTTP/1.1 403"), "expected 403 for DNS rebinding: {resp:?}");

            // Cross-origin browser fetch -> 403
            let cross_origin = thread::spawn(move || {
                raw_request(port, &format!("POST /run HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: https://evil.example\r\nSec-Fetch-Site: cross-site\r\nSec-Fetch-Mode: no-cors\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"))
            });
            let resp = smol::unblock(move || cross_origin.join().unwrap()).await;
            assert!(resp.starts_with("HTTP/1.1 403"), "expected 403 for cross-origin POST: {resp:?}");

            // Cross-site non-navigation GET (e.g. <img>) -> 403
            let cross_img = thread::spawn(move || {
                raw_request(port, &format!("GET /pixel HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nSec-Fetch-Site: cross-site\r\nSec-Fetch-Mode: no-cors\r\nConnection: close\r\n\r\n"))
            });
            let resp = smol::unblock(move || cross_img.join().unwrap()).await;
            assert!(resp.starts_with("HTTP/1.1 403"), "expected 403 for cross-site img: {resp:?}");

            // Top-level OAuth navigation redirect (GET + Sec-Fetch-Mode: navigate) -> allowed
            let oauth = thread::spawn(move || {
                raw_request(port, &format!("GET /callback?code=abc HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nSec-Fetch-Site: cross-site\r\nSec-Fetch-Mode: navigate\r\nConnection: close\r\n\r\n"))
            });
            let req = server.next().await.expect("next ok").expect("oauth nav reaches mod");
            assert_eq!(req.path, "/callback?code=abc");
            req.exchange.respond(reply_head(200, vec![]).unwrap(), b"nav-ok".to_vec()).await.unwrap();
            let resp = smol::unblock(move || oauth.join().unwrap()).await;
            assert!(resp.starts_with("HTTP/1.1 200") && resp.contains("nav-ok"), "{resp}");

            // Same-origin browser POST -> allowed
            let same_origin = thread::spawn(move || {
                raw_request(port, &format!("POST /api HTTP/1.1\r\nHost: localhost:{port}\r\nOrigin: http://localhost:{port}\r\nSec-Fetch-Site: same-origin\r\nContent-Length: 2\r\nConnection: close\r\n\r\nhi"))
            });
            let req = server.next().await.expect("next ok").expect("same-origin reaches mod");
            assert_eq!(req.body, "hi");
            req.exchange.respond(reply_head(200, vec![]).unwrap(), b"same-ok".to_vec()).await.unwrap();
            let resp = smol::unblock(move || same_origin.join().unwrap()).await;
            assert!(resp.starts_with("HTTP/1.1 200") && resp.contains("same-ok"), "{resp}");
        });

        // Explicit allow_cross_origin permits cross-origin browser requests while still blocking DNS rebinding.
        let meta = ListenerMeta {
            allow_cross_origin: true,
            ..Default::default()
        };
        with_server_meta(fast_timeouts(), meta, |server, port| async move {
            let rebind = thread::spawn(move || {
                raw_request(port, &format!("GET /secret HTTP/1.1\r\nHost: evil.example:{port}\r\nConnection: close\r\n\r\n"))
            });
            let resp = smol::unblock(move || rebind.join().unwrap()).await;
            assert!(resp.starts_with("HTTP/1.1 403"), "DNS rebinding still blocked: {resp:?}");

            let cross = thread::spawn(move || {
                raw_request(port, &format!("POST /api HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: https://app.example\r\nSec-Fetch-Site: cross-site\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"))
            });
            let req = server.next().await.expect("next ok").expect("cross-origin allowed when opted in");
            req.exchange.respond(reply_head(200, vec![]).unwrap(), b"cors-ok".to_vec()).await.unwrap();
            let resp = smol::unblock(move || cross.join().unwrap()).await;
            assert!(resp.starts_with("HTTP/1.1 200") && resp.contains("cors-ok"), "{resp}");
        });
    }

    #[test]
    fn chunked_oversized_body_returns_413_and_non_utf8_body_returns_400() {
        with_server(fast_timeouts(), |server, port| async move {
            let chunked = thread::spawn(move || {
                let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
                stream.set_write_timeout(Some(TEST_WAIT)).unwrap();
                stream.set_read_timeout(Some(TEST_WAIT)).unwrap();
                stream
                    .write_all(b"POST /chunked-big HTTP/1.1\r\nHost: localhost\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n")
                    .unwrap();
                let chunk = vec![b'a'; 64 * 1024];
                let hdr = format!("{:x}\r\n", chunk.len());
                let mut closed = false;
                for _ in 0..(BODY_LIMIT / chunk.len()) {
                    if let Err(err) = stream.write_all(hdr.as_bytes()).and_then(|()| stream.write_all(&chunk)).and_then(|()| stream.write_all(b"\r\n")) {
                        assert!(is_peer_closed(&err), "unexpected write error: {err}");
                        closed = true;
                        break;
                    }
                }
                if !closed && let Err(err) = stream.write_all(b"1\r\na\r\n0\r\n\r\n") {
                    assert!(is_peer_closed(&err), "unexpected write error: {err}");
                }
                let mut out = String::new();
                if let Err(err) = stream.read_to_string(&mut out) {
                    assert!(is_peer_closed(&err), "unexpected read error: {err}");
                }
                out
            });
            let resp = smol::unblock(move || chunked.join().unwrap()).await;
            assert!(resp.starts_with("HTTP/1.1 413"), "expected 413, got: {resp:?}");

            let bad_utf8 = thread::spawn(move || {
                raw_request_bytes(
                    port,
                    b"POST /bad-utf8 HTTP/1.1\r\nHost: localhost\r\nContent-Length: 4\r\nConnection: close\r\n\r\n\xff\xfe\xfd\x80",
                )
            });
            let resp = smol::unblock(move || bad_utf8.join().unwrap()).await;
            assert!(resp.starts_with("HTTP/1.1 400"), "expected 400, got: {resp:?}");

            assert_healthy(&server, port, "/after-rejected").await;
        });
    }

    #[test]
    fn slow_header_times_out_without_killing_listener() {
        let mut timeouts = fast_timeouts();
        timeouts.header_read = Duration::from_millis(80);
        smol::block_on(async {
            let (tx, rx) = async_channel::bounded(1);
            let err = serve_stream(
                StalledWriteIo { input: b"GET /slow HTTP/1.1\r\nHost: localhost\r\n", offset: 0 },
                "127.0.0.1".into(),
                None,
                false,
                tx,
                timeouts,
            )
            .await
            .expect_err("slow header must fail");
            assert!(err.starts_with("HTTP connection ended:") && err.contains("timeout"), "{err}");
            assert!(rx.try_recv().is_err(), "slow header must not reach the mod");
        });

        with_server(timeouts, |server, port| async move {
            let slow_client = thread::spawn(move || {
                let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
                stream.set_read_timeout(Some(TEST_WAIT)).unwrap();
                stream.write_all(b"GET /slow HTTP/1.1\r\nHost: localhost\r\n").unwrap();
                stream.read(&mut [0u8; 64])
            });
            let read = smol::unblock(move || slow_client.join().unwrap()).await;
            assert_closed(read, "slow header peer should be closed");
            assert_healthy(&server, port, "/after-slow-header").await;
        });
    }

    #[test]
    fn slow_body_times_out_and_keeps_listener_healthy() {
        let mut timeouts = fast_timeouts();
        timeouts.body_read = Duration::from_millis(80);
        with_server(timeouts, |server, port| async move {
            let slow_body_client = thread::spawn(move || {
                let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
                stream.set_read_timeout(Some(TEST_WAIT)).unwrap();
                stream
                    .write_all(b"POST /slow-body HTTP/1.1\r\nHost: localhost\r\nContent-Length: 100\r\nConnection: close\r\n\r\npart")
                    .unwrap();
                let mut buf = String::new();
                let _ = stream.read_to_string(&mut buf);
                buf
            });
            let response = smol::unblock(move || slow_body_client.join().unwrap()).await;
            assert!(response.starts_with("HTTP/1.1 408"), "expected 408 on slow body, got: {response:?}");
            assert_healthy(&server, port, "/after-slow-body").await;
        });
    }

    #[test]
    fn late_mod_response_sends_504_and_rejects_late_reply() {
        let mut timeouts = fast_timeouts();
        timeouts.response = Duration::from_millis(80);
        with_server(timeouts, |server, port| async move {
            let client = thread::spawn(move || {
                raw_request(port, "GET /slow-mod HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            });
            let request = server.next().await.expect("next ok").expect("live request");
            assert_eq!(request.path, "/slow-mod");

            let response = smol::unblock(move || client.join().unwrap()).await;
            assert!(response.starts_with("HTTP/1.1 504"), "expected 504 on mod response timeout, got: {response:?}");

            assert!(request.outcome.wait_disconnect().await, "timeout must report aborted");
            let message = request
                .exchange
                .respond(reply_head(200, vec![]).unwrap(), b"too late".to_vec())
                .await
                .expect_err("late respond must be Err");
            assert_eq!(message, "HTTP response timed out");

            assert_healthy(&server, port, "/healthy").await;
        });
    }

    struct StalledWriteIo {
        input: &'static [u8],
        offset: usize,
    }

    impl Read for StalledWriteIo {
        fn poll_read(
            mut self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            mut buf: ReadBufCursor<'_>,
        ) -> Poll<io::Result<()>> {
            if self.offset < self.input.len() {
                let remaining = &self.input[self.offset..];
                let count = remaining.len().min(buf.remaining());
                buf.put_slice(&remaining[..count]);
                self.offset += count;
                Poll::Ready(Ok(()))
            } else {
                Poll::Pending
            }
        }
    }

    impl Write for StalledWriteIo {
        fn poll_write(self: Pin<&mut Self>, _cx: &mut Context<'_>, _buf: &[u8]) -> Poll<io::Result<usize>> {
            Poll::Pending
        }
        fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Pending
        }
        fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Pending
        }
    }

    #[test]
    fn response_write_timeout_cancels_delivery_and_rejects_completion() {
        smol::block_on(async {
            let mut timeouts = fast_timeouts();
            timeouts.write = Duration::from_millis(80);
            let (tx, rx) = async_channel::bounded(1);
            let io = StalledWriteIo {
                input: b"GET /stall HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
                offset: 0,
            };
            let ex = Executor::new();
            let conn_task = ex.spawn(serve_stream(io, "127.0.0.1".into(), None, false, tx, timeouts));
            let completion = ex
                .run(async {
                    let request = rx.recv().await.expect("pending request");
                    assert_eq!(request.path, "/stall");
                    request
                        .exchange
                        .respond(reply_head(200, vec![]).unwrap(), b"payload".to_vec())
                        .await
                })
                .await;
            assert_eq!(completion, Err("HTTP response write timed out".to_owned()));
            assert_eq!(conn_task.await, Err("HTTP response write timed out".to_owned()));
        });
    }

    #[test]
    fn stream_response_delivers_chunks_handles_disconnect_and_enforces_idle_and_write_timeouts() {
        // 1. Clean SSE chunked delivery + wait_disconnect resolves false.
        with_server(fast_timeouts(), |server, port| async move {
            let client = thread::spawn(move || {
                raw_request(port, "GET /events HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            });
            let req = server.next().await.expect("next ok").expect("live request");
            let outcome = req.outcome.clone();
            let stream = req
                .exchange
                .start_stream(reply_head(200, vec![("Content-Type".into(), "text/event-stream".into())]).unwrap())
                .await
                .unwrap();
            stream.write(b"data: one\n\n".to_vec()).await.unwrap();
            stream.write(b"data: two\n\n".to_vec()).await.unwrap();
            stream.close().await.unwrap();
            assert!(!outcome.wait_disconnect().await, "clean stream must resolve wait_disconnect false");
            let resp = smol::unblock(move || client.join().unwrap()).await;
            assert!(resp.starts_with("HTTP/1.1 200"), "{resp}");
            assert!(resp.to_ascii_lowercase().contains("transfer-encoding: chunked"), "{resp}");
            assert!(resp.contains("data: one\n\n") && resp.contains("data: two\n\n"), "{resp}");

            // 2. Client disconnects mid-stream -> wait_disconnect resolves true and write rejects.
            let mut peer = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
            peer.set_read_timeout(Some(TEST_WAIT)).unwrap();
            peer.write_all(b"GET /drop-sse HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").unwrap();
            let req = server.next().await.expect("next ok").expect("live request");
            let outcome = req.outcome.clone();
            let stream = req
                .exchange
                .start_stream(reply_head(200, vec![("Content-Type".into(), "text/event-stream".into())]).unwrap())
                .await
                .unwrap();
            stream.write(b"data: first\n\n".to_vec()).await.unwrap();
            let mut buf = [0u8; 256];
            let n = smol::unblock(move || {
                let n = peer.read(&mut buf).unwrap();
                drop(peer);
                n
            })
            .await;
            assert!(n > 0);
            assert!(outcome.wait_disconnect().await, "client drop mid-stream must wake wait_disconnect");
            let err = stream.write(b"data: after\n\n".to_vec()).await.expect_err("write after drop must fail");
            assert!(
                err == "HTTP client disconnected" || err.starts_with("HTTP connection ended: "),
                "{err}"
            );
            assert_healthy(&server, port, "/after-sse").await;
        });

        // 3. Stream idle timeout closes an abandoned stream.
        let mut idle_timeouts = fast_timeouts();
        idle_timeouts.response = Duration::from_millis(80);
        with_server(idle_timeouts, |server, port| async move {
            let client = thread::spawn(move || {
                let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
                stream.set_read_timeout(Some(TEST_WAIT)).unwrap();
                stream.write_all(b"GET /idle-sse HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").unwrap();
                let mut out = Vec::new();
                let _ = stream.read_to_end(&mut out);
                out
            });
            let req = server.next().await.expect("next ok").expect("live request");
            let outcome = req.outcome.clone();
            let stream = req
                .exchange
                .start_stream(reply_head(200, vec![]).unwrap())
                .await
                .unwrap();
            assert!(outcome.wait_disconnect().await);
            assert_eq!(stream.close().await.unwrap_err(), "HTTP stream idle timed out");
            let _ = smol::unblock(move || client.join().unwrap()).await;
        });

        // 4. Stalled stream write rejects blocked write() and close() via write_deadline.
        smol::block_on(async {
            let mut timeouts = fast_timeouts();
            timeouts.write = Duration::from_millis(80);
            let (tx, rx) = async_channel::bounded(1);
            let io = StalledWriteIo {
                input: b"GET /stall-sse HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
                offset: 0,
            };
            let ex = Executor::new();
            let conn_task = ex.spawn(serve_stream(io, "127.0.0.1".into(), None, false, tx, timeouts));
            let (write_result, close_result, disconnected) = ex
                .run(async {
                    let req = rx.recv().await.expect("pending request");
                    let outcome = req.outcome.clone();
                    let stream = req
                        .exchange
                        .start_stream(reply_head(200, vec![]).unwrap())
                        .await
                        .unwrap();
                    // Fill Hyper's 16 KiB write buffer and the 1-slot chunk channel, then
                    // assert the next write blocks until write_deadline aborts the stream.
                    stream.write(vec![b'a'; 32 * 1024]).await.unwrap();
                    stream.write(vec![b'b'; 32 * 1024]).await.unwrap();
                    let write_result = stream.write(b"data: blocked\n\n".to_vec()).await;
                    let close_result = stream.close().await;
                    let disconnected = outcome.wait_disconnect().await;
                    (write_result, close_result, disconnected)
                })
                .await;
            assert_eq!(write_result, Err("HTTP response write timed out".to_owned()));
            assert_eq!(close_result, Err("HTTP response write timed out".to_owned()));
            assert!(disconnected);
            assert_eq!(conn_task.await, Err("HTTP response write timed out".to_owned()));
        });
    }

    fn serve_stalled(input: &'static [u8]) -> (Result<(), String>, bool) {
        smol::block_on(async {
            let mut timeouts = fast_timeouts();
            timeouts.write = Duration::from_millis(80);
            let (tx, rx) = async_channel::bounded(1);
            let outcome =
                serve_stream(StalledWriteIo { input, offset: 0 }, "127.0.0.1".into(), None, false, tx, timeouts)
                    .await;
            (outcome, rx.try_recv().is_ok())
        })
    }

    #[test]
    fn auto_error_responses_are_bounded_by_write_timeout() {
        for (label, input) in [
            ("malformed request", b"NOT A REQUEST\r\n\r\n".as_slice()),
            ("oversized request", b"POST /big HTTP/1.1\r\nHost: localhost\r\nContent-Length: 2000000\r\nConnection: close\r\n\r\n".as_slice()),
        ] {
            let (outcome, reached_mod) = serve_stalled(input);
            assert_eq!(outcome, Err("HTTP response write timed out".to_owned()), "{label}");
            assert!(!reached_mod, "{label} must not reach the mod");
        }
    }

    #[test]
    fn respond_after_the_connection_closed_waits_for_its_late_cause() {
        smol::block_on(async {
            let ex = Executor::new();
            ex.run(async {
                let (reply_tx, reply_rx) = async_channel::bounded(1);
                let (writer, outcome) = OutcomeWriter::new();
                drop(reply_rx);
                let exchange = RequestExchange {
                    reply: reply_tx,
                    outcome,
                };
                let responding = ex.spawn(
                    exchange.respond(reply_head(200, vec![]).unwrap(), b"late".to_vec()),
                );
                Timer::after(Duration::from_millis(20)).await;
                assert!(!responding.is_finished(), "respond must wait for the cause");
                writer.finish(Err("HTTP client disconnected".into()));
                assert_eq!(responding.await, Err("HTTP client disconnected".to_owned()));

                let (reply_tx, reply_rx) = async_channel::bounded(1);
                let (writer, outcome) = OutcomeWriter::new();
                drop(reply_rx);
                let exchange = RequestExchange {
                    reply: reply_tx,
                    outcome,
                };
                drop(writer);
                assert_eq!(
                    exchange
                        .respond(reply_head(200, vec![]).unwrap(), b"late".to_vec())
                        .await,
                    Err("HTTP request is no longer open".to_owned())
                );
            })
            .await;
        });
    }

    #[test]
    fn client_disconnect_rejects_respond_and_keeps_listener_alive() {
        with_server(fast_timeouts(), |server, port| async move {
            let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
            stream
                .write_all(b"GET /disconnect HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
                .unwrap();

            let request = server.next().await.expect("next ok").expect("live request");
            assert_eq!(request.path, "/disconnect");
            drop(stream);

            assert!(request.outcome.wait_disconnect().await, "disconnect must wake wait_disconnect");
            let message = request
                .exchange
                .respond(reply_head(200, vec![]).unwrap(), b"late".to_vec())
                .await
                .expect_err("respond after disconnect must fail");
            assert!(
                message == "HTTP client disconnected"
                    || message.starts_with("HTTP connection ended: "),
                "disconnect must report its cause: {message}"
            );

            assert_healthy(&server, port, "/still-alive").await;
        });
    }

    #[test]
    fn graceful_drain_lets_inflight_request_finish_before_closing() {
        smol::block_on(async {
            let runtime_id = 0xfeed_faceusize;
            let meta = ListenerMeta {
                runtime_id,
                application: "drain-mod".into(),
                allow_cross_origin: false,
            };
            let (server, actor) =
                bind_with_timeouts(IpAddr::V4(Ipv4Addr::LOCALHOST), 0, fast_timeouts(), meta)
                    .expect("bind loopback");
            let port = server.port;
            let ex = Executor::new();
            let actor_task = ex.spawn(actor.run());

            ex.run(async {
                let client = thread::spawn(move || {
                    raw_request(port, "GET /drain HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
                });
                let request = server.next().await.expect("next ok").expect("live request");

                let listed = active_listeners_for_runtime(runtime_id);
                assert_eq!(listed.len(), 1);
                assert_eq!(listed[0].application, "drain-mod");
                assert_eq!(listed[0].port, port);
                assert_eq!(listed[0].active_connections, 1);

                // Queue a second request that the mod has not pulled yet; stop()
                // must answer it 503 immediately instead of stalling drain.
                let queued_client = thread::spawn(move || {
                    raw_request(port, "GET /queued HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
                });
                let deadline = Instant::now() + TEST_WAIT;
                while active_listeners_for_runtime(runtime_id)[0].active_connections < 2 {
                    assert!(Instant::now() < deadline, "queued request never arrived");
                    Timer::after(Duration::from_millis(5)).await;
                }

                server.stop(Duration::from_millis(500));
                let queued_resp = smol::unblock(move || queued_client.join().unwrap()).await;
                assert!(queued_resp.starts_with("HTTP/1.1 503"), "un-pulled request must get 503: {queued_resp:?}");

                let closing = ex.spawn({
                    let server = server.clone();
                    async move { server.closed().await }
                });
                Timer::after(Duration::from_millis(30)).await;
                assert!(!closing.is_finished(), "drain must wait for active request");
                request
                    .exchange
                    .respond(reply_head(200, vec![]).unwrap(), b"drained-ok".to_vec())
                    .await
                    .unwrap();
                closing.await;
                let resp = smol::unblock(move || client.join().unwrap()).await;
                assert!(resp.starts_with("HTTP/1.1 200") && resp.contains("drained-ok"), "{resp}");
            })
            .await;

            actor_task.await;
            assert!(active_listeners_for_runtime(runtime_id).is_empty());
        });
    }

    #[test]
    fn accept_failure_rejects_next_and_retains_failure_state() {
        smol::block_on(async {
            let (accept_tx, accept_rx) = async_channel::bounded(4);
            let (server, actor) = from_listener(
                0,
                None,
                Listener::Mock(accept_rx),
                fast_timeouts(),
                ListenerMeta::default(),
            );
            let ex = Executor::new();
            let actor_task = ex.spawn(actor.run());

            ex.run(async {
                accept_tx
                    .send(Err(io::Error::new(io::ErrorKind::ConnectionAborted, "reset before accept")))
                    .await
                    .unwrap();
                accept_tx
                    .send(Err(io::Error::other("simulated emfile")))
                    .await
                    .unwrap();

                let err = server.next().await.err().expect("fatal accept must reject");
                assert!(err.contains("http.accept: simulated emfile"), "{err}");
                assert_eq!(server.next().await.err(), Some(err.clone()));

                server.stop(Duration::ZERO);
                server.stop(Duration::ZERO);
                server.closed().await;
                server.closed().await;
                assert_eq!(server.next().await.err(), Some(err));
            })
            .await;

            actor_task.await;
        });
    }

    #[test]
    fn explicit_close_returns_none_while_unexpected_actor_drop_rejects() {
        smol::block_on(async {
            let (server, actor) = bind_with_timeouts(
                IpAddr::V4(Ipv4Addr::LOCALHOST),
                0,
                fast_timeouts(),
                ListenerMeta::default(),
            )
            .expect("bind loopback");
            let ex = Executor::new();
            let actor_task = ex.spawn(actor.run());
            ex.run(async {
                let pending = ex.spawn({
                    let server = server.clone();
                    async move { server.next().await }
                });
                Timer::after(Duration::from_millis(10)).await;
                server.stop(Duration::ZERO);
                server.stop(Duration::ZERO);
                server.closed().await;
                server.closed().await;
                assert!(pending.await.expect("intentional close ok").is_none());
                assert!(server.next().await.expect("subsequent next ok").is_none());
            })
            .await;
            actor_task.await;
        });

        let (server, actor) = bind_with_timeouts(
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            0,
            fast_timeouts(),
            ListenerMeta::default(),
        )
        .expect("bind loopback");
        drop(actor);
        smol::block_on(async {
            let err = server
                .next()
                .await
                .err()
                .expect("unexpected actor drop must not return Ok(None)");
            assert!(err.contains("stopped unexpectedly"), "{err}");
            assert_eq!(server.next().await.err(), Some(err));
        });
    }

    #[test]
    fn bind_waits_for_closing_listener_on_same_port() {
        smol::block_on(async {
            let (server, actor) = bind_with_timeouts(
                IpAddr::V4(Ipv4Addr::LOCALHOST),
                0,
                fast_timeouts(),
                ListenerMeta::default(),
            )
            .expect("bind loopback");
            let port = server.port;
            server.note_closing();
            let ex = Executor::new();
            let release = ex.spawn(async move {
                Timer::after(Duration::from_millis(30)).await;
                drop(actor);
            });
            let rebound = ex
                .run(async { bind(IpAddr::V4(Ipv4Addr::LOCALHOST), port, ListenerMeta::default()).await })
                .await;
            release.await;
            let (replacement, replacement_actor) = rebound.expect("rebind after closing listener");
            assert_eq!(replacement.port, port);
            drop(replacement_actor);
        });
    }

    #[test]
    fn bounded_concurrency_serves_four_independently_and_releases_on_drop() {
        with_server(fast_timeouts(), |server, port| async move {
            let mut clients = Vec::new();
            for i in 0..4 {
                let path = format!("/slot-{i}");
                let req_path = path.clone();
                clients.push((
                    path,
                    thread::spawn(move || {
                        raw_request(
                            port,
                            &format!("GET {req_path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"),
                        )
                    }),
                ));
            }

            let mut held = Vec::new();
            for _ in 0..4 {
                held.push(server.next().await.expect("next ok").expect("live request"));
            }

            let fifth = thread::spawn(move || {
                raw_request(port, "GET /slot-4 HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            });
            let early = future::race(
                async { Some(server.next().await) },
                async {
                    Timer::after(Duration::from_millis(50)).await;
                    None
                },
            )
            .await;
            assert!(early.is_none(), "5th connection must wait while 4 slots are busy");

            let dropped = held.remove(0);
            let dropped_path = dropped.path.clone();
            drop(dropped);

            let fifth_req = server.next().await.expect("next ok").expect("fifth request");
            assert_eq!(fifth_req.path, "/slot-4");
            fifth_req
                .exchange
                .respond(reply_head(200, vec![]).unwrap(), b"answered:/slot-4".to_vec())
                .await
                .unwrap();

            for req in held {
                let path = req.path.clone();
                req.exchange
                    .respond(reply_head(200, vec![]).unwrap(), format!("answered:{path}").into_bytes())
                    .await
                    .unwrap();
            }

            for (path, client) in clients {
                let resp = smol::unblock(move || client.join().unwrap()).await;
                if path == dropped_path {
                    assert!(resp.starts_with("HTTP/1.1 503"), "expected 503 for {path}: {resp:?}");
                } else {
                    assert!(resp.starts_with("HTTP/1.1 200") && resp.contains(&format!("answered:{path}")), "{path}: {resp}");
                }
            }
            let fifth_resp = smol::unblock(move || fifth.join().unwrap()).await;
            assert!(fifth_resp.starts_with("HTTP/1.1 200") && fifth_resp.contains("answered:/slot-4"), "{fifth_resp}");
        });
    }
}
