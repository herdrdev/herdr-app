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
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll},
    time::{Duration, Instant},
};

use async_channel::{Receiver, Sender};
use http_body_util::{BodyExt, Full, LengthLimitError, Limited};
use hyper::{
    Request, Response, StatusCode,
    body::{Body, Bytes, Incoming},
    header::{self, HeaderName, HeaderValue},
    rt::{Read, ReadBufCursor, Sleep, Timer as HyperTimer, Write},
    server::conn::http1,
    service::service_fn,
};
use smol::{
    Async, Executor, Task, Timer, future,
    io::{AsyncRead, AsyncWrite},
};

const BODY_LIMIT: usize = 1024 * 1024;
const HEADER_LIMIT: usize = 16 * 1024;
const MAX_HEADERS: usize = 64;
const DEFAULT_MAX_CONCURRENT_CONNECTIONS: usize = 4;
const DEFAULT_INCOMING_QUEUE_CAPACITY: usize = 4;
const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(10);
const BODY_READ_TIMEOUT: Duration = Duration::from_secs(10);
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(120);
const RESPONSE_WRITE_TIMEOUT: Duration = Duration::from_secs(10);

type Reply = Response<Full<Bytes>>;

#[derive(Clone, Copy, Debug)]
struct Config {
    max_concurrent_connections: usize,
    incoming_queue_capacity: usize,
    header_read_timeout: Duration,
    body_read_timeout: Duration,
    response_timeout: Duration,
    write_timeout: Duration,
    hard_cap: Option<Duration>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            max_concurrent_connections: DEFAULT_MAX_CONCURRENT_CONNECTIONS,
            incoming_queue_capacity: DEFAULT_INCOMING_QUEUE_CAPACITY,
            header_read_timeout: HEADER_READ_TIMEOUT,
            body_read_timeout: BODY_READ_TIMEOUT,
            response_timeout: RESPONSE_TIMEOUT,
            write_timeout: RESPONSE_WRITE_TIMEOUT,
            hard_cap: None,
        }
    }
}

