// Runs the mod's modules against the temporary mm started by dev/e2e.py.
import { endpoint } from "../api.js";
import { Hub } from "../chat.js";
import { openEvents } from "../events.js";
import { calls, state } from "herdr";
import { shareSpace } from "../share.js";
import { randomUUID } from "crypto";
import { tmpdir } from "node:os";
import { createInterface } from "node:readline";

const assert = (x, m) => { if (!x) throw Error("FAIL: " + m); };
const until = async (f, what) => { for (let i = 0; i < 150; i++) { const v = await f(); if (v) return v; await new Promise((r) => setTimeout(r, 100)); } throw Error("timeout: " + what); };
const env = JSON.parse(process.env.TEST_CTX);
let requests = 0;
const realFetch = fetch;
globalThis.fetch = (...a) => (requests++, realFetch(...a));

const local = await endpoint();
const status = await (await realFetch(local.url + "/v1/status", { headers: { Authorization: "Bearer " + local.token } })).json();
const hub = new Hub(), cat = { account: status.account.id, email: env.email, companies: [{ slug: env.slug, name: "Arca", user: env.user }], projects: { [env.slug]: [{ id: "hello-world" }] } };
await hub.load(cat, true);
const d = hub.company(env.slug), founder = d.people.find((p) => p.handle === "founder");
assert(founder?.id && !d.people.some((p) => p.id === env.user), "people without me");
assert(d.asks.some((a) => a.title === "mm review" && hub.toMe(d, a)), "asks for me");
const group = d.convs.find((c) => c.kind === "group");
assert(group, "group conversation");

// A light tick is one request per company; nothing is read while the conversation is unchanged.
requests = 0; await hub.load(cat, false);
assert(requests === (hub.outbox ? 4 : 3), "light tick: " + requests); // two identity checks bracket conversations and optional outbox

const cx = { spawn: (f) => f(cx), notify() {} };
hub.cat = cat;
await hub.show(cx, { slug: env.slug, kind: "group", title: "geral", with: group.channel });
await hub.send(cx, "teste do painel", () => {});
await until(async () => { await hub.load(cat, false); return hub.messages.at(-1)?.body === "teste do painel"; }, "group message read back");
assert(hub.messages.at(-1).author_id === env.user && hub.messages.at(-1).author_kind === "human", "posted as the person");
requests = 0; await hub.load(cat, false);
assert(requests === (hub.outbox ? 4 : 3), "no read when unchanged: " + requests);

// DM, then "Ask their agent": the request shows up in the DM as an ask.
await hub.show(cx, { slug: env.slug, kind: "dm", title: "founder", with: "@founder", person: "founder" });
await hub.send(cx, "oi founder", () => {});
hub.open.ask = true;
await hub.send(cx, "Gera os testes de frete\npor região", () => {});
await until(async () => { await hub.load(cat, true); return hub.messages.some((m) => m.kind === "ask" && m.ask.title === "Gera os testes de frete"); }, "ask in the DM");
assert(hub.messages.some((m) => m.body === "oi founder"), "dm message");

const a = hub.company(env.slug).asks.find((x) => x.title === "mm review");
if (hub.outbox) {
  // My agent answers someone else's ask: mm holds it (outbox_v1); "For you" stops it, then sends it.
  const api = (await import("../api.js")), ep = await api.endpoint(), post = (path, body) => fetch(ep.url + path, { method: "POST",
    headers: { Authorization: "Bearer " + ep.token, "Content-Type": "application/json" }, body: JSON.stringify(body) }).then((r) => r.json());
  const sid = randomUUID();
  // Outside the mapped folder, so the inbox_open item below still goes to the App.
  await post("/v1/sessions", { session_id: sid, cwd: tmpdir(), pid: process.pid, harness: "pi" });
  const reply = (status, result) => post("/mcp", { jsonrpc: "2.0", id: 1, method: "tools/call", params: { name: "reply", arguments: { company: env.slug, session_id: sid, id: a.id, status, result } } });
  await reply("done", "Feito pelo agente."); // straight from "sent": mm accepts it first when it sends
  await until(async () => { await hub.load(cat, false); return hub.outbox.items.some((o) => o.request_id === a.id && o.send_at); }, "held answer: " + JSON.stringify(hub.outbox));
  const o = hub.outbox.items.find((o) => o.request_id === a.id);
  assert(o.result === "Feito pelo agente." && hub.company(env.slug).asks.find((x) => x.id === a.id)?.status !== "done", "not sent while held");
  await hub.outboxDo(cx, o.id, "hold");
  assert(hub.outbox.items.find((x) => x.id === o.id)?.send_at === null, "stopped: " + JSON.stringify(hub.outbox) + hub.error);
  await hub.outboxDo(cx, o.id, "send");
  assert(!hub.outbox.items.some((x) => x.id === o.id), "sent: " + hub.error);
  await fetch(ep.url + "/v1/sessions/" + sid, { method: "DELETE", headers: { Authorization: "Bearer " + ep.token } }); // a live agent would take the next item
} else await hub.answer(cx, env.slug, a, "done", "Feito por aqui."); // One-step answer of an ask addressed to me.
await until(async () => { await hub.load(cat, true); return hub.company(env.slug).asks.find((x) => x.id === a.id)?.status === "done"; }, "ask answered");

