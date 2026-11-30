use std::{
    io::{Read as _, Write as _},
    net::TcpListener,
    ops::Deref,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use gpui::{Entity, IntoElement as _, TestAppContext, VisualTestContext};
use tungstenite::Message;

use crate::{Capabilities, ScriptView, ShellRuntime};

const FETCH_PROBE: &str = r#"
import { div, View } from "gpui-kit";
import { v_flex } from "gpui-base";

export default class Probe extends View {
  init(_props, cx) {
    this.state = "pending";
    cx.spawn(async (cx) => {
      try {
        const response = await fetch("__URL__");
        this.state = `${response.status}|${response.ok}|${await response.text()}`;
      } catch (error) {
        this.state = `rejected:${error.message}`;
      }
      cx.notify();
    });
  }
  render() { return v_flex().child(this.state); }
}
"#;

const NET_PROBE: &str = r#"
import { div, View } from "gpui-kit";
import { v_flex } from "gpui-base";
import { connect } from "net";

export default class Probe extends View {
  init(_props, cx) {
    this.state = "pending";
    cx.spawn(async (cx) => {
      try {
        const socket = await connect("127.0.0.1", __PORT__);
        await socket.write("ping");
        const bytes = await socket.read(4);
        const eof = await socket.read(4);
        this.state = `${bytes instanceof Uint8Array}|${[...bytes].join(",")}|${eof === null}`;
        socket.close();
      } catch (error) {
        this.state = `rejected:${error.message}`;
      }
      cx.notify();
    });
  }
  render() { return v_flex().child(this.state); }
}
"#;

const NET_LIMIT_PROBE: &str = r#"
import { div, View } from "gpui-kit";
import { v_flex } from "gpui-base";
import { connect } from "net";

export default class Probe extends View {
  init(_props, cx) {
    this.state = "pending";
    cx.spawn(async (cx) => {
      const socket = await connect("127.0.0.1", __PORT__);
      const errors = [];
      try { await socket.write("x".repeat(1048577)); }
      catch (error) { errors.push(error.message); }
      try { await socket.read(1048577); }
      catch (error) { errors.push(error.message); }
      socket.close();
      this.state = errors.join("|");
      cx.notify();
    });
  }
  render() { return v_flex().child(this.state); }
}
"#;

const NET_PENDING_READ_CLOSE_PROBE: &str = r#"
import { div, View } from "gpui-kit";
import { v_flex } from "gpui-base";
import { connect } from "net";

export default class Probe extends View {
  init(_props, cx) {
    this.state = "pending";
    cx.spawn(async (cx) => {
      const socket = await connect("127.0.0.1", __PORT__);
      const reading = socket.read(1).catch(() => null).then((bytes) => {
        this.state = bytes === null ? "closed" : "unexpected data";
        cx.notify();
      });
      this.state = "read pending";
      cx.notify();
      await cx.sleep(50);
      socket.close();
      await reading;
    });
  }
  render() { return v_flex().child(this.state); }
}
"#;

const WEBSOCKET_PROBE: &str = r#"
import { div, View } from "gpui-kit";
import { v_flex } from "gpui-base";
import { WebSocket } from "websocket";

export default class Probe extends View {
  init(_props, cx) {
    this.state = "pending";
    cx.spawn(async (cx) => {
      const standardGlobal = typeof globalThis.WebSocket;
      try {
        await WebSocket.connect("wss://quotes.example.test/v2");
        this.state = "connected";
      } catch (error) {
        this.state = `${standardGlobal}|rejected:${error.message}`;
      }
      cx.notify();
    });
  }
  render() { return v_flex().child(this.state); }
}
"#;

const WEBSOCKET_HANDSHAKE_PROBE: &str = r#"
import { div, View } from "gpui-kit";
import { v_flex } from "gpui-base";
import { WebSocket } from "websocket";

export default class Probe extends View {
  init(_props, cx) {
    this.state = "pending";
    cx.spawn(async (cx) => {
      try {
        await WebSocket.connect("__URL__");
        this.state = "connected";
      } catch (error) {
        this.state = `rejected:${error.message}`;
      }
      cx.notify();
    });
  }
  render() { return v_flex().child(this.state); }
}
"#;

const WEBSOCKET_HEADERS_PROBE: &str = r#"
import { div, View } from "gpui-kit";
import { v_flex } from "gpui-base";
import { WebSocket } from "websocket";

export default class Probe extends View {
  init(_props, cx) {
    this.state = "pending";
    cx.spawn(async (cx) => {
      try {
        await WebSocket.connect("__URL__", { headers: __HEADERS__ });
        this.state = "connected";
      } catch (error) {
        this.state = `rejected:${error.message}`;
      }
      cx.notify();
    });
  }
  render() { return v_flex().child(this.state); }
}
"#;

const WEBSOCKET_MESSAGES_PROBE: &str = r#"
import { div, View } from "gpui-kit";
import { v_flex } from "gpui-base";
import { WebSocket } from "websocket";

export default class Probe extends View {
  init(_props, cx) {
    this.state = "pending";
    cx.spawn(async (cx) => {
      try {
        const socket = await WebSocket.connect("__URL__");
        await socket.write("client text");
        await socket.write(new Uint8Array([1, 2, 3]));
        const receivedText = await socket.read();
        const receivedBytes = await socket.read();
        this.state = `${receivedText}|${receivedBytes instanceof Uint8Array}|${[...receivedBytes].join(",")}`;
      } catch (error) {
        this.state = `rejected:${error.message}`;
      }
      cx.notify();
    });
  }
  render() { return v_flex().child(this.state); }
}
"#;

const WEBSOCKET_PENDING_READ_PROBE: &str = r#"
import { div, View } from "gpui-kit";
import { v_flex } from "gpui-base";
import { WebSocket } from "websocket";

export default class Probe extends View {
  init(_props, cx) {
    this.state = "pending";
    cx.spawn(async (cx) => {
      try {
        const socket = await WebSocket.connect("__URL__");
        const reading = socket.read().catch(() => undefined);
        await socket.write("while read is pending");
        await cx.sleep(10);
        await socket.close();
        await reading;
        this.state = "write-and-close-finished";
      } catch (error) {
        this.state = `rejected:${error.message}`;
      }
      cx.notify();
    });
  }
  render() { return v_flex().child(this.state); }
}
"#;

const WEBSOCKET_IDLE_PROBE: &str = r#"
import { div, View } from "gpui-kit";
import { v_flex } from "gpui-base";
import { WebSocket } from "websocket";

export default class Probe extends View {
  init(_props, cx) {
    this.state = "pending";
    cx.spawn(async (cx) => {
      this.socket = await WebSocket.connect("__URL__");
      this.state = "connected";
      cx.notify();
    });
  }
  render() { return v_flex().child(this.state); }
}
"#;

const WEBSOCKET_CLOSED_WRITE_PROBE: &str = r#"
import { div, View } from "gpui-kit";
import { v_flex } from "gpui-base";
import { WebSocket } from "websocket";

export default class Probe extends View {
  init(_props, cx) {
    this.state = "pending";
    cx.spawn(async (cx) => {
      try {
        const socket = await WebSocket.connect("__URL__");
        try { await socket.read(); } catch (_) {}
        await socket.write("after close");
        this.state = "write-resolved";
      } catch (error) {
        this.state = `rejected:${error.message}`;
      }
      cx.notify();
    });
  }
  render() { return v_flex().child(this.state); }
}
"#;

const WEBSOCKET_CONCURRENT_READ_PROBE: &str = r#"
import { div, View } from "gpui-kit";
import { v_flex } from "gpui-base";
import { WebSocket } from "websocket";

export default class Probe extends View {
  init(_props, cx) {
    this.state = "pending";
    cx.spawn(async (cx) => {
      const socket = await WebSocket.connect("__URL__");
      const first = socket.read().catch(() => undefined);
      try {
        await socket.read();
        this.state = "second-read-resolved";
      } catch (error) {
        this.state = `rejected:${error.message}`;
      }
      await socket.close();
      await first;
      cx.notify();
    });
  }
  render() { return v_flex().child(this.state); }
}
"#;

const WEBSOCKET_STALLED_WRITE_PROBE: &str = r#"
import { div, View } from "gpui-kit";
import { v_flex } from "gpui-base";
import { WebSocket } from "websocket";

export default class Probe extends View {
  init(_props, cx) {
    this.state = "pending";
    cx.spawn(async (cx) => {
      try {
        const socket = await WebSocket.connect("__URL__");
        const payload = "x".repeat(8 * 1024 * 1024);
        for (let attempt = 0; attempt < 32; attempt += 1) {
          await socket.write(payload);
        }
        this.state = "write-resolved";
      } catch (error) {
        this.state = `rejected:${error.message}`;
      }
      cx.notify();
    });
  }
  render() { return v_flex().child(this.state); }
}
"#;

const WEBSOCKET_QUEUE_LIMIT_PROBE: &str = r#"
import { div, View } from "gpui-kit";
import { v_flex } from "gpui-base";
import { WebSocket } from "websocket";

export default class Probe extends View {
  init(_props, cx) {
    this.state = "pending";
    cx.spawn(async (cx) => {
      const socket = await WebSocket.connect("__URL__");
      const payload = "x".repeat(2 * 1024 * 1024);
      const writes = [];
      for (let index = 0; index < 16; index += 1) {
        writes.push(socket.write(payload));
      }
      let close;
      try {
        close = socket.close();
      } catch (error) {
        this.state = `synchronous-close:${error.message}`;
        cx.notify();
        return;
      }
      const outcomes = await Promise.allSettled([...writes, close]);
      const errors = outcomes
        .filter((outcome) => outcome.status === "rejected")
        .map((outcome) => outcome.reason.message);
      let reaped = "reaped";
      try {
        for (let batch = 0; batch < 80; batch += 1) {
          const rejected = [];
          for (let index = 0; index < 16; index += 1) {
            rejected.push(socket.write("after-close"));
          }
          await Promise.allSettled(rejected);
        }
      } catch (error) {
        reaped = `leaked:${error.message}`;
      }
      this.state = `${errors.join("|")}|${reaped}`;
      cx.notify();
    });
  }
  render(cx) { return v_flex().child(this.state); }
}
"#;

#[gpui::test]
fn fetch_runs_off_thread_and_obeys_the_active_policy(cx: &mut TestAppContext) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("HTTP listener");
    let address = listener.local_addr().expect("listener address");
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("HTTP connection");
        let mut request = [0; 1024];
        let _ = stream.read(&mut request);
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello")
            .expect("HTTP response");
    });

    let source = FETCH_PROBE.replace("__URL__", &format!("http://{address}/probe"));
    let (_runtime, view, mut context) = probe(cx, &source);
    draw(&mut context, &view);
    assert!(snapshot(&mut context, &view).contains("pending"));
    context.run_until_parked();
    draw(&mut context, &view);
    assert!(
        snapshot(&mut context, &view).contains("200|true|hello"),
        "fetch did not settle through the script boundary"
    );
    server.join().expect("HTTP server");
}