impl Config {
    fn effective_hard_cap(self) -> Duration {
        self.hard_cap.unwrap_or_else(|| {
            let receive = self.header_read_timeout.max(self.body_read_timeout);
            let sum = receive
                .saturating_add(self.response_timeout)
                .saturating_add(self.write_timeout);
            let slack = (sum / 10).clamp(Duration::from_millis(25), Duration::from_secs(5));
            sum.saturating_add(slack)
        })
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

pub(super) struct PendingRequest {
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
    pub exchange: RequestExchange,
}

/// The mod's side of one request: hand over the reply, learn how delivery
/// ended. Single-use; the connection task owns the other ends.
pub(super) struct RequestExchange {
    reply: Sender<Reply>,
    completion: Receiver<Result<(), String>>,
}

impl RequestExchange {
    fn is_open(&self) -> bool {
        !self.reply.is_closed()
    }

    /// Resolves once the connection has delivered the reply or failed.
    /// If the connection stopped taking replies, wait for the reason it
    /// posts; that wait ends when the connection task finishes, since it
    /// holds every completion sender.
    pub async fn respond(self, reply: Reply) -> Result<(), String> {
        let delivered = self.reply.send(reply).await.is_ok();
        drop(self.reply);
        match (delivered, self.completion.recv().await) {
            (true, Ok(outcome)) => outcome,
            (true, Err(_)) => Err("HTTP listener closed".to_owned()),
            (false, Ok(Err(cause))) => Err(cause),
            (false, _) => Err("HTTP request is no longer open".to_owned()),
        }
    }
}

#[derive(Clone)]
pub(super) struct Server {
    pub port: u16,
    requests: Receiver<PendingRequest>,
    stop: Sender<()>,
    done: Receiver<()>,
    lifecycle: Arc<Mutex<Lifecycle>>,
}

impl Server {
    pub async fn next(&self) -> Result<Option<PendingRequest>, String> {
        loop {
            match self.lifecycle_state() {
                Lifecycle::Closed => return Ok(None),
                Lifecycle::Failed(error) => return Err(error),
                Lifecycle::Running => {}
            }
            match self.requests.recv().await {
                Ok(request) => {
                    match self.lifecycle_state() {
                        Lifecycle::Closed => return Ok(None),
                        Lifecycle::Failed(error) => return Err(error),
                        Lifecycle::Running => {}
                    }
                    if request.exchange.is_open() {
                        return Ok(Some(request));
                    }
                }
                Err(_) => {
                    return match self.lifecycle_state() {
                        Lifecycle::Closed => Ok(None),
                        Lifecycle::Failed(error) => Err(error),
                        Lifecycle::Running => {
                            Err("HTTP listener stopped unexpectedly".to_owned())
                        }
                    };
                }
            }
        }
    }

    pub fn stop(&self) {
        let mut state = lock_lifecycle(&self.lifecycle);
        if matches!(*state, Lifecycle::Running) {
            *state = Lifecycle::Closed;
        }
        drop(state);
        self.stop.close();
        self.requests.close();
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
    Mock(Receiver<io::Result<Async<TcpStream>>>),
}

impl Listener {
    async fn accept(&self) -> io::Result<Async<TcpStream>> {
        match self {
            Listener::Tcp(listener) => listener.accept().await.map(|(stream, _)| stream),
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
    requests: Sender<PendingRequest>,
    stop: Receiver<()>,
    done: Sender<()>,
    lifecycle: Arc<Mutex<Lifecycle>>,
    config: Config,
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
        self.record_failure("HTTP listener stopped unexpectedly".to_owned());
        self.stop.close();
        self.requests.close();
        self.done.close();
    }
}

/// No wildcard or public binding. A trusted mod must select a specific LAN IP.
pub(super) fn allowed_host(host: IpAddr) -> bool {
    host.is_loopback() || matches!(host, IpAddr::V4(ip) if ip.is_private())
}

pub(super) fn bind(host: IpAddr, port: u16) -> Result<(Server, Actor), String> {
    bind_with_config(host, port, Config::default())
}

fn bind_with_config(host: IpAddr, port: u16, config: Config) -> Result<(Server, Actor), String> {
    if !allowed_host(host) {
        return Err("http.listen requires a loopback or private IPv4 address".into());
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
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let listener = Async::new(listener).map_err(|e| e.to_string())?;
    Ok(from_listener(port, Listener::Tcp(listener), config))
}

fn from_listener(port: u16, listener: Listener, config: Config) -> (Server, Actor) {
    let queue_capacity = config.incoming_queue_capacity.max(1);
    let (requests, incoming) = async_channel::bounded(queue_capacity);
    let (stop, stopped) = async_channel::bounded(1);
    let (done, closed) = async_channel::bounded(1);
    let lifecycle = Arc::new(Mutex::new(Lifecycle::Running));
    (
        Server {
            port,
            requests: incoming,
            stop,
            done: closed,
            lifecycle: Arc::clone(&lifecycle),
        },
        Actor {
            listener: Some(listener),
            requests,
            stop: stopped,
            done,
            lifecycle,
            config,
        },
    )
}

struct SlotGuard {
    slot: usize,
    free: Sender<usize>,
}

impl Drop for SlotGuard {
    fn drop(&mut self) {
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
    /// state for `Server::next()` so the actor task completes without an
    /// unobserved rejection.
    pub async fn run(self) -> Result<(), String> {
        // Drop order is load-bearing for both explicit close and external
        // view/generation cancellation:
        // 1. `accept` future drops its `slots` (`Vec<Option<Task<()>>>`),
        //    cancelling every active connection task.
        // 2. `executor` drops and drains queued runnables, synchronously
        //    dropping every connection future and its `TcpStream`.
        // 3. `self` (`Actor`) drops, releasing the listening socket and then
        //    closing `requests` and `done`.
        let executor = Executor::new();
        let stop = self.stop.clone();
        let stop_wait = async move {
            let _ = stop.recv().await;
        };
        let accept_loop = self.accept(&executor);
        executor.run(future::or(stop_wait, accept_loop)).await;
        drop(executor);
        drop(self);
        Ok(())
    }

    async fn accept(&self, executor: &Executor<'_>) {
        let listener = self.listener.as_ref().expect("listener owned by actor");
        let max_connections = self.config.max_concurrent_connections.max(1);
        let mut slots: Vec<Option<Task<()>>> = (0..max_connections).map(|_| None).collect();
        let (free_tx, free_rx) = async_channel::bounded::<usize>(max_connections);
        for slot in 0..max_connections {
            let _ = free_tx.try_send(slot);
        }

        loop {
            let Ok(slot) = free_rx.recv().await else {
                break;
            };
            slots[slot] = None;

            if self.is_stopped() {
                break;
            }

            let stream = match listener.accept().await {
                Ok(stream) => stream,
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

            let requests = self.requests.clone();
            let config = self.config;
            let guard = SlotGuard {
                slot,
                free: free_tx.clone(),
            };
            slots[slot] = Some(executor.spawn(async move {
                let _guard = guard;
                let _ = serve_stream(Io(stream), requests, config).await;
            }));
        }
    }
}

async fn serve_stream<I>(
    io: I,
    requests: Sender<PendingRequest>,
    config: Config,
) -> Result<(), String>
where
    I: Read + Write + Unpin,
{
    let accepted_at = Instant::now();
    let (done, completion) = async_channel::bounded::<Result<(), String>>(1);
    let (write_started, write_started_rx) = async_channel::bounded::<()>(1);
    let write_phase = Arc::new(WritePhase {
        entered: AtomicBool::new(false),
        started: write_started,
    });
    let mod_reply_accepted = Arc::new(AtomicBool::new(false));
    let io = TrackedIo {
        inner: io,
        write_phase: Arc::clone(&write_phase),
    };

    let connection = {
        let done = done.clone();
        let mod_reply_accepted = Arc::clone(&mod_reply_accepted);
        async move {
            let service = service_fn(move |request| {
                write_phase.enter_service();
                let write_phase = Arc::clone(&write_phase);
                let handled = handle(
                    request,
                    requests.clone(),
                    done.clone(),
                    completion.clone(),
                    Arc::clone(&mod_reply_accepted),
                    accepted_at,
                    config,
                );
                async move {
                    let response = handled.await;
                    // Whatever `handle` chose, Hyper writes it next.
                    write_phase.start();
                    response
                }
            });
            http1::Builder::new()
                .timer(SmolTimer)
                .keep_alive(false)
                .max_buf_size(HEADER_LIMIT)
                .max_headers(MAX_HEADERS)
                .header_read_timeout(config.header_read_timeout)
                .serve_connection(io, service)
                .await
                .map_err(|error| format!("HTTP connection ended: {error}"))
        }
    };

    let write_deadline = async move {
        if write_started_rx.recv().await.is_ok() {
            Timer::after(config.write_timeout).await;
            Err("HTTP response write timed out".to_owned())
        } else {
            future::pending::<Result<(), String>>().await
        }
    };

    let hard_cap = async move {
        Timer::after(config.effective_hard_cap()).await;
        Err("HTTP connection timed out".to_owned())
    };

    let outcome = future::race(connection, future::race(write_deadline, hard_cap)).await;
    let completion_outcome = match &outcome {
        Ok(()) if mod_reply_accepted.load(Ordering::Acquire) => Ok(()),
        // Hyper ended cleanly before the mod's reply: the client hung up.
        Ok(()) => Err("HTTP client disconnected".to_owned()),
        Err(error) => Err(error.clone()),
    };
    let _ = done.try_send(completion_outcome);
    outcome
}

fn simple(status: StatusCode) -> Reply {
    Response::builder()
        .status(status)
        .body(Full::new(Bytes::new()))
        .expect("valid status")
}

/// Arms the connection's write deadline once, when a response begins.
/// Before the service runs, Hyper writes only its own error responses
/// (malformed request, oversized head); after, the service wrapper arms
/// it once `handle` has chosen a response. Writes during the service,
/// such as `100 Continue`, do not arm it.
struct WritePhase {
    entered: AtomicBool,
    started: Sender<()>,
}

impl WritePhase {
    fn enter_service(&self) {
        self.entered.store(true, Ordering::Release);
    }

    fn start(&self) {
        let _ = self.started.try_send(());
    }

    fn observe_write(&self) {
        if !self.entered.load(Ordering::Acquire) {
            self.start();
        }
    }
}

enum BodyReadOutcome {
    Done(Result<Bytes, Box<dyn std::error::Error + Send + Sync>>),
    TimedOut,
}

enum ModReplyOutcome {
    Reply(Reply),
    ListenerClosed,
    Dropped,
    TimedOut,
}

async fn handle(
    request: Request<Incoming>,
    requests: Sender<PendingRequest>,
    done: Sender<Result<(), String>>,
    completion: Receiver<Result<(), String>>,
    mod_reply_accepted: Arc<AtomicBool>,
    accepted_at: Instant,
    config: Config,
) -> Result<Reply, Infallible> {
    let (parts, body) = request.into_parts();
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
    // within 10s, while tests can tighten `body_read_timeout` independently.
    let body_deadline = (accepted_at + config.header_read_timeout)
        .min(Instant::now() + config.body_read_timeout);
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

    let (reply, response) = async_channel::bounded(1);
    let pending = PendingRequest {
        method: parts.method.to_string(),
        path: parts
            .uri
            .path_and_query()
            .map(|p| p.as_str())
            .unwrap_or("/")
            .to_owned(),
        headers,
        body,
        exchange: RequestExchange { reply, completion },
    };

    let wait_for_reply = async {
        if requests.send(pending).await.is_err() {
            return ModReplyOutcome::ListenerClosed;
        }
        match response.recv().await {
            Ok(reply) => ModReplyOutcome::Reply(reply),
            Err(_) => ModReplyOutcome::Dropped,
        }
    };
    let response_timeout = async {
        Timer::after(config.response_timeout).await;
        ModReplyOutcome::TimedOut
    };

    match future::race(wait_for_reply, response_timeout).await {
        ModReplyOutcome::Reply(reply) => {
            mod_reply_accepted.store(true, Ordering::Release);
            Ok(reply)
        }
        ModReplyOutcome::ListenerClosed => {
            let _ = done.try_send(Err("HTTP listener closed".to_owned()));
            response.close();
            Ok(simple(StatusCode::SERVICE_UNAVAILABLE))
        }
        ModReplyOutcome::Dropped => {
            let _ = done.try_send(Err("HTTP request was not answered".to_owned()));
            response.close();
            Ok(simple(StatusCode::SERVICE_UNAVAILABLE))
        }
        ModReplyOutcome::TimedOut => {
            let _ = done.try_send(Err("HTTP response timed out".to_owned()));
            response.close();
            Ok(simple(StatusCode::GATEWAY_TIMEOUT))
        }
    }
}

pub(super) fn reply(
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
) -> Result<Reply, String> {
    if !(200..=599).contains(&status) {
        return Err("http.respond requires status 200–599".into());
    }
    if body.len() > BODY_LIMIT {
        return Err("http.respond body exceeds 1 MiB".into());
    }
    if headers
        .iter()
        .map(|(k, v)| k.len() + v.len())
        .sum::<usize>()
        > HEADER_LIMIT
    {
        return Err("http.respond headers exceed 16 KiB".into());
    }
    let mut response = Response::builder().status(status);
    for (name, value) in headers {
        let name =
            HeaderName::from_bytes(name.as_bytes()).map_err(|_| "invalid response header name")?;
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
        let value = HeaderValue::from_str(&value).map_err(|_| "invalid response header value")?;
        response = response.header(name, value);
    }
    response
        .body(Full::new(Bytes::from(body)))
        .map_err(|e| e.to_string())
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
        self.write_phase.observe_write();
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// The shell already uses smol for network I/O; adapt Hyper's own IO traits
/// without pulling Tokio into the mod executor or writing an HTTP parser.
struct Io(Async<TcpStream>);
impl Read for Io {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        mut buf: ReadBufCursor<'_>,
    ) -> Poll<io::Result<()>> {
        let mut scratch = [0u8; 8192];
        let len = buf.remaining().min(scratch.len());
        match Pin::new(&mut self.get_mut().0).poll_read(cx, &mut scratch[..len]) {
            Poll::Ready(Ok(n)) => {
                buf.put_slice(&scratch[..n]);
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
        Pin::new(&mut self.get_mut().0).poll_write(cx, buf)
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().0).poll_flush(cx)
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().0).poll_close(cx)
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

    fn fast_config() -> Config {
        Config {
            max_concurrent_connections: 4,
            incoming_queue_capacity: 4,
            header_read_timeout: Duration::from_secs(4),
            body_read_timeout: Duration::from_secs(4),
            response_timeout: Duration::from_secs(4),
            write_timeout: Duration::from_secs(4),
            hard_cap: None,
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

    #[test]
    fn allowed_host_and_reply_limits() {
        let host_cases = [
            // Allowed: IPv4/IPv6 loopback and RFC 1918 private IPv4
            ("127.0.0.1", true), ("127.0.0.2", true), ("127.255.255.254", true), ("::1", true),
            ("10.0.0.1", true), ("10.255.255.254", true),
            ("172.16.0.1", true), ("172.31.255.254", true),
            ("192.168.0.1", true), ("192.168.1.42", true),
            // Denied: wildcard, public/boundary/special IPv4, non-loopback IPv6 (public/ULA/link-local/multicast/v4-mapped)
            ("0.0.0.0", false), ("::", false),
            ("1.1.1.1", false), ("8.8.8.8", false), ("9.255.255.255", false), ("11.0.0.1", false),
            ("172.15.255.255", false), ("172.32.0.1", false), ("192.167.255.255", false), ("192.169.0.1", false),
            ("169.254.1.1", false), ("100.64.0.1", false), ("224.0.0.1", false), ("255.255.255.255", false),
            ("2001:db8::1", false), ("2606:4700:4700::1111", false), ("fc00::1", false), ("fd12:3456:789a::1", false),
            ("fe80::1", false), ("ff02::1", false), ("::ffff:127.0.0.1", false), ("::ffff:192.168.1.1", false),
        ];
        for (addr, expected) in host_cases {
            let ip: IpAddr = addr.parse().unwrap();
            assert_eq!(allowed_host(ip), expected, "allowed_host({addr})");
        }
        for host in ["0.0.0.0", "::", "8.8.8.8", "fd00::1"] {
            assert_eq!(
                bind_with_config(host.parse().unwrap(), 0, fast_config()).err(),
                Some("http.listen requires a loopback or private IPv4 address".into()),
            );
        }

        // Reply status, body, header size, framing, and validity limits
        for status in [200, 204, 599] {
            assert_eq!(reply(status, vec![], String::new()).unwrap().status().as_u16(), status);
        }
        for status in [0, 100, 199, 600, 999] {
            assert_eq!(reply(status, vec![], String::new()).unwrap_err(), "http.respond requires status 200–599");
        }
        assert!(reply(200, vec![], "a".repeat(BODY_LIMIT)).is_ok());
        assert_eq!(reply(200, vec![], "a".repeat(BODY_LIMIT + 1)).unwrap_err(), "http.respond body exceeds 1 MiB");

        let half = HEADER_LIMIT / 2;
        assert!(reply(200, vec![("x-pad".into(), "v".repeat(HEADER_LIMIT - 5))], String::new()).is_ok());
        assert!(reply(200, vec![("x-a".into(), "v".repeat(half - 3)), ("x-b".into(), "v".repeat(HEADER_LIMIT - half - 3))], String::new()).is_ok());
        for over in [
            vec![("x-pad".into(), "v".repeat(HEADER_LIMIT - 4))],
            vec![("x-a".into(), "v".repeat(half - 3)), ("x-b".into(), "v".repeat(HEADER_LIMIT - half - 2))],
        ] {
            assert_eq!(reply(200, over, String::new()).unwrap_err(), "http.respond headers exceed 16 KiB");
        }
        for name in ["Content-Length", "content-length", "Transfer-Encoding", "transfer-encoding", "Connection", "CONNECTION", "Upgrade", "upgrade"] {
            assert_eq!(reply(200, vec![(name.into(), "v".into())], String::new()).unwrap_err(), "http.respond cannot set a framing header");
        }
        for name in ["", "bad header", "x-bad\r\n", "bad:name"] {
            assert_eq!(reply(200, vec![(name.into(), "ok".into())], String::new()).unwrap_err(), "invalid response header name");
        }
        for value in ["ok\r\nX-Injected: 1", "has\nnewline", "nul\0byte", "del\x7fchar"] {
            assert_eq!(reply(200, vec![("x-test".into(), value.into())], String::new()).unwrap_err(), "invalid response header value");
        }
        let ok = reply(201, vec![("Content-Type".into(), "text/plain".into()), ("X-Custom".into(), "v".into())], "hi".into()).unwrap();
        assert_eq!(ok.status(), StatusCode::CREATED);
        assert_eq!(ok.headers().get("content-type").unwrap(), "text/plain");
        assert_eq!(ok.headers().get("x-custom").unwrap(), "v");
    }

    #[test]
    fn chunked_oversized_body_returns_413_and_non_utf8_body_returns_400() {
        smol::block_on(async {
            let (server, actor) =
                bind_with_config(IpAddr::V4(Ipv4Addr::LOCALHOST), 0, fast_config())
                    .expect("bind loopback");
            let port = server.port;
            let ex = Executor::new();
            let actor_task = ex.spawn(actor.run());

            ex.run(async {
                // Chunked >1MiB has no Content-Length, exercising Limited -> 413.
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

                // Non-UTF8 body -> 400.
                let bad_utf8 = thread::spawn(move || {
                    raw_request_bytes(
                        port,
                        b"POST /bad-utf8 HTTP/1.1\r\nHost: localhost\r\nContent-Length: 4\r\nConnection: close\r\n\r\n\xff\xfe\xfd\x80",
                    )
                });
                let resp = smol::unblock(move || bad_utf8.join().unwrap()).await;
                assert!(resp.starts_with("HTTP/1.1 400"), "expected 400, got: {resp:?}");

                // Neither reached server.next() and listener remains healthy.
                let ok_client = thread::spawn(move || {
                    raw_request(port, "GET /after-rejected HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
                });
                let req = server.next().await.expect("next ok").expect("live request");
                assert_eq!(req.path, "/after-rejected");
                req.exchange.respond(reply(200, vec![], "ok".into()).unwrap()).await.unwrap();
                let resp = smol::unblock(move || ok_client.join().unwrap()).await;
                assert!(resp.starts_with("HTTP/1.1 200") && resp.contains("ok"), "{resp}");

                server.stop();
                server.closed().await;
            })
            .await;

            assert_eq!(actor_task.await, Ok(()));
        });
    }

    #[test]
    fn slow_header_times_out_without_killing_listener() {
        smol::block_on(async {
            let mut config = fast_config();
            config.header_read_timeout = Duration::from_millis(80);
            let (tx, rx) = async_channel::bounded(1);
            let err = serve_stream(
                StalledWriteIo { input: b"GET /slow HTTP/1.1\r\nHost: localhost\r\n", offset: 0 },
                tx,
                config,
            )
            .await
            .expect_err("slow header must fail");
            assert!(err.starts_with("HTTP connection ended:") && err.contains("timeout"), "{err}");
            assert!(rx.try_recv().is_err(), "slow header must not reach the mod");

            let (server, actor) = bind_with_config(IpAddr::V4(Ipv4Addr::LOCALHOST), 0, config)
                .expect("bind loopback");
            let port = server.port;
            let ex = Executor::new();
            let actor_task = ex.spawn(actor.run());

            ex.run(async {
                let slow_client = thread::spawn(move || {
                    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
                    stream.set_read_timeout(Some(TEST_WAIT)).unwrap();
                    stream
                        .write_all(b"GET /slow HTTP/1.1\r\nHost: localhost\r\n")
                        .unwrap();
                    stream.read(&mut [0u8; 64])
                });

                let read = smol::unblock(move || slow_client.join().unwrap()).await;
                assert_closed(read, "slow header peer should be closed");

                let ok_client = thread::spawn(move || {
                    raw_request(
                        port,
                        "GET /after-slow-header HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
                    )
                });
                let request = server.next().await.expect("next ok").expect("live request");
                assert_eq!(request.path, "/after-slow-header");
                request
                    .exchange
                    .respond(reply(200, vec![], "ok".into()).unwrap())
                    .await
                    .unwrap();
                let response = smol::unblock(move || ok_client.join().unwrap()).await;
                assert!(response.starts_with("HTTP/1.1 200"), "{response}");

                server.stop();
                server.closed().await;
            })
            .await;

            assert_eq!(actor_task.await, Ok(()));
        });
    }

    #[test]
    fn slow_body_times_out_and_keeps_listener_healthy() {
        smol::block_on(async {
            let mut config = fast_config();
            config.body_read_timeout = Duration::from_millis(80);
            let (server, actor) = bind_with_config(IpAddr::V4(Ipv4Addr::LOCALHOST), 0, config)
                .expect("bind loopback");
            let port = server.port;
            let ex = Executor::new();
            let actor_task = ex.spawn(actor.run());

            ex.run(async {
                let slow_body_client = thread::spawn(move || {
                    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
                    stream.set_read_timeout(Some(TEST_WAIT)).unwrap();
                    stream
                        .write_all(
                            b"POST /slow-body HTTP/1.1\r\nHost: localhost\r\nContent-Length: 100\r\nConnection: close\r\n\r\npart",
                        )
                        .unwrap();
                    let mut buf = String::new();
                    let _ = stream.read_to_string(&mut buf);
                    buf
                });

                let response = smol::unblock(move || slow_body_client.join().unwrap()).await;
                assert!(
                    response.starts_with("HTTP/1.1 408"),
                    "expected 408 on slow body, got: {response:?}"
                );

                let ok_client = thread::spawn(move || {
                    raw_request(
                        port,
                        "GET /after-slow-body HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
                    )
                });
                let request = server.next().await.expect("next ok").expect("live request");
                assert_eq!(request.path, "/after-slow-body");
                request
                    .exchange
                    .respond(reply(200, vec![], "ok".into()).unwrap())
                    .await
                    .unwrap();
                let ok_response = smol::unblock(move || ok_client.join().unwrap()).await;
                assert!(ok_response.starts_with("HTTP/1.1 200"), "{ok_response}");

                server.stop();
                server.closed().await;
            })
            .await;

            assert_eq!(actor_task.await, Ok(()));
        });
    }

    #[test]
    fn late_mod_response_sends_504_and_rejects_late_reply() {
        smol::block_on(async {
            let mut config = fast_config();
            config.response_timeout = Duration::from_millis(80);
            let (server, actor) = bind_with_config(IpAddr::V4(Ipv4Addr::LOCALHOST), 0, config)
                .expect("bind loopback");
            let port = server.port;
            let ex = Executor::new();
            let actor_task = ex.spawn(actor.run());

            ex.run(async {
                let client = thread::spawn(move || {
                    raw_request(
                        port,
                        "GET /slow-mod HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
                    )
                });

                let request = server.next().await.expect("next ok").expect("live request");
                assert_eq!(request.path, "/slow-mod");

                let response = smol::unblock(move || client.join().unwrap()).await;
                assert!(
                    response.starts_with("HTTP/1.1 504"),
                    "expected 504 on mod response timeout, got: {response:?}"
                );

                // Late respond must reject with the exact response-timeout cause.
                let message = request
                    .exchange
                    .respond(reply(200, vec![], "too late".into()).unwrap())
                    .await
                    .expect_err("late respond must be Err");
                assert_eq!(message, "HTTP response timed out");

                // Listener remains healthy for subsequent requests.
                let ok_client = thread::spawn(move || {
                    raw_request(
                        port,
                        "GET /healthy HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
                    )
                });
                let next_req = server.next().await.expect("next ok").expect("live request");
                assert_eq!(next_req.path, "/healthy");
                next_req
                    .exchange
                    .respond(reply(200, vec![], "still-up".into()).unwrap())
                    .await
                    .unwrap();
                let ok_response = smol::unblock(move || ok_client.join().unwrap()).await;
                assert!(ok_response.contains("still-up"), "{ok_response}");

                server.stop();
                server.closed().await;
            })
            .await;

            assert_eq!(actor_task.await, Ok(()));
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
        fn poll_write(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            _buf: &[u8],
        ) -> Poll<io::Result<usize>> {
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
            let mut config = fast_config();
            config.write_timeout = Duration::from_millis(80);
            let (tx, rx) = async_channel::bounded(1);
            let io = StalledWriteIo {
                input: b"GET /stall HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
                offset: 0,
            };

            let ex = Executor::new();
            let conn_task = ex.spawn(serve_stream(io, tx, config));

            let completion = ex
                .run(async {
                    let request = rx.recv().await.expect("pending request");
                    assert_eq!(request.path, "/stall");
                    request
                        .exchange
                        .respond(reply(200, vec![], "payload".into()).unwrap())
                        .await
                })
                .await;

            assert_eq!(completion, Err("HTTP response write timed out".to_owned()));
            assert_eq!(conn_task.await, Err("HTTP response write timed out".to_owned()));
        });
    }

    /// Serves `input` over a peer that never accepts writes; returns the
    /// connection's outcome and whether a request reached the mod.
    fn serve_stalled(input: &'static [u8]) -> (Result<(), String>, bool) {
        smol::block_on(async {
            let mut config = fast_config();
            config.write_timeout = Duration::from_millis(80);
            let (tx, rx) = async_channel::bounded(1);
            let outcome = serve_stream(StalledWriteIo { input, offset: 0 }, tx, config).await;
            (outcome, rx.try_recv().is_ok())
        })
    }

    #[test]
    fn malformed_request_auto_response_is_bounded_by_write_timeout() {
        let (outcome, reached_mod) = serve_stalled(b"NOT A REQUEST\r\n\r\n");
        assert_eq!(outcome, Err("HTTP response write timed out".to_owned()));
        assert!(!reached_mod, "malformed request must not reach the mod");
    }

    #[test]
    fn early_413_delivery_is_bounded_by_write_timeout() {
        let (outcome, reached_mod) = serve_stalled(
            b"POST /big HTTP/1.1\r\nHost: localhost\r\nContent-Length: 2000000\r\nConnection: close\r\n\r\n",
        );
        assert_eq!(outcome, Err("HTTP response write timed out".to_owned()));
        assert!(!reached_mod, "oversized request must not reach the mod");
    }

    #[test]
    fn respond_after_the_connection_closed_waits_for_its_late_cause() {
        smol::block_on(async {
            let ex = Executor::new();
            ex.run(async {
                // The reply side is gone before the connection posts why.
                let (reply_tx, reply_rx) = async_channel::bounded(1);
                let (done, completion) = async_channel::bounded(1);
                drop(reply_rx);
                let exchange = RequestExchange {
                    reply: reply_tx,
                    completion,
                };
                let responding =
                    ex.spawn(exchange.respond(reply(200, vec![], "late".into()).unwrap()));
                Timer::after(Duration::from_millis(20)).await;
                assert!(!responding.is_finished(), "respond must wait for the cause");
                done.send(Err("HTTP client disconnected".into()))
                    .await
                    .unwrap();
                drop(done);
                assert_eq!(responding.await, Err("HTTP client disconnected".to_owned()));

                // Teardown without a cause falls back to the generic error.
                let (reply_tx, reply_rx) = async_channel::bounded(1);
                let (done, completion) = async_channel::bounded::<Result<(), String>>(1);
                drop(reply_rx);
                let exchange = RequestExchange {
                    reply: reply_tx,
                    completion,
                };
                drop(done);
                assert_eq!(
                    exchange
                        .respond(reply(200, vec![], "late".into()).unwrap())
                        .await,
                    Err("HTTP request is no longer open".to_owned())
                );
            })
            .await;
        });
    }

    #[test]
    fn client_disconnect_rejects_respond_and_keeps_listener_alive() {
        smol::block_on(async {
            let (server, actor) =
                bind_with_config(IpAddr::V4(Ipv4Addr::LOCALHOST), 0, fast_config())
                    .expect("bind loopback");
            let port = server.port;
            let ex = Executor::new();
            let actor_task = ex.spawn(actor.run());

            ex.run(async {
                let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
                stream
                    .write_all(
                        b"GET /disconnect HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
                    )
                    .unwrap();

                let request = server.next().await.expect("next ok").expect("live request");
                assert_eq!(request.path, "/disconnect");
                drop(stream);

                // Respond only once the connection stopped taking replies, so
                // the outcome can still be on its way when the send fails.
                let deadline = Instant::now() + TEST_WAIT;
                while request.exchange.is_open() {
                    assert!(Instant::now() < deadline, "disconnect was not noticed");
                    Timer::after(Duration::from_millis(5)).await;
                }
                let message = request
                    .exchange
                    .respond(reply(200, vec![], "late".into()).unwrap())
                    .await
                    .expect_err("respond after disconnect must fail");
                assert!(
                    message == "HTTP client disconnected"
                        || message.starts_with("HTTP connection ended: "),
                    "disconnect must report its cause: {message}"
                );

                let ok_client = thread::spawn(move || {
                    raw_request(
                        port,
                        "GET /still-alive HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
                    )
                });
                let next_req = server.next().await.expect("next ok").expect("live request");
                assert_eq!(next_req.path, "/still-alive");
                next_req
                    .exchange
                    .respond(reply(200, vec![], "alive".into()).unwrap())
                    .await
                    .unwrap();
                let response = smol::unblock(move || ok_client.join().unwrap()).await;
                assert!(response.contains("alive"), "{response}");

                server.stop();
                server.closed().await;
            })
            .await;

            assert_eq!(actor_task.await, Ok(()));
        });
    }

    #[test]
    fn accept_failure_rejects_next_retains_state_and_actor_completes_ok() {
        smol::block_on(async {
            let (accept_tx, accept_rx) = async_channel::bounded(4);
            let (server, actor) = from_listener(0, Listener::Mock(accept_rx), fast_config());
            let ex = Executor::new();
            let actor_task = ex.spawn(actor.run());

            ex.run(async {
                // Transient per-client accept error must not kill the listener.
                accept_tx
                    .send(Err(io::Error::new(
                        io::ErrorKind::ConnectionAborted,
                        "reset before accept",
                    )))
                    .await
                    .unwrap();
                // Fatal listener accept error must reject next() and retain failure state.
                accept_tx
                    .send(Err(io::Error::other("simulated emfile")))
                    .await
                    .unwrap();

                let first = server.next().await;
                let err = match first {
                    Err(message) => message,
                    Ok(_) => panic!("fatal accept failure must reject Server::next"),
                };
                assert!(err.contains("http.accept: simulated emfile"), "{err}");

                // Subsequent next() calls retain the failure terminal state.
                assert_eq!(server.next().await.err(), Some(err.clone()));

                // Close is idempotent and does not hang or erase the failure state.
                server.stop();
                server.stop();
                server.closed().await;
                server.closed().await;
                assert_eq!(server.next().await.err(), Some(err));
            })
            .await;

            // Actor completes Ok(()) so scheduler::awaiting sees no unobserved rejection.
            assert_eq!(actor_task.await, Ok(()));
        });
    }

    #[test]
    fn explicit_close_returns_none_while_unexpected_actor_drop_rejects() {
        smol::block_on(async {
            // 1. Intentional close returns Ok(None) and is idempotent.
            let (server, actor) =
                bind_with_config(IpAddr::V4(Ipv4Addr::LOCALHOST), 0, fast_config())
                    .expect("bind loopback");
            let ex = Executor::new();
            let actor_task = ex.spawn(actor.run());

            ex.run(async {
                let pending = ex.spawn({
                    let server = server.clone();
                    async move { server.next().await }
                });
                Timer::after(Duration::from_millis(10)).await;
                server.stop();
                server.stop();
                server.closed().await;
                server.closed().await;
                assert!(pending.await.expect("intentional close ok").is_none());
                assert!(server.next().await.expect("subsequent next ok").is_none());
            })
            .await;
            assert_eq!(actor_task.await, Ok(()));

            // 2. Dropping Actor without stop() must reject Server::next (None is only intentional close).
            let (server, actor) =
                bind_with_config(IpAddr::V4(Ipv4Addr::LOCALHOST), 0, fast_config())
                    .expect("bind loopback");
            drop(actor);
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
    fn bounded_concurrency_serves_four_independently_and_releases_on_drop() {
        smol::block_on(async {
            let (server, actor) =
                bind_with_config(IpAddr::V4(Ipv4Addr::LOCALHOST), 0, fast_config())
                    .expect("bind loopback");
            let port = server.port;
            let ex = Executor::new();
            let actor_task = ex.spawn(actor.run());

            ex.run(async {
                let mut clients = Vec::new();
                for i in 0..4 {
                    let path = format!("/slot-{i}");
                    let req_path = path.clone();
                    clients.push((
                        path,
                        thread::spawn(move || {
                            raw_request(
                                port,
                                &format!(
                                    "GET {req_path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
                                ),
                            )
                        }),
                    ));
                }

                // All 4 requests arrive concurrently without needing any earlier one answered first.
                let mut held = Vec::new();
                for _ in 0..4 {
                    held.push(server.next().await.expect("next ok").expect("live request"));
                }

                // 5th client waits for a slot until one of the 4 finishes.
                let fifth = thread::spawn(move || {
                    raw_request(
                        port,
                        "GET /slot-4 HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
                    )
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

                // Drop one unanswered held request; its peer receives 503 and the freed slot admits the 5th.
                let dropped = held.remove(0);
                let dropped_path = dropped.path.clone();
                drop(dropped);

                let fifth_req = server.next().await.expect("next ok").expect("fifth request");
                assert_eq!(fifth_req.path, "/slot-4");
                fifth_req
                    .exchange
                    .respond(reply(200, vec![], "answered:/slot-4".into()).unwrap())
                    .await
                    .unwrap();

                // Answer the remaining 3 held requests.
                for req in held {
                    let path = req.path.clone();
                    req.exchange
                        .respond(reply(200, vec![], format!("answered:{path}")).unwrap())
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

                server.stop();
                server.closed().await;
            })
            .await;

            assert_eq!(actor_task.await, Ok(()));
        });
    }
}