// Space Pass: invite a guest to a space, list and revoke.
const { id: space } = await hub.call(env.slug, "/spaces", "POST", { project: "hello-world", name: "Revisão", branch: "main" });
await until(async () => { await hub.load(cat, false); return hub.company(env.slug).convs.some((c) => c.channel === "space:" + space); }, "space conversation");
await hub.show(cx, { slug: env.slug, kind: "space", title: "Revisão", with: "space:" + space });
const made1 = await hub.call(env.slug, "/spaces/" + space + "/passes", "POST", { guest_name: "Guest", ttl_hours: 24 });
await hub.passes(env.slug, space);
assert(made1.join_url && hub.pass.items.some((p) => p.guest_name === "Guest"), "pass listed: " + JSON.stringify(hub.pass));
assert(hub.outbox === null || Array.isArray(hub.outbox.items), "outbox: " + JSON.stringify(hub.outbox));
await hub.revoke(cx, env.slug, space, made1.pass_id ?? hub.pass.items[0].id);
assert(hub.pass.items.every((p) => p.status === "revoked"), "pass revoked: " + JSON.stringify(hub.pass.items));

// Share from the Spaces list: a local space goes to the hub once, then gets a guest link.
state.spaces = [{ id: "w1", name: "Frete", folder: "/tmp/mm-frete" }];
state.shared["mm.catalog"] = { ...cat, projects: { [env.slug]: [{ id: "hello-world", folder: "/tmp/mm-frete" }] } };
const s1 = await shareSpace("w1"), s2 = await shareSpace("w1");
const made = (await hub.call(env.slug, "/spaces?project=hello-world")).items.filter((s) => s.name === "Frete");
assert(s1.join_url && s2.join_url && s1.join_url !== s2.join_url && made.length === 1, "share from the list: " + JSON.stringify(made));
state.spaces = []; state.shared = {};

// Events: inbox_open, the way main.js subscribes.
const events = [];
const stream = await openEvents(await endpoint(), "inbox_open", (kind, data) => events.push([kind, data]));
const running = stream.run();
await until(() => events.some(([k]) => k === "status"), "status frame");
console.log("READY");
// e2e.py now sends an item to this device; the App must open an agent and report it.
const want = (await createInterface({ input: process.stdin })[Symbol.asyncIterator]().next()).value.trim();
const ev = await until(() => events.find(([k, v]) => k === "inbox_open" && v.inbox_item === want)?.[1], "inbox_open");
const { openInbox } = await import("../inbox.js");
const handle = openInbox(ev);
const [name, args] = calls.find(([n]) => n === "space.new" || n === "tab.new");
assert(name === "space.new" && args.folder === ev.cwd && args.argv.at(-1) === "pi" && args.argv.includes("MEGAMIND_SPAWN_COMMAND=" + ev.id), "opens pi with mm env");
const ep = await endpoint();
const r = await realFetch(ep.url + "/v1/inbox-open/" + ev.id + "/result", { method: "POST", headers: { Authorization: "Bearer " + ep.token, "Content-Type": "application/json" }, body: JSON.stringify({ ok: true, terminal_handle: handle }) });
assert(r.status === 204, "result accepted");
stream.close(); await running.catch(() => null);
console.log("INBOX", ev.inbox_item);