#[gpui::test]
fn net_connect_is_bounded_and_capability_gated(cx: &mut TestAppContext) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("TCP listener");
    let port = listener.local_addr().expect("listener address").port();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("TCP connection");
        let mut request = [0; 4];
        stream.read_exact(&mut request).expect("read ping");
        assert_eq!(&request, b"ping");
        stream.write_all(b"pong").expect("write pong");
    });

    let source = NET_PROBE.replace("__PORT__", &port.to_string());
    cx.executor().allow_parking();
    let (_runtime, view, mut context) = probe(cx, &source);
    let expected = "true|112,111,110,103|true";
    let deadline = Instant::now() + Duration::from_secs(2);
    let rendered = wait_for_socket_snapshot(&mut context, &view, expected, deadline);
    assert!(
        rendered.contains(expected),
        "raw TCP reads should preserve bytes and report EOF: {rendered}"
    );
    server.join().expect("TCP server");
}

#[gpui::test]
fn net_close_does_not_wait_for_a_pending_read(cx: &mut TestAppContext) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("TCP listener");
    let port = listener.local_addr().expect("listener address").port();
    let server = thread::spawn(move || -> std::io::Result<_> {
        let (mut stream, _) = listener.accept()?;
        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        let count = stream.read(&mut [0])?;
        Ok((stream, count))
    });

    let source = NET_PENDING_READ_CLOSE_PROBE.replace("__PORT__", &port.to_string());
    cx.executor().allow_parking();
    let (_runtime, view, mut context) = probe(cx, &source);
    let deadline = Instant::now() + Duration::from_secs(2);
    let pending = wait_for_socket_snapshot(&mut context, &view, "read pending", deadline);
    assert!(pending.contains("read pending"), "{pending}");

    let started = Instant::now();
    let close_budget = Duration::from_millis(150);
    context.executor().advance_clock(Duration::from_millis(50));
    let rendered = wait_for_socket_snapshot(&mut context, &view, "closed", started + close_budget);
    let close_elapsed = started.elapsed();
    assert!(
        rendered.contains("closed") && close_elapsed < close_budget,
        "socket.close() did not unblock the pending read within {close_budget:?} ({close_elapsed:?}): {rendered}"
    );
    let (_peer, count) = server.join().expect("TCP server").expect("peer saw EOF");
    assert_eq!(count, 0);
}

#[gpui::test]
fn network_is_denied_by_default(cx: &mut TestAppContext) {
    cx.update(crate::init);
    crate::set_capabilities(Capabilities::new());
    let runtime = ShellRuntime::new_isolated().expect("runtime");
    cx.update(|cx| runtime.set_global(cx));
    let source = FETCH_PROBE.replace("__URL__", "http://127.0.0.1:9/");
    let view_type = runtime
        .load_source("denied-fetch.js", &source)
        .expect("load");
    let window = cx.add_window(|_, _| Empty);
    let mut context = VisualTestContext::from_window(*window.deref(), cx);
    let view = context
        .update(|window, cx| runtime.instantiate_view(&view_type, window, cx))
        .expect("the async task catches the denial");
    context.run_until_parked();
    draw(&mut context, &view);
    let rendered = snapshot(&mut context, &view);
    assert!(
        rendered.contains("rejected:") && rendered.contains("capabilities.network.hosts"),
        "{rendered}"
    );
}

#[gpui::test]
fn net_connect_is_denied_by_default(cx: &mut TestAppContext) {
    cx.update(crate::init);
    crate::set_capabilities(Capabilities::new());
    let source = NET_PROBE.replace("__PORT__", "9");
    let runtime = ShellRuntime::new_isolated().expect("runtime");
    cx.update(|cx| runtime.set_global(cx));
    let view_type = runtime.load_source("denied-net.js", &source).expect("load");
    let window = cx.add_window(|_, _| Empty);
    let mut context = VisualTestContext::from_window(*window.deref(), cx);
    let view = context
        .update(|window, cx| runtime.instantiate_view(&view_type, window, cx))
        .expect("the async task catches the denial");
    context.run_until_parked();
    draw(&mut context, &view);
    let rendered = snapshot(&mut context, &view);
    assert!(
        rendered.contains("rejected:") && rendered.contains("capabilities.network.hosts"),
        "{rendered}"
    );
}

#[gpui::test]
fn websocket_is_denied_by_default(cx: &mut TestAppContext) {
    cx.update(crate::init);
    crate::set_capabilities(Capabilities::new());
    let runtime = ShellRuntime::new_isolated().expect("runtime");
    cx.update(|cx| runtime.set_global(cx));
    let view_type = runtime
        .load_source("denied-websocket.js", WEBSOCKET_PROBE)
        .expect("load");
    let window = cx.add_window(|_, _| Empty);
    let mut context = VisualTestContext::from_window(*window.deref(), cx);
    let view = context
        .update(|window, cx| runtime.instantiate_view(&view_type, window, cx))
        .expect("the async task catches the denial");
    context.run_until_parked();
    draw(&mut context, &view);
    let rendered = snapshot(&mut context, &view);
    assert!(
        rendered.contains("undefined|rejected:") && rendered.contains("capabilities.network.hosts"),
        "{rendered}"
    );
}

#[gpui::test]
fn websocket_performs_a_real_handshake_off_thread(cx: &mut TestAppContext) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("WebSocket listener");
    let address = listener.local_addr().expect("listener address");
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("WebSocket connection");
        let mut request = [0; 2048];
        let count = stream.read(&mut request).expect("handshake request");
        let request = String::from_utf8_lossy(&request[..count]);
        assert!(request.starts_with("GET /v2 HTTP/1.1"), "{request}");
        assert!(request.to_ascii_lowercase().contains("upgrade: websocket"));
        stream
            .write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n")
            .expect("handshake rejection");
    });

    let source = WEBSOCKET_HANDSHAKE_PROBE.replace("__URL__", &format!("ws://{address}/v2"));
    let (_runtime, view, mut context) = probe(cx, &source);
    context.run_until_parked();
    draw(&mut context, &view);
    let rendered = snapshot(&mut context, &view);
    assert!(
        rendered.contains("rejected:") && !rendered.contains("pending"),
        "WebSocket.connect must wait for and report the server handshake: {rendered}"
    );
    server.join().expect("WebSocket server");
}

#[gpui::test]
fn websocket_sends_ordinary_and_custom_protocol_headers(cx: &mut TestAppContext) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("WebSocket listener");
    listener
        .set_nonblocking(true)
        .expect("nonblocking listener");
    let address = listener.local_addr().expect("listener address");
    let server = thread::spawn(move || {
        let mut stream = (0..50)
            .find_map(|_| match listener.accept() {
                Ok((stream, _)) => Some(stream),
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                    None
                }
                Err(error) => panic!("WebSocket accept failed: {error}"),
            })
            .expect("WebSocket connection");
        let mut request = [0; 4096];
        let count = stream.read(&mut request).expect("handshake request");
        let request = String::from_utf8_lossy(&request[..count]).to_ascii_lowercase();
        assert!(request.contains("accept-language: zh-cn\r\n"), "{request}");
        assert!(
            request.contains("user-agent: protocol-client/1\r\n"),
            "{request}"
        );
        assert!(request.contains("x-protocol-region: us\r\n"), "{request}");
        stream
            .write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n")
            .expect("handshake rejection");
    });

    let source = WEBSOCKET_HEADERS_PROBE
        .replace("__URL__", &format!("ws://{address}/headers"))
        .replace(
            "__HEADERS__",
            r#"{
              "Accept-Language": "zh-CN",
              "User-Agent": "protocol-client/1",
              "X-Protocol-Region": "us"
            }"#,
        );
    let (_runtime, view, mut context) = probe(cx, &source);
    context.run_until_parked();
    draw(&mut context, &view);
    assert!(snapshot(&mut context, &view).contains("rejected:"));
    server.join().expect("WebSocket server");
}

