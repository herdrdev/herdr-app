// Data of the Megamind chat: mm's person API (/v1/companies/{slug}/…) and the asks inbox
// (/hub/{slug}/me/requests). Contract: megamind/wiki/contrato-hub.md. Conversations every tick
// (one call per company); people and asks every 30 s or when mm says something changed.
// Shown from a local cache first.
import { checking, window as appWindow } from "herdr";
import { connect } from "./api.js";
import { randomUUID } from "crypto";

export const ACTIVE = ["sent", "accepted", "in_progress"];
const load = (k) => JSON.parse(localStorage.getItem(k) || "null"), save = (k, v) => localStorage.setItem(k, JSON.stringify(v));
const esc = encodeURIComponent;

export class Hub {
  companies = load("cache") ?? []; seen = load("seen"); messages = []; open = null; reply = null; hint = "Loading…";

  company(slug) { return this.companies.find((d) => d.slug === slug); }
  unread(c) { return Boolean(c?.last_message_at) && c.last_message_at > (this.seen?.[c.channel] ?? ""); }
  toMe(d, a) { return a.to_owner === d.me; }
  // Asks between me and person p (p = null: my own agents asking me), newest first.
  asks(d, p) {
    const is = (id) => (p ? id === p.id : id === d.me);
    return d.asks.filter((a) => a.to_kind === "actor" && (a.to_owner === d.me ? is(a.from_owner) : p && a.from_owner === d.me && is(a.to_owner)));
  }
  call(slug, path, method, data) { return this.api("/v1/companies/" + esc(slug) + path, method, data); }

  refresh(cx, cat, full) {
    if (!cat || checking() || appWindow()?.visible === false) return;
    if (this.loading) return void (this.again = this.again || full || 0);
    this.loading = true;
    cx.spawn(async (cx) => {
      try { await this.load(cat, full || Date.now() - (this.fullAt ?? 0) > 3e4); this.hint = ""; }
      catch (e) { this.api = null; this.hint = e.message || "Could not read Megamind."; }
      this.loading = false; cx.notify();
      if (this.again !== undefined) { const f = this.again; this.again = undefined; this.refresh(cx, cat, f); }
    });
  }

  async load(cat, full) {
    if (!this.api || this.email !== cat.email || Date.now() - this.at > 6e4) Object.assign(this, { api: await connect(cat.email), email: cat.email, at: Date.now() });
    if (full) this.fullAt = Date.now();
    // Answers my agents wrote to other people wait in mm's outbox (outbox_v1) and go out by themselves after a while.
    if (this.outbox === undefined) this.outbox = (await this.api("/v1/status").catch(() => null))?.features?.includes("outbox_v1") ? { items: [] } : null;
    if (this.outbox) this.outbox = await this.api("/v1/outbox").catch(() => this.outbox);
    this.companies = await Promise.all((cat.companies ?? []).map(async (c) => {
      const d = { asks: [], people: [], convs: [], ...this.company(c.slug), slug: c.slug, name: c.name || c.slug, me: c.user, error: "",
        // Space Pass: a guest company scoped to one space until expires_at; the hub returns only that space.
        guest: c.role === "guest" ? c.expires_at || "" : null };
      try {
        const [convs, people, asks] = await Promise.all([this.call(c.slug, "/conversations"), full && this.call(c.slug, "/people"),
          full && this.api("/hub/" + esc(c.slug) + "/me/requests?box=all&limit=30")]);
        d.convs = convs.items;
        const me = people && people.items.find((p) => p.id === d.me);
        if (people) [d.people, d.mine] = [people.items.filter((p) => p.id !== d.me && p.handle), [me?.name, me?.handle].filter(Boolean)];
        if (asks) d.asks = asks.items;
      } catch (e) { d.error = e.message; }
      return d;
    }));
    save("cache", this.companies);
    if (!this.seen) { this.seen = {}; for (const d of this.companies) for (const c of d.convs) this.seen[c.channel] = c.last_message_at; }
    if (this.open) await this.read();
    save("seen", this.seen);
  }

