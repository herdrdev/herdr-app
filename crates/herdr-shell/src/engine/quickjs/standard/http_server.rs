//! Small, single-connection HTTP/1 listener for mod-owned requests.
//! The listener lives in the scheduler's cancellable future, not in a JS
//! object; retaining an old generation's object cannot keep its port open.
use std::{
    convert::Infallible,
    io,
    net::{IpAddr, SocketAddr, TcpListener, TcpStream},
    pin::Pin,
    task::{Context, Poll},
    time::Duration,
};

use async_channel::{Receiver, Sender};
use http_body_util::{BodyExt, Full, Limited};
use hyper::{
    Request, Response, StatusCode,
    body::{Body, Bytes, Incoming},
    header::{self, HeaderName, HeaderValue},
    rt::{Read, ReadBufCursor, Write},
    server::conn::http1,
    service::service_fn,
};
use smol::{
    Async, Timer, future,
    io::{AsyncRead, AsyncWrite},
};

const BODY_LIMIT: usize = 1024 * 1024;
const HEADER_LIMIT: usize = 16 * 1024;
const CONNECTION_TIMEOUT: Duration = Duration::from_secs(120);

type Reply = Response<Full<Bytes>>;

pub(super) struct PendingRequest {
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
    pub reply: Sender<Reply>,
    pub completion: Receiver<Result<(), String>>,
}

#[derive(Clone)]
pub(super) struct Server {
    pub port: u16,
    requests: Receiver<PendingRequest>,
    stop: Sender<()>,
    done: Receiver<()>,
}

impl Server {
    pub async fn next(&self) -> Option<PendingRequest> {
        while !self.stop.is_closed() {
            let request = self.requests.recv().await.ok()?;
            if !self.stop.is_closed() && !request.reply.is_closed() {
                return Some(request);
            }
        }
        None
    }

    pub fn stop(&self) {
        self.stop.close();
    }

    pub async fn closed(&self) {
        let _ = self.done.recv().await;
    }
}

/// Owns the only listening socket. Dropping this future during view/generation
/// cancellation closes the active connection and the listening port as well.
pub(super) struct Actor {
    listener: Option<Async<TcpListener>>,
    requests: Sender<PendingRequest>,
    stop: Receiver<()>,
    done: Sender<()>,
}

impl Drop for Actor {
    fn drop(&mut self) {
        drop(self.listener.take());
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
    let (requests, incoming) = async_channel::bounded(1);
    let (stop, stopped) = async_channel::bounded(1);
    let (done, closed) = async_channel::bounded(1);
    Ok((
        Server {
            port,
            requests: incoming,
            stop,
            done: closed,
        },
        Actor {
            listener: Some(listener),
            requests,
            stop: stopped,
            done,
        },
    ))
}

impl Actor {
    pub async fn run(self) -> Result<(), String> {
        future::or(
            async {
                let _ = self.stop.recv().await;
                Ok(())
            },
            self.accept(),
        )
        .await
    }

    async fn accept(&self) -> Result<(), String> {
        let listener = self.listener.as_ref().expect("listener owned by actor");
        loop {
            let (stream, _) = listener
                .accept()
                .await
                .map_err(|e| format!("http.accept: {e}"))?;
            let requests = self.requests.clone();
            let (done, completion) = async_channel::bounded(1);
            // One request per connection, one connection at a time. No
            // unbounded task creation or request queue. A client that doesn't
            // finish sending/reading, or a mod that never replies, expires.
            let connection = async {
                let service = service_fn(move |request| {
                    handle(request, requests.clone(), completion.clone())
                });
                http1::Builder::new()
                    .keep_alive(false)
                    .max_buf_size(HEADER_LIMIT)
                    .max_headers(64)
                    .header_read_timeout(None)
                    .serve_connection(Io(stream), service)
                    .await
                    .map_err(|error| format!("HTTP connection ended: {error}"))
            };
            let outcome = future::or(connection, async {
                Timer::after(CONNECTION_TIMEOUT).await;
                Err("HTTP connection timed out".into())
            })
            .await;
            let _ = done.try_send(outcome);
        }
    }
}

fn simple(status: StatusCode) -> Reply {
    Response::builder()
        .status(status)
        .body(Full::new(Bytes::new()))
        .expect("valid status")
}

async fn handle(
    request: Request<Incoming>,
    requests: Sender<PendingRequest>,
    completion: Receiver<Result<(), String>>,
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
    let Ok(body) = Limited::new(body, BODY_LIMIT).collect().await else {
        return Ok(simple(StatusCode::PAYLOAD_TOO_LARGE));
    };
    let Ok(body) = String::from_utf8(body.to_bytes().to_vec()) else {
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
        reply,
        completion,
    };
    if requests.send(pending).await.is_err() {
        return Ok(simple(StatusCode::SERVICE_UNAVAILABLE));
    }
    Ok(response
        .recv()
        .await
        .unwrap_or_else(|_| simple(StatusCode::SERVICE_UNAVAILABLE)))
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