#[gpui::test]
fn websocket_rejects_sensitive_handshake_headers_before_connecting(cx: &mut TestAppContext) {
    for header in [
        "authorization",
        "proxy-authorization",
        "cookie",
        "host",
        "connection",
        "upgrade",
        "sec-websocket-protocol",
        "sec-websocket-extensions",
        "sec-websocket-version",
        "sec-websocket-key",
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").expect("WebSocket listener");
        listener
            .set_nonblocking(true)
            .expect("nonblocking listener");
        let address = listener.local_addr().expect("listener address");
        let source = WEBSOCKET_HEADERS_PROBE
            .replace("__URL__", &format!("ws://{address}/denied"))
            .replace("__HEADERS__", &format!(r#"{{ "{header}": "secret" }}"#));
        let (_runtime, view, mut context) = probe(cx, &source);
        context.run_until_parked();
        draw(&mut context, &view);
        let rendered = snapshot(&mut context, &view);
        assert!(
            rendered.contains("rejected:") && rendered.contains(header),
            "{rendered}"
        );
        assert_eq!(
            listener
                .accept()
                .expect_err("a rejected header must not reach the network")
                .kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
}

#[gpui::test]
fn websocket_redirect_does_not_escape_the_authorized_host(cx: &mut TestAppContext) {
    let redirector = TcpListener::bind("127.0.0.1:0").expect("authorized WebSocket listener");
    let redirect_address = redirector.local_addr().expect("redirect listener address");
    let target = TcpListener::bind("127.0.0.1:0").expect("redirect target listener");
    let target_port = target.local_addr().expect("target listener address").port();

    let redirect_server = thread::spawn(move || {
        let (mut stream, _) = redirector
            .accept()
            .expect("authorized WebSocket connection");
        let mut request = [0; 2048];
        let _ = stream.read(&mut request).expect("handshake request");
        let response = format!(
            "HTTP/1.1 302 Found\r\nLocation: ws://localhost:{target_port}/denied\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        stream
            .write_all(response.as_bytes())
            .expect("redirect response");
    });
    let target_server = thread::spawn(move || {
        target
            .set_nonblocking(true)
            .expect("nonblocking redirect target");
        for _ in 0..50 {
            match target.accept() {
                Ok((mut stream, _)) => {
                    let mut request = [0; 2048];
                    let _ = stream.read(&mut request);
                    let _ = stream.write_all(
                        b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                    return true;
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(error) => panic!("redirect target accept failed: {error}"),
            }
        }
        false
    });

    let source =
        WEBSOCKET_HANDSHAKE_PROBE.replace("__URL__", &format!("ws://{redirect_address}/redirect"));
    let (_runtime, view, mut context) = probe(cx, &source);
    context.run_until_parked();
    draw(&mut context, &view);
    let rendered = snapshot(&mut context, &view);
    assert!(rendered.contains("rejected:"), "{rendered}");
    redirect_server.join().expect("redirect server");
    assert!(
        !target_server.join().expect("redirect target server"),
        "WebSocket.connect followed a redirect to an unauthorized host"
    );
}

#[gpui::test]
fn websocket_reads_and_writes_text_and_binary_messages(cx: &mut TestAppContext) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("WebSocket listener");
    let address = listener.local_addr().expect("listener address");
    let (progress, progress_receiver) = mpsc::channel();
    // Closing rejects a read that has not completed yet, so the server waits to
    // be told the client has the messages instead of closing straight after
    // sending them. Without this the test is a race the client loses whenever
    // the runner is slow enough, and the symptom — a rejected read — looks like
    // a product failure rather than a starved thread.
    let (may_close, close_permission) = mpsc::channel::<()>();
    let server = thread::spawn(move || {
        let (stream, _) = listener.accept().expect("WebSocket connection");
        let mut socket = tungstenite::accept(stream).expect("WebSocket handshake");
        assert_eq!(
            socket.read().expect("client text"),
            Message::Text("client text".into())
        );
        let _ = progress.send(());
        assert_eq!(
            socket.read().expect("client binary"),
            Message::Binary(vec![1, 2, 3].into())
        );
        socket
            .send(Message::Text("server text".into()))
            .expect("server text");
        socket
            .send(Message::Binary(vec![4, 5, 6].into()))
            .expect("server binary");
        let _ = progress.send(());
        let _ = close_permission.recv_timeout(Duration::from_secs(10));
        socket.close(None).expect("server close");
        socket.flush().expect("flush server close");
    });

    let source = WEBSOCKET_MESSAGES_PROBE.replace("__URL__", &format!("ws://{address}/messages"));
    let (_runtime, view, mut context) = probe(cx, &source);
    context.run_until_parked();
    progress_receiver
        .recv_timeout(Duration::from_millis(500))
        .expect("first client write");
    let deadline = std::time::Instant::now() + Duration::from_secs(1);
    loop {
        context.executor().advance_clock(Duration::from_millis(10));
        context.run_until_parked();
        match progress_receiver.try_recv() {
            Ok(()) => break,
            Err(mpsc::TryRecvError::Empty) if std::time::Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(5));
            }
            Err(error) => panic!("server messages after second client write: {error}"),
        }
    }
    // Poll for the messages rather than pumping a fixed number of times: how
    // many turns the client needs is the runner's business, not this test's.
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let rendered = loop {
        draw(&mut context, &view);
        let rendered = snapshot(&mut context, &view);
        if rendered.contains("server text|true|4,5,6") {
            break rendered;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for the server messages: {rendered}"
        );
        thread::sleep(Duration::from_millis(10));
        context.executor().advance_clock(Duration::from_millis(10));
        context.run_until_parked();
    };
    let _ = may_close.send(());
    let _ = server.join().expect("WebSocket server");
    assert!(rendered.contains("server text|true|4,5,6"), "{rendered}");
}

#[gpui::test]
fn websocket_pending_read_does_not_block_write_or_close(cx: &mut TestAppContext) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("WebSocket listener");
    let address = listener.local_addr().expect("listener address");
    let (ready_to_close, ready_receiver) = mpsc::channel();
    let server = thread::spawn(move || {
        let (stream, _) = listener.accept().expect("WebSocket connection");
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .expect("server read timeout");
        let mut socket = tungstenite::accept(stream).expect("WebSocket handshake");
        socket
            .send(Message::Ping(vec![7].into()))
            .expect("server ping");

        let mut saw_pong = false;
        let mut saw_text = false;
        let mut saw_close = false;
        let mut signaled = false;
        for _ in 0..3 {
            match socket.read() {
                Ok(Message::Pong(bytes)) if bytes.as_ref() == [7] => saw_pong = true,
                Ok(Message::Text(text)) if text == "while read is pending" => saw_text = true,
                Ok(message) if message.is_close() => saw_close = true,
                Ok(_) => {}
                Err(_) => break,
            }
            if !signaled && saw_pong && saw_text {
                signaled = true;
                let _ = ready_to_close.send(());
            }
        }
        (saw_pong, saw_text, saw_close)
    });

    let source =
        WEBSOCKET_PENDING_READ_PROBE.replace("__URL__", &format!("ws://{address}/pending"));
    let (_runtime, view, mut context) = probe(cx, &source);
    context.run_until_parked();
    ready_receiver
        .recv_timeout(Duration::from_secs(2))
        .expect("client pong and write while read is pending");
    // The close leaves through real socket I/O: keep driving the client until
    // the server has seen it, instead of blocking the client on the join.
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !server.is_finished() && std::time::Instant::now() < deadline {
        context.executor().advance_clock(Duration::from_millis(10));
        context.run_until_parked();
        thread::sleep(Duration::from_millis(5));
    }
    let server_events = server.join().expect("WebSocket server");
    // The client actor flushes the close frame before settling the close and
    // pending-read promises, so keep driving the executor until the view updates.
    let mut rendered;
    loop {
        context.executor().advance_clock(Duration::from_millis(10));
        context.run_until_parked();
        draw(&mut context, &view);
        rendered = snapshot(&mut context, &view);
        if !rendered.contains("pending") || std::time::Instant::now() >= deadline {
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(server_events, (true, true, true));
    assert!(rendered.contains("write-and-close-finished"), "{rendered}");
}

#[gpui::test]
fn websocket_answers_ping_while_javascript_has_no_pending_read(cx: &mut TestAppContext) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("WebSocket listener");
    let address = listener.local_addr().expect("listener address");
    let (connected, connected_receiver) = mpsc::channel();
    let server = thread::spawn(move || {
        let (stream, _) = listener.accept().expect("WebSocket connection");
        stream
            .set_read_timeout(Some(Duration::from_millis(500)))
            .expect("server read timeout");
        let mut socket = tungstenite::accept(stream).expect("WebSocket handshake");
        let _ = connected.send(());
        socket
            .send(Message::Ping(vec![9].into()))
            .expect("server ping");
        match socket.read() {
            Ok(Message::Pong(bytes)) => assert_eq!(bytes.as_ref(), [9]),
            other => panic!("idle client did not answer ping: {other:?}"),
        }
    });

    let source = WEBSOCKET_IDLE_PROBE.replace("__URL__", &format!("ws://{address}/idle"));
    let (_runtime, _view, context) = probe(cx, &source);
    context.run_until_parked();
    connected_receiver
        .recv_timeout(Duration::from_millis(500))
        .expect("client connected");

    server.join().expect("WebSocket server");
}

#[gpui::test]
fn websocket_connect_rejects_when_the_server_stalls_the_handshake(cx: &mut TestAppContext) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("WebSocket listener");
    let address = listener.local_addr().expect("listener address");
    let (accepted, accepted_receiver) = mpsc::channel();
    let (release, release_receiver) = mpsc::channel();
    let server = thread::spawn(move || {
        let (_stream, _) = listener.accept().expect("WebSocket connection");
        accepted.send(()).expect("accepted signal");
        let _ = release_receiver.recv_timeout(Duration::from_secs(1));
    });

    let source = WEBSOCKET_HANDSHAKE_PROBE.replace("__URL__", &format!("ws://{address}/stalled"));
    let (_runtime, view, mut context) = probe(cx, &source);
    context.run_until_parked();
    accepted_receiver
        .recv_timeout(Duration::from_millis(500))
        .expect("client connected to the stalled server");
    thread::sleep(Duration::from_millis(200));
    context.executor().advance_clock(Duration::from_millis(200));
    context.run_until_parked();
    draw(&mut context, &view);
    let rendered = snapshot(&mut context, &view);

    let _ = release.send(());
    server.join().expect("WebSocket server");
    assert!(
        rendered.contains("rejected:") && rendered.contains("timed out"),
        "a stalled WebSocket handshake must reject before the server is released: {rendered}"
    );
}

#[gpui::test]
fn websocket_rejects_a_second_outstanding_read(cx: &mut TestAppContext) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("WebSocket listener");
    let address = listener.local_addr().expect("listener address");
    let server = thread::spawn(move || {
        let (stream, _) = listener.accept().expect("WebSocket connection");
        let mut socket = tungstenite::accept(stream).expect("WebSocket handshake");
        let _ = socket.read();
    });

    let source =
        WEBSOCKET_CONCURRENT_READ_PROBE.replace("__URL__", &format!("ws://{address}/reads"));
    let (_runtime, view, mut context) = probe(cx, &source);
    for _ in 0..8 {
        thread::sleep(Duration::from_millis(10));
        context.executor().advance_clock(Duration::from_millis(10));
        context.run_until_parked();
    }
    draw(&mut context, &view);
    let rendered = snapshot(&mut context, &view);
    assert!(
        rendered.contains("rejected:WebSocket.read() already has an outstanding read"),
        "{rendered}"
    );
    server.join().expect("WebSocket server");
}

#[gpui::test]
fn websocket_write_rejects_when_the_peer_stops_reading(cx: &mut TestAppContext) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("WebSocket listener");
    let address = listener.local_addr().expect("listener address");
    let (accepted, accepted_receiver) = mpsc::channel();
    let (release, release_receiver) = mpsc::channel();
    let server = thread::spawn(move || {
        let (stream, _) = listener.accept().expect("WebSocket connection");
        let _socket = tungstenite::accept(stream).expect("WebSocket handshake");
        accepted.send(()).expect("accepted signal");
        let _ = release_receiver.recv_timeout(Duration::from_secs(1));
    });

    let source =
        WEBSOCKET_STALLED_WRITE_PROBE.replace("__URL__", &format!("ws://{address}/stalled"));
    let (_runtime, view, mut context) = probe(cx, &source);
    context.run_until_parked();
    accepted_receiver
        .recv_timeout(Duration::from_millis(500))
        .expect("WebSocket handshake completed");
    for _ in 0..12 {
        thread::sleep(Duration::from_millis(50));
        context.executor().advance_clock(Duration::from_millis(50));
        context.run_until_parked();
    }
    draw(&mut context, &view);
    let rendered = snapshot(&mut context, &view);

    let _ = release.send(());
    server.join().expect("WebSocket server");
    assert!(
        rendered.contains("rejected:WebSocket write timed out"),
        "a stalled WebSocket write must reject before the server is released: {rendered}"
    );
}

#[gpui::test]
fn websocket_large_writes_reject_when_the_command_queue_is_full(cx: &mut TestAppContext) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("WebSocket listener");
    let address = listener.local_addr().expect("listener address");
    let (accepted, accepted_receiver) = mpsc::channel();
    let (release, release_receiver) = mpsc::channel();
    let server = thread::spawn(move || {
        let (stream, _) = listener.accept().expect("WebSocket connection");
        let _socket = tungstenite::accept(stream).expect("WebSocket handshake");
        accepted.send(()).expect("accepted signal");
        let _ = release_receiver.recv_timeout(Duration::from_secs(2));
    });

    let source = WEBSOCKET_QUEUE_LIMIT_PROBE.replace("__URL__", &format!("ws://{address}/queue"));
    let (_runtime, view, mut context) = probe(cx, &source);
    context.run_until_parked();
    accepted_receiver
        .recv_timeout(Duration::from_millis(500))
        .expect("WebSocket handshake completed");
    for _ in 0..20 {
        thread::sleep(Duration::from_millis(25));
        context.executor().advance_clock(Duration::from_millis(25));
        context.run_until_parked();
    }
    draw(&mut context, &view);
    let rendered = snapshot(&mut context, &view);

    let _ = release.send(());
    server.join().expect("WebSocket server");
    assert!(
        rendered.contains("WebSocket command queue is full")
            && rendered.contains("reaped")
            && !rendered.contains("synchronous-close:")
            && !rendered.contains("leaked:"),
        "large writes and close beyond the bounded queue must reject asynchronously without leaking tasks: {rendered}"
    );
}