  // o = { slug, kind: "group" | "dm" | "space" | "own", title, with?: channel or "@handle", person?, ask?, project? }
  show(cx, o) {
    Object.assign(this, { open: o, messages: [], reply: null, error: "", pass: null });
    return cx.spawn(async (cx) => {
      try { await Promise.all([this.read(), o.kind === "space" && this.company(o.slug)?.guest == null && this.passes(o.slug, o.with.slice(6)).catch(() => (this.pass = null))]); }
      catch (e) { this.error = e.message; }
      cx.notify();
    });
  }

  // Reads (since the last item) only when the conversation moved since the last read.
  async read() {
    const o = this.open, d = this.company(o?.slug), c = d?.convs.find((x) => x.channel === o.with || "@" + x.handle === o.with && x.kind === "dm");
    if (c) this.seen[c.channel] = c.last_message_at;
    if (!d || !o.with || o.read >= (c?.last_message_at ?? "")) return;
    o.read = c?.last_message_at ?? "";
    const prior = this.messages, last = prior.at(-1)?.id;
    const r = await this.call(d.slug, "/conversations/" + esc(o.with) + "/messages" + (last ? "?since=" + esc(last) : ""));
    if (this.open !== o) return;
    const add = r.items.filter((m) => !prior.some((x) => x.id === m.id));
    this.messages = prior.concat(add).slice(-300);
    this.fresh ||= add.length > 0;
  }

  act(cx, fn) {
    if (!this.api || this.busy) return;
    this.busy = true; this.error = ""; cx.notify();
    return cx.spawn(async (cx) => {
      try { await fn(); if (this.open) this.open.read = ""; this.refresh(cx, this.cat, true); } catch (e) { this.error = e.message || "Could not finish."; }
      this.busy = false; cx.notify();
    });
  }

  // sent -> accepted | declined | done (with a result: answered in one step); accepted -> in_progress | done | failed.
  answer(cx, slug, ask, status, result, done) {
    return this.act(cx, async () => { await this.api("/hub/" + esc(slug) + "/me/requests/" + esc(ask.id) + "/reply", "POST", { status, result }); this.reply = null; done?.(); });
  }

  // Space Pass: one-time invites to a space (members), and joining or leaving one (guests).
  async passes(slug, space) { this.pass = { space, items: (await this.call(slug, "/spaces/" + esc(space) + "/passes")).items, made: this.pass?.space === space ? this.pass.made : null }; }
  invite(cx, slug, space, guest_name, ttl_hours) {
    return this.act(cx, async () => { const r = await this.call(slug, "/spaces/" + esc(space) + "/passes", "POST", { guest_name, ttl_hours }); await this.passes(slug, space); this.pass.made = r; });
  }
  revoke(cx, slug, space, id) { return this.act(cx, async () => { await this.call(slug, "/spaces/" + esc(space) + "/passes/" + esc(id), "DELETE"); await this.passes(slug, space); }); }
  // One click: a one-day guest link to this space, copied.
  share(cx, slug, space, copy) {
    return this.act(cx, async () => { const r = await this.call(slug, "/spaces/" + esc(space) + "/passes", "POST", { guest_name: "Guest", ttl_hours: 24 }); copy(r.join_url); await this.passes(slug, space); this.pass.made = r; });
  }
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
    if (o.with) return this.act(cx, async () => {
      if (o.ask) await this.call(d.slug, "/requests", "POST", { to: o.with, title: body.split("\n")[0].slice(0, 120), body, request_id: randomUUID(),
        project_id: o.project || this.cat?.projects?.[d.slug]?.[0]?.id });
      else await this.call(d.slug, "/messages", "POST", { to: o.with, body, request_id: randomUUID() });
      done();
    });
  }
}
