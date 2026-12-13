// mm's event stream (GET /v1/events, SSE) over a raw loopback socket: fetch() only returns whole
// bodies; HTTP/1.0 keeps the body unchunked. handle=inbox_open makes this App the one that opens
// agents for incoming items (mm falls back to a headless agent when no App listens).
import net from "net";
import { Buffer } from "buffer";

export async function openEvents(api, handle, onEvent) {
  const url = new URL(api.url), sock = await net.connect(url.hostname, Number(url.port));
  await sock.write(`GET /v1/events?handle=${handle} HTTP/1.0\r\nHost: ${url.host}\r\nAuthorization: Bearer ${api.token}\r\n\r\n`);
  let buf = new Uint8Array(0), head = true;
  // Frames end at a blank line; bytes are decoded per whole frame so UTF-8 never splits.
  const next = (sep) => {
    for (let i = 0; i + sep.length <= buf.length; i++) if (sep.every((b, j) => buf[i + j] === b)) {
      const part = Buffer.from(buf.slice(0, i)).toString("utf8"); buf = buf.slice(i + sep.length); return part;
    }
    return null;
  };
  return {
    close: () => sock.close(),
    async run() { // resolves when the stream ends; throws on a refused stream
      for (let chunk; (chunk = await sock.read(65536)) !== null;) {
        const b = new Uint8Array(buf.length + chunk.length); b.set(buf); b.set(chunk, buf.length); buf = b;
        if (head) {
          const h = next([13, 10, 13, 10]);
          if (h === null) continue;
          if (!/^HTTP\/1\.[01] 200/.test(h)) throw Error("mm refused the stream: " + h.split("\r\n")[0]);
          head = false;
        }
        for (let f; (f = next([10, 10])) !== null;) {
          const kind = /^event:\s*(.*)$/m.exec(f)?.[1].trim() || "message";
          const data = f.split("\n").filter((l) => l.startsWith("data:")).map((l) => l.slice(5).trim()).join("");
          try { if (data) onEvent(kind, JSON.parse(data)); } catch (e) { console.warn("mm event", kind, e); }
        }
      }
    },
  };
}