#[gpui::test]
fn websocket_write_rejects_after_the_server_closes(cx: &mut TestAppContext) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("WebSocket listener");
    let address = listener.local_addr().expect("listener address");
    let server = thread::spawn(move || {
        let (stream, _) = listener.accept().expect("WebSocket connection");
        let mut socket = tungstenite::accept(stream).expect("WebSocket handshake");
        socket.close(None).expect("queue close");
        socket.flush().expect("flush close");
    });

    let source = WEBSOCKET_CLOSED_WRITE_PROBE.replace("__URL__", &format!("ws://{address}/closed"));
    let (_runtime, view, mut context) = probe(cx, &source);
    context.run_until_parked();
    server.join().expect("WebSocket server");
    thread::sleep(Duration::from_millis(10));
    context.executor().advance_clock(Duration::from_millis(10));
    context.run_until_parked();
    draw(&mut context, &view);
    let rendered = snapshot(&mut context, &view);
    assert!(
        rendered.contains("rejected:WebSocket connection is closed"),
        "{rendered}"
    );
}

#[gpui::test]
fn fetch_reauthorizes_every_redirect_target(cx: &mut TestAppContext) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("HTTP listener");
    let address = listener.local_addr().expect("listener address");
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("HTTP connection");
        let mut request = [0; 1024];
        let _ = stream.read(&mut request);
        let response = format!(
            "HTTP/1.1 302 Found\r\nLocation: http://localhost:{}/denied\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            address.port()
        );
        stream.write_all(response.as_bytes()).expect("redirect");
    });

    let source = FETCH_PROBE.replace("__URL__", &format!("http://{address}/redirect"));
    let (_runtime, view, mut context) = probe(cx, &source);
    context.run_until_parked();
    draw(&mut context, &view);
    let rendered = snapshot(&mut context, &view);
    assert!(
        rendered.contains("rejected:")
            && rendered.contains("redirect target")
            && rendered.contains("localhost"),
        "{rendered}"
    );
    server.join().expect("HTTP server");
}

#[gpui::test]
fn fetch_rejects_a_response_over_the_buffer_limit(cx: &mut TestAppContext) {
    const TOO_LARGE: usize = 8 * 1024 * 1024 + 1;
    let listener = TcpListener::bind("127.0.0.1:0").expect("HTTP listener");
    let address = listener.local_addr().expect("listener address");
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("HTTP connection");
        let mut request = [0; 1024];
        let _ = stream.read(&mut request);
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Length: {TOO_LARGE}\r\nConnection: close\r\n\r\n"
        )
        .expect("headers");
        let body = vec![b'x'; TOO_LARGE];
        stream.write_all(&body).expect("oversized body");
    });

    let source = FETCH_PROBE.replace("__URL__", &format!("http://{address}/large"));
    let (_runtime, view, mut context) = probe(cx, &source);
    context.run_until_parked();
    draw(&mut context, &view);
    let rendered = snapshot(&mut context, &view);
    assert!(
        rendered.contains("rejected:") && rendered.contains("8388608 byte limit"),
        "{rendered}"
    );
    server.join().expect("HTTP server");
}

#[gpui::test]
fn net_rejects_read_and_write_calls_over_the_per_call_limit(cx: &mut TestAppContext) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("TCP listener");
    let port = listener.local_addr().expect("listener address").port();
    let server = thread::spawn(move || {
        let (stream, _) = listener.accept().expect("TCP connection");
        stream
            .set_read_timeout(Some(std::time::Duration::from_millis(250)))
            .expect("timeout");
        let mut stream = stream;
        let mut byte = [0];
        let _ = stream.read(&mut byte);
    });

    let source = NET_LIMIT_PROBE.replace("__PORT__", &port.to_string());
    let (_runtime, view, mut context) = probe(cx, &source);
    context.run_until_parked();
    draw(&mut context, &view);
    let rendered = snapshot(&mut context, &view);
    assert!(
        rendered.contains("socket write exceeded the 1048576 byte limit")
            && rendered.contains("socket read exceeded the 1048576 byte limit"),
        "{rendered}"
    );
    server.join().expect("TCP server");
}

