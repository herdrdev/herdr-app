// Data of the Megamind chat: mm's person API (/v1/companies/{slug}/…) and the asks inbox
// (/hub/{slug}/me/requests). Contract: megamind/wiki/contrato-hub.md. Conversations every tick
// (one call per company); people and asks every 30 s or when mm says something changed.
// Keep private content in memory only; persist read markers per account and company.
import { checking, window as appWindow } from "herdr";
import { connect, endpoint, signedOut } from "./api.js";
import { randomUUID } from "crypto";

export const ACTIVE = ["sent", "accepted", "in_progress"];
const esc = encodeURIComponent;

export class Hub {
  constructor(clear = () => {}) {
    this.clear = clear;
    this.generation = 0;
    // Old releases stored previews and people before validating a login. Never restore them.
    if (localStorage.getItem("cache")) localStorage.setItem("cache", "");
    this.reset(null);
  }

  reset(account) {
    this.generation++;
    this.cat = null;
    this.legacyOutbox = false;
    Object.assign(this, { account, companies: [], api: null, open: null, messages: [], outbox: undefined,
      reply: null, pass: null, busy: false, fresh: false, joined: false, error: "", hint: "Loading…", fullAt: 0 });
    this.seen = {};
    if (account) {
      try {
        const v = JSON.parse(localStorage.getItem("seen:" + account) || "{}");
        if (v && typeof v === "object" && !Array.isArray(v)) this.seen = v;
      } catch {} // Bad read markers must not block opening chat.
    }
    this.clear(account);
  }

  company(slug) { return this.companies.find((d) => d.slug === slug); }
  unread(c, slug) { return Boolean(c?.last_message_at) && c.last_message_at > (this.seen[JSON.stringify([slug, c.channel])] ?? ""); }
  toMe(d, a) { return a.to_owner === d.me; }
  // Asks between me and person p (p = null: my own agents asking me), newest first.
  asks(d, p) {
    const is = (id) => (p ? id === p.id : id === d.me);
    return d.asks.filter((a) => a.to_kind === "actor" && (a.to_owner === d.me ? is(a.from_owner) : p && a.from_owner === d.me && is(a.to_owner)));
  }
  call(slug, path, method, data) { return this.api("/v1/companies/" + esc(slug) + path, method, data); }

  refresh(cx, cat, full) {
    const account = cat?.account || null;
    if (account !== this.account) { this.reset(account); cx.notify(); }
    this.cat = cat;
    if (checking()) return;
    if (!account) { this.hint = signedOut; cx.notify(); return; }
    if (appWindow()?.visible === false) return;
    if (this.loading) { this.again = !!(this.again || full); return; }
    this.loading = true;
    cx.spawn(async (cx) => {
      try { await this.load(cat, full || Date.now() - this.fullAt > 3e4); }
      catch (e) {
        if (this.account === account) {
          this.api = null;
          if (e.identity) this.reset(null);
          this.hint = e.message || "Could not read Megamind.";
        }
      } finally {
        this.loading = false; cx.notify();
        if (this.again !== undefined) { const f = this.again; this.again = undefined; this.refresh(cx, this.cat, f); }
      }
    });
  }

  async load(cat, full) {
    if (!cat?.account) { this.reset(null); throw Error(signedOut); }
    if (cat.account !== this.account) this.reset(cat.account);
    const generation = this.generation;
    let api;
    try { api = await connect(cat.email, cat.account); }
    catch (e) {
      if (e.identity && generation === this.generation) { this.reset(null); this.hint = e.message; }
      throw e;
    }
    if (generation !== this.generation) return;
    full ||= !this.fullAt;
    // Old mm builds returned all accounts' drafts, even with an account header.
    const scoped = api.features.includes("account_outbox_v1");
    const outbox = scoped ? await api("/v1/outbox") : null;
    const companies = await Promise.all((cat.companies ?? []).map(async (c) => {
      const old = this.company(c.slug);
      const same = old && old.me === c.user && (old.guest != null) === (c.role === "guest");
      const all = full || !same || !!old.error;
      const d = { asks: [], people: [], convs: [], ...(same && old), slug: c.slug, name: c.name || c.slug, me: c.user, error: "",
        guest: c.role === "guest" ? c.expires_at || "" : null };
      try {
        const base = "/v1/companies/" + esc(c.slug);
        const [convs, people, asks] = await Promise.all([api(base + "/conversations"), all && api(base + "/people"),
          all && api("/hub/" + esc(c.slug) + "/me/requests?box=all&limit=30")]);
        d.convs = convs.items;
        const me = people && people.items.find((p) => p.id === d.me);
        if (people) [d.people, d.mine] = [people.items.filter((p) => p.id !== d.me && p.handle), [me?.name, me?.handle].filter(Boolean)];
        if (asks) d.asks = asks.items;
      } catch (e) { if (e.identity) throw e; d.error = e.message; }
      return d;
    }));
    await api.verify();
    if (generation !== this.generation) return;
    if (this.open && !companies.some((d) => d.slug === this.open.slug && d.me === this.company(d.slug)?.me)) {
      this.reset(cat.account);
      return;
    }
    const bound = async (...args) => {
      const result = await api(...args);
      if (generation !== this.generation) throw Error("The account changed.");
      return result;
    };
    Object.assign(this, { companies, outbox, legacyOutbox: !scoped && api.features.includes("outbox_v1"), api: Object.assign(bound, { verify: api.verify }), hint: "" });
    if (full) this.fullAt = Date.now();
    if (this.open) await this.read();
  }