#[gpui::test]
fn two_runtimes_keep_distinct_network_policies(cx: &mut TestAppContext) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("HTTP listener");
    let address = listener.local_addr().expect("listener address");
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("one allowed connection");
        let mut request = [0; 1024];
        let _ = stream.read(&mut request);
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello")
            .expect("HTTP response");
    });
    let source = FETCH_PROBE.replace("__URL__", &format!("http://{address}/policy"));

    cx.update(crate::init);
    crate::set_capabilities(Capabilities::new().network_hosts(["127.0.0.1".to_owned()]));
    let allowed_runtime = ShellRuntime::new_isolated().expect("allowed runtime");
    allowed_runtime.use_direct_http_for_tests();
    cx.update(|cx| allowed_runtime.set_global(cx));
    let allowed_type = allowed_runtime
        .load_source("allowed-network.js", &source)
        .expect("allowed source");
    let allowed_window = cx.add_window(|_, _| Empty);
    let mut allowed_context = VisualTestContext::from_window(*allowed_window.deref(), cx);
    let allowed_view = allowed_context
        .update(|window, cx| allowed_runtime.instantiate_view(&allowed_type, window, cx))
        .expect("allowed view");

    crate::set_capabilities(Capabilities::new());
    let denied_runtime = ShellRuntime::new_isolated().expect("denied runtime");
    cx.update(|cx| denied_runtime.set_global(cx));
    let denied_type = denied_runtime
        .load_source("denied-network.js", &source)
        .expect("denied source");
    let denied_window = cx.add_window(|_, _| Empty);
    let mut denied_context = VisualTestContext::from_window(*denied_window.deref(), cx);
    let denied_view = denied_context
        .update(|window, cx| denied_runtime.instantiate_view(&denied_type, window, cx))
        .expect("denied view");

    allowed_context.run_until_parked();
    denied_context.run_until_parked();
    draw(&mut allowed_context, &allowed_view);
    draw(&mut denied_context, &denied_view);
    assert!(
        snapshot(&mut allowed_context, &allowed_view).contains("200|true|hello"),
        "allowed runtime lost its captured policy"
    );
    let denied = snapshot(&mut denied_context, &denied_view);
    assert!(
        denied.contains("rejected:") && denied.contains("capabilities.network.hosts"),
        "{denied}"
    );
    server.join().expect("HTTP server");
}

const HTTP_LISTENER_PROBE: &str = r#"
import { View } from "gpui-kit";
import { v_flex } from "gpui-base";
import { listen } from "http";
export default class Probe extends View {
  init(_props, cx) {
    this.state = "pending";
    cx.spawn(async (cx) => {
      try {
        for (const host of ["0.0.0.0", "8.8.8.8", "::"]) {
          try { await listen({host, port: 0}); throw new Error("wildcard/public listen unexpectedly succeeded"); }
          catch (error) { if (!error.message.includes("private IPv4")) throw error; }
        }
        const server = await listen({port: 0});
        this.state = `ready:${server.port}`;
        cx.notify();
        const card = await server.nextRequest();
        await card.respond({status: 200, headers: {"Content-Type": "application/json"}, body: JSON.stringify({method: card.method, path: card.path})});
        const request = await server.nextRequest();
        await request.respond({status: 200, headers: {"Content-Type": "application/json"}, body: JSON.stringify({method: request.method, path: request.path, token: request.headers.authorization, body: request.body})});
        let twice = false;
        try { await request.respond({status: 200}); } catch (_) { twice = true; }
        await server.close();
        const closed = await server.nextRequest() === null;
        if (__REBIND__) {
          const replacement = await listen({port: server.port});
          await replacement.close();
        }
        this.state = `closed:${twice}:${closed}`;
      } catch (error) { this.state = `rejected:${error.message}`; }
      cx.notify();
    });
  }
  render() { return v_flex().child(this.state); }
}
"#;

const HTTP_IDLE_LISTENER_PROBE: &str = r#"
import { View } from "gpui-kit";
import { v_flex } from "gpui-base";
import { listen } from "http";
export default class Probe extends View {
  init(_props, cx) {
    this.state = "pending";
    cx.spawn(async (cx) => {
      try {
        const server = await listen({host: "127.0.0.1", port: 0});
        globalThis.retainedHttpServer = server;
        this.state = `ready:${server.port}`;
        cx.notify();
        globalThis.retainedHttpRequest = await server.nextRequest();
        this.state = "request pending";
        cx.notify();
      } catch (error) { this.state = `rejected:${error.message}`; cx.notify(); }
    });
  }
  render() { return v_flex().child(this.state); }
}
"#;

fn listener_port(rendered: &str) -> u16 {
    rendered
        .split("ready:")
        .nth(1)
        .expect("listener ready")
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect::<String>()
        .parse()
        .expect("bound port")
}

fn http_request(port: u16, request: &str) -> String {
    let mut peer =
        std::net::TcpStream::connect(("127.0.0.1", port)).expect("connect to mod listener");
    peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    peer.write_all(request.as_bytes()).unwrap();
    let mut response = String::new();
    peer.read_to_string(&mut response)
        .expect("complete HTTP response");
    response
}

#[gpui::test]
fn http_listener_round_trip_and_explicit_close(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let source =
        HTTP_LISTENER_PROBE.replace("__REBIND__", if cfg!(unix) { "true" } else { "false" });
    let (_runtime, view, mut context) = probe_with_capabilities(
        cx,
        &source,
        Capabilities::new().network(crate::NetworkGrant::Unrestricted),
    );
    let rendered = wait_for_socket_snapshot(
        &mut context,
        &view,
        "ready:",
        Instant::now() + Duration::from_secs(3),
    );
    let port = listener_port(&rendered);
    let client = thread::spawn(move || {
        let too_large = http_request(
            port,
            "POST / HTTP/1.1\r\nHost: localhost\r\nContent-Length: 1048577\r\nConnection: close\r\n\r\n",
        );
        assert!(too_large.starts_with("HTTP/1.1 413"), "{too_large}");
        let card = http_request(
            port,
            "GET /.well-known/agent-card.json HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        );
        let response = http_request(
            port,
            "POST /?probe=1 HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer fixture\r\nContent-Type: application/json\r\nContent-Length: 7\r\nConnection: close\r\n\r\n{\"x\":1}",
        );
        (card, response)
    });
    let rendered = wait_for_socket_snapshot(
        &mut context,
        &view,
        "closed:true:true",
        Instant::now() + Duration::from_secs(5),
    );
    assert!(rendered.contains("closed:true:true"), "{rendered}");
    let (card, response) = client.join().unwrap();
    assert!(card.starts_with("HTTP/1.1 200"), "{card}");
    assert!(
        card.contains(r#"{"method":"GET","path":"/.well-known/agent-card.json"}"#),
        "{card}"
    );
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    assert!(
        response.contains(
            r#"{"method":"POST","path":"/?probe=1","token":"Bearer fixture","body":"{\"x\":1}"}"#
        ),
        "{response}"
    );
}

#[gpui::test]
fn http_listener_releases_port_and_connection_on_generation_retirement(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(crate::init);
    crate::set_capabilities(Capabilities::new().network(crate::NetworkGrant::Unrestricted));
    let runtime = ShellRuntime::new_isolated().expect("runtime");
    cx.update(|cx| runtime.set_global(cx));
    let directory = tempfile::tempdir().unwrap();
    std::fs::write(directory.path().join("main.js"), HTTP_IDLE_LISTENER_PROBE).unwrap();
    let window = cx.add_window(|_, _| Empty);
    let mut context = VisualTestContext::from_window(*window.deref(), cx);
    let view_type = context
        .update(|window, cx| {
            let (_scope, _) = crate::scope::enter_runtime(
                &runtime,
                window,
                cx,
                crate::scope::ScopePhase::Event,
                None,
            );
            runtime.load_app(directory.path(), "main.js")
        })
        .expect("load app generation");
    let view = context
        .update(|window, cx| runtime.instantiate_view(&view_type, window, cx))
        .expect("instantiate");
    let rendered = wait_for_socket_snapshot(
        &mut context,
        &view,
        "ready:",
        Instant::now() + Duration::from_secs(3),
    );
    let port = listener_port(&rendered);
    let peer = thread::spawn(move || {
        let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        stream
            .write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            .unwrap();
        stream.read(&mut [0u8; 1])
    });
    let pending = wait_for_socket_snapshot(
        &mut context,
        &view,
        "request pending",
        Instant::now() + Duration::from_secs(2),
    );
    assert!(pending.contains("request pending"), "{pending}");
    let application = context.update(|_, cx| {
        view.read(cx)
            .application_generation()
            .expect("view generation")
    });
    context.update(|_, cx| runtime.release_application_generation(&application, cx));
    // Both stale JS handles are retained. Neither may keep a socket alive.
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        context.run_until_parked();
        let socket = socket2::Socket::new(
            socket2::Domain::IPV4,
            socket2::Type::STREAM,
            Some(socket2::Protocol::TCP),
        )
        .unwrap();
        #[cfg(unix)]
        socket.set_reuse_address(true).unwrap();
        if socket
            .bind(&std::net::SocketAddr::from(([127, 0, 0, 1], port)).into())
            .is_ok()
            && socket.listen(1).is_ok()
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "retiring a mod leaked HTTP listener port {port}"
        );
        thread::sleep(Duration::from_millis(1));
    }
    match peer.join().unwrap() {
        Ok(0) => {}
        Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => {}
        other => panic!("retiring a mod must close its pending HTTP connection: {other:?}"),
    }
}

#[gpui::test]
fn http_listener_requires_unrestricted_network(cx: &mut TestAppContext) {
    let (_runtime, view, mut context) = probe(cx, HTTP_IDLE_LISTENER_PROBE);
    context.run_until_parked();
    draw(&mut context, &view);
    let rendered = snapshot(&mut context, &view);
    assert!(
        rendered.contains("rejected:http.listen requires unrestricted network access"),
        "{rendered}"
    );
}

const HTTP_CONCURRENT_GET_PROBE: &str = r#"
import { View } from "gpui-kit";
import { v_flex } from "gpui-base";
import { listen } from "http";
export default class Probe extends View {
  init(_props, cx) {
    this.state = "pending";
    cx.spawn(async (cx) => {
      try {
        const server = await listen({ host: "127.0.0.1", port: 0 });
        this.state = `ready:${server.port}`;
        cx.notify();
        const first = await server.nextRequest();
        this.state = `held:${first.path}`;
        cx.notify();
        const second = await server.nextRequest();
        await second.respond({
          status: 200,
          headers: { "Content-Type": "text/plain" },
          body: `second:${second.method}:${second.path}`,
        });
        this.state = `answered-second:${second.path}`;
        cx.notify();
        const release = await server.nextRequest();
        await first.respond({
          status: 200,
          headers: { "Content-Type": "text/plain" },
          body: `first:${first.method}:${first.path}`,
        });
        await release.respond({
          status: 200,
          headers: { "Content-Type": "text/plain" },
          body: `release:${release.path}`,
        });
        await server.close();
        this.state = "done";
      } catch (error) {
        this.state = `rejected:${error.message}`;
      }
      cx.notify();
    });
  }
  render() { return v_flex().child(this.state); }
}
"#;

const HTTP_BIND_CONFLICT_PROBE: &str = r#"
import { View } from "gpui-kit";
import { v_flex } from "gpui-base";
import { listen } from "http";
export default class Probe extends View {
  init(_props, cx) {
    this.state = "pending";
    cx.spawn(async (cx) => {
      try {
        let conflict = "";
        try {
          const conflicting = await listen({ host: "127.0.0.1", port: __PORT__ });
          await conflicting.close();
          throw new Error("bind conflict unexpectedly succeeded");
        } catch (error) {
          conflict = error.message;
        }
        const fallback = await listen({ host: "127.0.0.1", port: 0 });
        const fallbackOk = fallback.port > 0;
        await fallback.close();
        this.state = `conflict:${conflict}|fallback:${fallbackOk}`;
      } catch (error) {
        this.state = `rejected:${error.message}`;
      }
      cx.notify();
    });
  }
  render() { return v_flex().child(this.state); }
}
"#;

const HTTP_EXPLICIT_CLOSE_NEXT_REQUEST_PROBE: &str = r#"
import { View } from "gpui-kit";
import { v_flex } from "gpui-base";
import { listen } from "http";
export default class Probe extends View {
  init(_props, cx) {
    this.state = "pending";
    cx.spawn(async (cx) => {
      try {
        const server = await listen({ host: "127.0.0.1", port: 0 });
        const pendingA = server.nextRequest();
        const pendingB = server.nextRequest();
        await server.close();
        await server.close();
        const [a, b] = await Promise.all([pendingA, pendingB]);
        const after = await server.nextRequest();
        this.state = `closed:${a === null}:${b === null}:${after === null}`;
      } catch (error) {
        this.state = `rejected:${error.message}`;
      }
      cx.notify();
    });
  }
  render() { return v_flex().child(this.state); }
}
"#;

const HTTP_MULTI_PENDING_CLOSE_PROBE: &str = r#"
import { View } from "gpui-kit";
import { v_flex } from "gpui-base";
import { listen } from "http";
export default class Probe extends View {
  init(_props, cx) {
    this.state = "pending";
    cx.spawn(async (cx) => {
      try {
        const server = await listen({ host: "127.0.0.1", port: 0 });
        this.state = `ready:${server.port}`;
        cx.notify();
        const first = await server.nextRequest();
        const second = await server.nextRequest();
        this.state = "held:2";
        cx.notify();
        const trigger = await server.nextRequest();
        const pendingNext = server.nextRequest();
        await server.close();
        const nextNull = (await pendingNext) === null;
        let firstRejected = false;
        try { await first.respond({ status: 200, body: "late-1" }); } catch (_) { firstRejected = true; }
        let secondRejected = false;
        try { await second.respond({ status: 200, body: "late-2" }); } catch (_) { secondRejected = true; }
        let triggerRejected = false;
        try { await trigger.respond({ status: 200, body: "late-3" }); } catch (_) { triggerRejected = true; }
        if (__REBIND__) {
          const replacement = await listen({ host: "127.0.0.1", port: server.port });
          await replacement.close();
        }
        this.state = `closed:${nextNull}:${firstRejected}:${secondRejected}:${triggerRejected}`;
      } catch (error) {
        this.state = `rejected:${error.message}`;
      }
      cx.notify();
    });
  }
  render() { return v_flex().child(this.state); }
}
"#;

const HTTP_MULTI_PENDING_RETIRE_PROBE: &str = r#"
import { View } from "gpui-kit";
import { v_flex } from "gpui-base";
import { listen } from "http";
export default class Probe extends View {
  init(_props, cx) {
    this.state = "pending";
    cx.spawn(async (cx) => {
      try {
        const server = await listen({ host: "127.0.0.1", port: 0 });
        globalThis.retainedHttpServer = server;
        this.state = `ready:${server.port}`;
        cx.notify();
        const first = await server.nextRequest();
        const second = await server.nextRequest();
        globalThis.retainedHttpRequests = [first, second];
        globalThis.retainedNextRequest = server.nextRequest().catch(() => null);
        this.state = "held:2";
        cx.notify();
      } catch (error) {
        this.state = `rejected:${error.message}`;
        cx.notify();
      }
    });
  }
  render() { return v_flex().child(this.state); }
}
"#;

fn wait_for_channel<T>(
    context: &mut VisualTestContext,
    receiver: &mpsc::Receiver<T>,
    deadline: Instant,
    what: &str,
) -> T {
    loop {
        context.run_until_parked();
        match receiver.try_recv() {
            Ok(value) => return value,
            Err(mpsc::TryRecvError::Empty) if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(1));
            }
            Err(error) => panic!("timed out waiting for {what}: {error}"),
        }
    }
}

fn assert_peer_closed(result: std::io::Result<usize>, message: &str) {
    match result {
        Ok(0) => {}
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::ConnectionReset
                    | std::io::ErrorKind::ConnectionAborted
                    | std::io::ErrorKind::BrokenPipe
            ) => {}
        other => panic!("{message}: {other:?}"),
    }
}

fn assert_port_rebindable(
    context: &mut VisualTestContext,
    port: u16,
    deadline: Instant,
    message: &str,
) {
    loop {
        context.run_until_parked();
        let socket = socket2::Socket::new(
            socket2::Domain::IPV4,
            socket2::Type::STREAM,
            Some(socket2::Protocol::TCP),
        )
        .unwrap();
        #[cfg(unix)]
        socket.set_reuse_address(true).unwrap();
        if socket
            .bind(&std::net::SocketAddr::from(([127, 0, 0, 1], port)).into())
            .is_ok()
            && socket.listen(1).is_ok()
        {
            return;
        }
        assert!(Instant::now() < deadline, "{message} (port {port})");
        thread::sleep(Duration::from_millis(1));
    }
}