  // o = { slug, kind: "group" | "dm" | "space" | "own", title, with?: channel or "@handle", person?, ask?, project? }
  show(cx, o) {
    Object.assign(this, { open: o, messages: [], reply: null, error: "", pass: null });
    if (!this.api) { this.hint = "Offline. Reconnecting…"; return; }
    return cx.spawn(async (cx) => {
      try { await Promise.all([this.read(), o.kind === "space" && this.company(o.slug)?.guest == null && this.passes(o.slug, o.with.slice(6)).catch(() => {})]); }
      catch (e) {
        if (this.open === o && e.identity) this.reset(null);
        else if (this.open === o) o.readError = e.message;
      }
      cx.notify();
    });
  }

  // Reads (since the last item) only when the conversation moved since the last read.
  async read() {
    const o = this.open, d = this.company(o?.slug), c = d?.convs.find((x) => x.channel === o.with || "@" + x.handle === o.with && x.kind === "dm");
    if (!d || !o.with || o.read >= (c?.last_message_at ?? "")) return;
    const request = o.request = (o.request || 0) + 1;
    const api = this.api;
    const prior = this.messages, last = prior.at(-1)?.id;
    const r = await this.call(d.slug, "/conversations/" + esc(o.with) + "/messages" + (last ? "?since=" + esc(last) : ""));
    await api.verify();
    if (this.open !== o || request !== o.request) return;
    const add = r.items.filter((m) => !prior.some((x) => x.id === m.id));
    this.messages = prior.concat(add).slice(-300);
    this.fresh ||= add.length > 0;
    o.read = c?.last_message_at ?? "";
    o.readError = "";
    if (c) {
      this.seen[JSON.stringify([d.slug, c.channel])] = o.read;
      localStorage.setItem("seen:" + this.account, JSON.stringify(this.seen));
    }
  }

  act(cx, fn) {
    if (this.busy) return;
    if (!this.api) { this.error = "Offline. Wait for reconnection and try again."; cx.notify(); return; }
    const generation = this.generation;
    this.busy = true; this.error = ""; cx.notify();
    return cx.spawn(async (cx) => {
      try {
        await fn();
        if (this.generation !== generation) return;
        if (this.open) this.open.read = undefined;
        this.refresh(cx, this.cat, true);
      } catch (e) {
        if (this.generation !== generation) return;
        if (e.identity) this.reset(null);
        this.error = e.message || "Could not finish.";
      }
      this.busy = false; cx.notify();
    });
  }

  // sent -> accepted | declined | done (with a result: answered in one step); accepted -> in_progress | done | failed.
  answer(cx, slug, ask, status, result, done) {
    return this.act(cx, async () => { await this.api("/hub/" + esc(slug) + "/me/requests/" + esc(ask.id) + "/reply", "POST", { status, result }); this.reply = null; done?.(); });
  }

  // Space Pass: guests of a space (members revoke), and joining or leaving one (guests).
  async passes(slug, space) {
    const o = this.open;
    const { items } = await this.call(slug, "/spaces/" + esc(space) + "/passes");
    if (o && this.open === o && o.slug === slug && o.with === "space:" + space) this.pass = { space, items };
  }
  revoke(cx, slug, space, id) { return this.act(cx, async () => { await this.call(slug, "/spaces/" + esc(space) + "/passes/" + esc(id), "DELETE"); await this.passes(slug, space); }); }
  // mm's site session ended: sign in again in the browser.
  signIn(cx) { return cx.spawn(async (cx) => { const ep = await endpoint(); ep && await fetch(ep.url + "/v1/account/login", { method: "POST",
    headers: { Authorization: "Bearer " + ep.token, "Content-Type": "application/json" }, body: JSON.stringify({ open_browser: true }) }).catch(() => null);
    this.hint = "Finish signing in in the browser."; cx.notify(); }); }
  outboxDo(cx, id, verb, data) {
    return this.act(cx, async () => { await this.api("/v1/outbox/" + esc(id) + (verb ? "/" + verb : ""), verb ? "POST" : "DELETE", data); this.outbox = await this.api("/v1/outbox"); });
  }
  autoReply(cx, auto) { return this.act(cx, async () => { await this.api("/v1/outbox/settings", "PUT", { auto }); this.outbox = await this.api("/v1/outbox"); }); }
  join(cx, join_url, done) { return this.act(cx, async () => { await this.api("/v1/passes/join", "POST", { join_url }); this.joined = true; done(); }); }
  leave(cx, slug) { return this.act(cx, () => this.api("/v1/passes/" + esc(slug), "DELETE")); }

  send(cx, text, done) {
    const o = this.open, r = this.reply, body = text.trim(), d = this.company(o?.slug);
    if (!body || !d) return;
    if (r) return this.answer(cx, r.slug, r.ask, "done", body, done);
    // "Ask their agent": a tracked request in the person's inbox; their mm opens an agent.
    const key = JSON.stringify([o.ask, o.project, body]);
    if (o.pending?.key !== key) o.pending = { key, id: randomUUID() };
    if (o.with) return this.act(cx, async () => {
      if (o.ask) await this.call(d.slug, "/requests", "POST", { to: o.with, title: body.split("\n")[0].slice(0, 120), body, request_id: o.pending.id,
        project_id: o.project || this.cat?.projects?.[d.slug]?.[0]?.id });
      else await this.call(d.slug, "/messages", "POST", { to: o.with, body, request_id: o.pending.id });
      if (this.open === o) { o.pending = null; done(); }
    });
  }
}