#[gpui::test]
fn http_listener_answers_second_get_while_first_request_is_held(cx: &mut TestAppContext) {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    cx.executor().allow_parking();
    let (_runtime, view, mut context) = probe_with_capabilities(
        cx,
        HTTP_CONCURRENT_GET_PROBE,
        Capabilities::new().network(crate::NetworkGrant::Unrestricted),
    );
    let rendered = wait_for_socket_snapshot(
        &mut context,
        &view,
        "ready:",
        Instant::now() + Duration::from_secs(3),
    );
    let port = listener_port(&rendered);

    let first_done = Arc::new(AtomicBool::new(false));
    let first_done_flag = Arc::clone(&first_done);
    let first_client = thread::spawn(move || {
        let response = http_request(
            port,
            "GET /first HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        );
        first_done_flag.store(true, Ordering::SeqCst);
        response
    });

    let held = wait_for_socket_snapshot(
        &mut context,
        &view,
        "held:/first",
        Instant::now() + Duration::from_secs(3),
    );
    assert!(held.contains("held:/first"), "{held}");
    assert!(
        !first_done.load(Ordering::SeqCst),
        "first request completed before release"
    );

    let (second_tx, second_rx) = mpsc::channel();
    let second_client = thread::spawn(move || {
        let response = http_request(
            port,
            "GET /second HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        );
        let _ = second_tx.send(response);
    });
    let second_response = wait_for_channel(
        &mut context,
        &second_rx,
        Instant::now() + Duration::from_secs(3),
        "second GET response while first is held",
    );
    second_client.join().unwrap();
    assert!(
        second_response.starts_with("HTTP/1.1 200")
            && second_response.contains("second:GET:/second"),
        "second GET should be answered while first is held: {second_response}"
    );
    assert!(
        !first_done.load(Ordering::SeqCst),
        "first request must still be held after second GET completed"
    );

    let release_client = thread::spawn(move || {
        http_request(
            port,
            "GET /release HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        )
    });
    let finished = wait_for_socket_snapshot(
        &mut context,
        &view,
        "done",
        Instant::now() + Duration::from_secs(5),
    );
    assert!(finished.contains("done"), "{finished}");

    let first_response = first_client.join().unwrap();
    let release_response = release_client.join().unwrap();
    assert!(
        first_response.starts_with("HTTP/1.1 200") && first_response.contains("first:GET:/first"),
        "{first_response}"
    );
    assert!(
        release_response.starts_with("HTTP/1.1 200")
            && release_response.contains("release:/release"),
        "{release_response}"
    );
}

#[gpui::test]
fn http_listener_rejects_bind_conflict(cx: &mut TestAppContext) {
    let occupied = TcpListener::bind("127.0.0.1:0").expect("occupied loopback port");
    let occupied_port = occupied.local_addr().unwrap().port();

    cx.executor().allow_parking();
    let source = HTTP_BIND_CONFLICT_PROBE.replace("__PORT__", &occupied_port.to_string());
    let (_runtime, view, mut context) = probe_with_capabilities(
        cx,
        &source,
        Capabilities::new().network(crate::NetworkGrant::Unrestricted),
    );
    let rendered = wait_for_socket_snapshot(
        &mut context,
        &view,
        "|fallback:true",
        Instant::now() + Duration::from_secs(3),
    );
    assert!(
        rendered.contains("conflict:http.listen") && rendered.contains("|fallback:true"),
        "bind conflict must reject without breaking subsequent listens: {rendered}"
    );
    drop(occupied);
}

#[gpui::test]
fn http_listener_next_request_returns_null_on_explicit_close(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (_runtime, view, mut context) = probe_with_capabilities(
        cx,
        HTTP_EXPLICIT_CLOSE_NEXT_REQUEST_PROBE,
        Capabilities::new().network(crate::NetworkGrant::Unrestricted),
    );
    let rendered = wait_for_socket_snapshot(
        &mut context,
        &view,
        "closed:true:true:true",
        Instant::now() + Duration::from_secs(3),
    );
    assert!(
        rendered.contains("closed:true:true:true"),
        "pending and subsequent nextRequest calls must resolve to null on explicit close: {rendered}"
    );
}

#[gpui::test]
fn http_listener_explicit_close_cancels_multiple_pending_requests_and_allows_port_reuse(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let source = HTTP_MULTI_PENDING_CLOSE_PROBE
        .replace("__REBIND__", if cfg!(unix) { "true" } else { "false" });
    let (_runtime, view, mut context) = probe_with_capabilities(
        cx,
        &source,
        Capabilities::new().network(crate::NetworkGrant::Unrestricted),
    );
    let rendered = wait_for_socket_snapshot(
        &mut context,
        &view,
        "ready:",
        Instant::now() + Duration::from_secs(3),
    );
    let port = listener_port(&rendered);

    let spawn_held_client = |path: &'static str| {
        thread::spawn(move || {
            let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            write!(
                stream,
                "GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
            stream.read(&mut [0u8; 1])
        })
    };

    let peer_one = spawn_held_client("/held-1");
    let peer_two = spawn_held_client("/held-2");

    let held = wait_for_socket_snapshot(
        &mut context,
        &view,
        "held:2",
        Instant::now() + Duration::from_secs(3),
    );
    assert!(held.contains("held:2"), "{held}");

    let (partial_tx, partial_rx) = mpsc::channel();
    let peer_partial = thread::spawn(move || {
        let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        stream
            .write_all(b"GET /partial HTTP/1.1\r\nHost: localhost\r\n")
            .unwrap();
        stream.flush().unwrap();
        let _ = partial_tx.send(());
        stream.read(&mut [0u8; 1])
    });
    wait_for_channel(
        &mut context,
        &partial_rx,
        Instant::now() + Duration::from_secs(3),
        "partial request write",
    );

    let peer_trigger = spawn_held_client("/close");

    let closed = wait_for_socket_snapshot(
        &mut context,
        &view,
        "closed:true:true:true:true",
        Instant::now() + Duration::from_secs(5),
    );
    assert!(
        closed.contains("closed:true:true:true:true"),
        "explicit close must cancel pending nextRequest/requests and allow port reuse: {closed}"
    );
    assert_peer_closed(peer_one.join().unwrap(), "close must cancel held request 1");
    assert_peer_closed(peer_two.join().unwrap(), "close must cancel held request 2");
    assert_peer_closed(
        peer_partial.join().unwrap(),
        "close must cancel pending partial read",
    );
    assert_peer_closed(
        peer_trigger.join().unwrap(),
        "close must cancel trigger request",
    );
}

#[gpui::test]
fn http_listener_retirement_cancels_multiple_pending_reads_and_requests(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(crate::init);
    crate::set_capabilities(Capabilities::new().network(crate::NetworkGrant::Unrestricted));
    let runtime = ShellRuntime::new_isolated().expect("runtime");
    cx.update(|cx| runtime.set_global(cx));
    let directory = tempfile::tempdir().unwrap();
    std::fs::write(
        directory.path().join("main.js"),
        HTTP_MULTI_PENDING_RETIRE_PROBE,
    )
    .unwrap();
    let window = cx.add_window(|_, _| Empty);
    let mut context = VisualTestContext::from_window(*window.deref(), cx);
    let view_type = context
        .update(|window, cx| {
            let (_scope, _) = crate::scope::enter_runtime(
                &runtime,
                window,
                cx,
                crate::scope::ScopePhase::Event,
                None,
            );
            runtime.load_app(directory.path(), "main.js")
        })
        .expect("load app generation");
    let view = context
        .update(|window, cx| runtime.instantiate_view(&view_type, window, cx))
        .expect("instantiate");
    let rendered = wait_for_socket_snapshot(
        &mut context,
        &view,
        "ready:",
        Instant::now() + Duration::from_secs(3),
    );
    let port = listener_port(&rendered);

    let spawn_held_client = |path: &'static str| {
        thread::spawn(move || {
            let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            write!(
                stream,
                "GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
            stream.read(&mut [0u8; 1])
        })
    };

    let peer_one = spawn_held_client("/held-1");
    let peer_two = spawn_held_client("/held-2");

    let held = wait_for_socket_snapshot(
        &mut context,
        &view,
        "held:2",
        Instant::now() + Duration::from_secs(3),
    );
    assert!(held.contains("held:2"), "{held}");

    let (partial_tx, partial_rx) = mpsc::channel();
    let peer_partial = thread::spawn(move || {
        let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        stream
            .write_all(b"GET /partial HTTP/1.1\r\nHost: localhost\r\n")
            .unwrap();
        stream.flush().unwrap();
        let _ = partial_tx.send(());
        stream.read(&mut [0u8; 1])
    });
    wait_for_channel(
        &mut context,
        &partial_rx,
        Instant::now() + Duration::from_secs(3),
        "partial request write",
    );

    let application = context.update(|_, cx| {
        view.read(cx)
            .application_generation()
            .expect("view generation")
    });
    context.update(|_, cx| runtime.release_application_generation(&application, cx));

    assert_port_rebindable(
        &mut context,
        port,
        Instant::now() + Duration::from_secs(2),
        "retiring a mod with multiple pending connections leaked HTTP listener port",
    );
    assert_peer_closed(
        peer_one.join().unwrap(),
        "retiring a mod must cancel held request 1",
    );
    assert_peer_closed(
        peer_two.join().unwrap(),
        "retiring a mod must cancel held request 2",
    );
    assert_peer_closed(
        peer_partial.join().unwrap(),
        "retiring a mod must cancel pending partial read",
    );
}

const HTTP_CONCURRENCY_CAP_PROBE: &str = r#"
import { View } from "gpui-kit";
import { v_flex } from "gpui-base";
import { listen } from "http";
export default class Probe extends View {
  init(_props, cx) {
    this.state = "pending";
    cx.spawn(async (cx) => {
      try {
        const server = await listen({ host: "127.0.0.1", port: 0 });
        this.state = `ready:${server.port}`;
        cx.notify();
        const held = [];
        for (let index = 0; index < 4; index += 1) {
          held.push(await server.nextRequest());
        }
        let releasedSlot = false;
        let fifthArrivedEarly = false;
        const fifthPromise = server.nextRequest().then((request) => {
          if (!releasedSlot) {
            fifthArrivedEarly = true;
          }
          return request;
        });
        this.state = "held:4";
        cx.notify();
        await cx.sleep(50);
        releasedSlot = true;
        await held[0].respond({
          status: 200,
          headers: { "Content-Type": "text/plain" },
          body: `ok:${held[0].path}`,
        });
        const fifth = await fifthPromise;
        await fifth.respond({
          status: 200,
          headers: { "Content-Type": "text/plain" },
          body: `queued:${fifth.path}`,
        });
        for (let index = 1; index < held.length; index += 1) {
          await held[index].respond({
            status: 200,
            headers: { "Content-Type": "text/plain" },
            body: `ok:${held[index].path}`,
          });
        }
        await server.close();
        this.state = `done:early=${fifthArrivedEarly}`;
      } catch (error) {
        this.state = `rejected:${error.message}`;
      }
      cx.notify();
    });
  }
  render() { return v_flex().child(this.state); }
}
"#;

const HTTP_REMOTE_DISCONNECT_PROBE: &str = r#"
import { View } from "gpui-kit";
import { v_flex } from "gpui-base";
import { listen } from "http";
export default class Probe extends View {
  init(_props, cx) {
    this.state = "pending";
    cx.spawn(async (cx) => {
      try {
        const server = await listen({ host: "127.0.0.1", port: 0 });
        this.state = `ready:${server.port}`;
        cx.notify();
        const dropped = await server.nextRequest();
        this.state = `held:${dropped.path}`;
        cx.notify();
        await cx.sleep(50);
        let respondRejected = false;
        try {
          await dropped.respond({
            status: 200,
            headers: { "Content-Type": "text/plain" },
            body: "x".repeat(65536),
          });
        } catch (_) {
          respondRejected = true;
        }
        this.state = `after-drop:${respondRejected}`;
        cx.notify();
        const healthy = await server.nextRequest();
        await healthy.respond({
          status: 200,
          headers: { "Content-Type": "text/plain" },
          body: `healthy:${healthy.path}`,
        });
        await server.close();
        this.state = `done:${respondRejected}`;
      } catch (error) {
        this.state = `rejected:${error.message}`;
      }
      cx.notify();
    });
  }
  render() { return v_flex().child(this.state); }
}
"#;

#[gpui::test]
fn http_listener_bounds_concurrent_handlers_and_serves_queued_request(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (_runtime, view, mut context) = probe_with_capabilities(
        cx,
        HTTP_CONCURRENCY_CAP_PROBE,
        Capabilities::new().network(crate::NetworkGrant::Unrestricted),
    );
    let rendered = wait_for_socket_snapshot(
        &mut context,
        &view,
        "ready:",
        Instant::now() + Duration::from_secs(3),
    );
    let port = listener_port(&rendered);

    let mut held_clients = Vec::new();
    for index in 0..4 {
        let request =
            format!("GET /slot-{index} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
        held_clients.push((index, thread::spawn(move || http_request(port, &request))));
    }

    let held = wait_for_socket_snapshot(
        &mut context,
        &view,
        "held:4",
        Instant::now() + Duration::from_secs(3),
    );
    assert!(held.contains("held:4"), "{held}");

    let (fifth_sent_tx, fifth_sent_rx) = mpsc::channel();
    let (fifth_resp_tx, fifth_resp_rx) = mpsc::channel();
    let fifth_client = thread::spawn(move || {
        let mut peer =
            std::net::TcpStream::connect(("127.0.0.1", port)).expect("connect 5th client");
        peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        peer.write_all(b"GET /slot-4 HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            .unwrap();
        peer.flush().unwrap();
        let _ = fifth_sent_tx.send(());
        let mut response = String::new();
        peer.read_to_string(&mut response)
            .expect("queued 5th response");
        let _ = fifth_resp_tx.send(response);
    });

    wait_for_channel(
        &mut context,
        &fifth_sent_rx,
        Instant::now() + Duration::from_secs(3),
        "5th request queued on loopback socket",
    );
    for _ in 0..10 {
        context.run_until_parked();
        thread::sleep(Duration::from_millis(1));
    }
    assert!(
        fifth_resp_rx.try_recv().is_err(),
        "5th request must remain queued while all 4 handler slots are occupied"
    );

    context.executor().advance_clock(Duration::from_millis(50));

    let done = wait_for_socket_snapshot(
        &mut context,
        &view,
        "done:early=false",
        Instant::now() + Duration::from_secs(5),
    );
    assert!(
        done.contains("done:early=false"),
        "5th request should only enter handler after a slot frees up: {done}"
    );

    let fifth_response = wait_for_channel(
        &mut context,
        &fifth_resp_rx,
        Instant::now() + Duration::from_secs(3),
        "5th client response",
    );
    fifth_client.join().unwrap();
    assert!(
        fifth_response.starts_with("HTTP/1.1 200") && fifth_response.contains("queued:/slot-4"),
        "{fifth_response}"
    );

    for (index, client) in held_clients {
        let response = client.join().unwrap();
        assert!(
            response.starts_with("HTTP/1.1 200") && response.contains(&format!("ok:/slot-{index}")),
            "slot {index} response mismatch: {response}"
        );
    }
}

#[gpui::test]
fn http_listener_remote_disconnect_rejects_respond_without_killing_listener(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let (_runtime, view, mut context) = probe_with_capabilities(
        cx,
        HTTP_REMOTE_DISCONNECT_PROBE,
        Capabilities::new().network(crate::NetworkGrant::Unrestricted),
    );
    let rendered = wait_for_socket_snapshot(
        &mut context,
        &view,
        "ready:",
        Instant::now() + Duration::from_secs(3),
    );
    let port = listener_port(&rendered);

    let (drop_tx, drop_rx) = mpsc::channel::<()>();
    let dropped_client = thread::spawn(move || {
        let socket = socket2::Socket::new(
            socket2::Domain::IPV4,
            socket2::Type::STREAM,
            Some(socket2::Protocol::TCP),
        )
        .unwrap();
        socket
            .connect(&std::net::SocketAddr::from(([127, 0, 0, 1], port)).into())
            .unwrap();
        socket.set_linger(Some(Duration::ZERO)).unwrap();
        let mut stream: std::net::TcpStream = socket.into();
        stream
            .write_all(b"GET /dropped HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            .unwrap();
        stream.flush().unwrap();
        let _ = drop_rx.recv_timeout(Duration::from_secs(5));
        drop(stream);
    });

    let held = wait_for_socket_snapshot(
        &mut context,
        &view,
        "held:/dropped",
        Instant::now() + Duration::from_secs(3),
    );
    assert!(held.contains("held:/dropped"), "{held}");

    let _ = drop_tx.send(());
    dropped_client.join().unwrap();

    context.executor().advance_clock(Duration::from_millis(50));

    let after_drop = wait_for_socket_snapshot(
        &mut context,
        &view,
        "after-drop:",
        Instant::now() + Duration::from_secs(3),
    );
    assert!(
        after_drop.contains("after-drop:true"),
        "respond() on a disconnected client must reject: {after_drop}"
    );

    let healthy_client = thread::spawn(move || {
        http_request(
            port,
            "GET /healthy HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        )
    });
    let done = wait_for_socket_snapshot(
        &mut context,
        &view,
        "done:true",
        Instant::now() + Duration::from_secs(5),
    );
    assert!(
        done.contains("done:true"),
        "listener must remain healthy after remote disconnect rejection: {done}"
    );
    let healthy_response = healthy_client.join().unwrap();
    assert!(
        healthy_response.starts_with("HTTP/1.1 200")
            && healthy_response.contains("healthy:/healthy"),
        "{healthy_response}"
    );
}

fn probe(
    cx: &mut TestAppContext,
    source: &str,
) -> (
    std::rc::Rc<ShellRuntime>,
    Entity<ScriptView>,
    VisualTestContext,
) {
    probe_with_capabilities(
        cx,
        source,
        Capabilities::new().network_hosts(["127.0.0.1".to_owned()]),
    )
}

fn probe_with_capabilities(
    cx: &mut TestAppContext,
    source: &str,
    capabilities: Capabilities,
) -> (
    std::rc::Rc<ShellRuntime>,
    Entity<ScriptView>,
    VisualTestContext,
) {
    cx.update(crate::init);
    crate::set_capabilities(capabilities);
    let runtime = ShellRuntime::new_isolated().expect("runtime");
    runtime.use_direct_http_for_tests();
    cx.update(|cx| runtime.set_global(cx));
    let view_type = runtime.load_source("network.js", source).expect("load");
    let window = cx.add_window(|_, _| Empty);
    let mut context = VisualTestContext::from_window(*window.deref(), cx);
    let view = context
        .update(|window, cx| runtime.instantiate_view(&view_type, window, cx))
        .expect("instantiate");
    (runtime, view, context)
}

fn draw(context: &mut VisualTestContext, view: &Entity<ScriptView>) {
    let view = view.clone();
    context.draw(
        gpui::Point::default(),
        gpui::size(gpui::px(400.), gpui::px(300.)),
        move |_, _| view.into_any_element(),
    );
}

fn wait_for_socket_snapshot(
    context: &mut VisualTestContext,
    view: &Entity<ScriptView>,
    expected: &str,
    deadline: Instant,
) -> String {
    // The socket reactor wakes the work from outside GPUI's test scheduler.
    loop {
        context.run_until_parked();
        draw(context, view);
        let rendered = snapshot(context, view);
        if rendered.contains(expected) || Instant::now() >= deadline {
            return rendered;
        }
        thread::sleep(Duration::from_millis(1));
    }
}

fn snapshot(context: &mut VisualTestContext, view: &Entity<ScriptView>) -> String {
    context.update(|_, cx| {
        view.read(cx)
            .snapshot()
            .map(crate::RenderSnapshot::debug_tree)
            .unwrap_or_default()
    })
}

struct Empty;

impl gpui::Render for Empty {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        gpui::div()
    }
}
