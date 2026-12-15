import { View, div, image, svg } from "gpui-kit";
import { v_flex, h_flex, Input, InputState, ScrollHandle } from "gpui-base";
import { run, theme, shared, setShared, checking, spaces, closeOverlay, props } from "herdr";
import { destination, shareSpace } from "./share.js";
import { Hub, ACTIVE } from "./chat.js";
import { endpoint, signedOut } from "./api.js";
import { openEvents } from "./events.js";
import { openInbox, projectOf } from "./inbox.js";

// Right column: the Megamind chat (prototype: megamind/prototypes/megamind-chat.html).
const ICON = (n) => n === "agent" ? "icons/pi.svg" : (/^(chat|hash|enter)$/.test(n) ? "mods/mm-space/" : "mods/workspace-chrome/") + n + ".svg";
const FACES = ["#b9d6f5", "#f4cfa4", "#c4e5b7", "#dcc6f1", "#f3c1c1", "#c9e3e6"];
const STEPS = { sent: "sent", accepted: "accepted", in_progress: "in progress", done: "done" };
const ENDED = { declined: "declined", failed: "failed", expired: "expired" };
const ANSWER = { accepted: "Approved.", declined: "Declined.", done: "Done." };
const lines = (s) => (s || "").replace(/\*\*/g, "").split(/\n+/).map((l) => l.trim()).filter(Boolean);
const agents = (n) => n + (n === 1 ? " agent" : " agents");
const text = (size, color, s) => div().text_size(size).text_color(color).child(s ?? "");
const stop = (el) => el.on_mouse_down("left", (_e, cx) => cx.stop_propagation()); // the column moves the window (main.json)
// The shown space's project in that company: where "Ask the agent" asks.
const here = (slug) => { const s = spaces().find((s) => s.active && !s.machine); return (s && projectOf(s, slug)) || undefined; };

function when(iso) {
  const d = new Date(iso), now = new Date(), pad = (n) => String(n).padStart(2, "0");
  if (!iso || isNaN(d)) return "";
  if (d.toDateString() === now.toDateString()) return pad(d.getHours()) + ":" + pad(d.getMinutes());
  return new Date(now - 864e5).toDateString() === d.toDateString() ? "yesterday" : pad(d.getDate()) + "/" + pad(d.getMonth() + 1);
}

export default class MegamindChat extends View {
  init(initial, cx) {
    const popup = props()?.share ? props() : initial;
    if (popup?.share) return this.initShare(popup);
    this.hub = new Hub((account) => {
      this.filter = account && localStorage.getItem("filter:" + account) || "all";
      this.expanded = new Set(); this.joining = false; this.team = null;
      this.compose?.set_value(""); this.joinUrl?.set_value(""); this.search?.set_value("");
    });
    this.search = InputState.new({ placeholder: "Search people or conversations" });
    this.search.on("change", (_e, cx) => cx.notify());
    this.compose = InputState.new({ placeholder: "Write a message…" });
    this.compose.on("submit", (_e, cx) => { const v = this.compose.value(); this.hub.send(cx, v, () => this.compose.value() === v && this.compose.set_value("")); });
    this.scroll = ScrollHandle.new();
    this.joinUrl = InputState.new({ placeholder: "Paste the Space Pass link" });
    this.joinUrl.on("submit", (_e, cx) => this.hub.join(cx, this.joinUrl.value().trim(), () => { this.joinUrl.set_value(""); this.joining = false; }));
    if (checking()) return;
    const tick = (cx, full) => { this.hub.cat = shared("mm.catalog"); this.hub.refresh(cx, this.hub.cat, full); this.listen(cx); };
    cx.timer.after(0, (cx) => tick(cx, true));
    cx.timer.every(5000, (cx) => tick(cx));
    cx.timer.every(1000, (cx) => this.hub.outbox?.items?.some((o) => o.send_at) && cx.notify()); // countdowns
  }

  async close() { this.closed = true; this.stream?.close?.(); }

  // A separate view, without a Hub. Opening it must never create a guest pass.
  initShare(props) {
    this.share = { id: props.share };
    try { this.share.target = destination(props.share); }
    catch (e) { this.share.error = e.message; }
  }

  copyPass(cx) {
    const s = this.share;
    if (checking() || s.busy || !s.target || s.join_url || s.error) return;
    s.busy = true; cx.notify();
    cx.spawn(async (cx) => {
      try {
        const r = await shareSpace(s.id, s.target);
        if (this.closed || shared("mm.catalog")?.account !== s.target.account) return;
        if (!r.join_url) throw Error("No link returned.");
        cx.write_to_clipboard(r.join_url);
        Object.assign(s, r);
      } catch (e) { s.error = e.message || "Could not make the link."; }
      finally { s.busy = false; cx.notify(); }
    });
  }

  shareView(t) {
    const s = this.share, target = s.target;
    const error = target && shared("mm.catalog")?.account !== target.account ? "Account changed. Reopen Share." : s.error;
    return v_flex().id("mm-share").size_full().p(14).gap(7).bg(t.popover ?? t.chrome).text_color(t.foreground).text_size(13)
      .child(div().font_semibold().truncate().child(error ? "Could not share" : s.join_url ? "Link copied" : "Share " + target?.name))
      .when(!!target && !error, (el) => el.child(text(12, t.muted, `${target.company} / ${target.project} · ${target.branch}`).truncate()))
      .child(text(12.5, error ? t.blocked : t.muted, error || (s.join_url ? "One use. Expires " + when(s.expires_at) + "." : "Anyone with this single-use link can join as a guest for one day.")))
      .child(div().flex_1()).child(h_flex().gap(6).justify_end()
        .child(this.button(t, "share-ok", error || s.join_url ? "Done" : "Cancel", () => closeOverlay(props().overlay)))
        .when(!error && !s.join_url, (el) => el.child(this.button(t, "share-copy", s.busy ? "Creating…" : "Copy guest link", (cx) => this.copyPass(cx), true))));
  }

  // The App that opens agents (inbox_open); chat and hub_inbox say something changed.
  listen(cx) {
    if (this.stream) return;
    this.stream = true;
    cx.spawn(async (cx) => {
      try {
        const api = await endpoint();
        this.stream = api && await openEvents(api, "inbox_open", (kind, ev) => {
          if (kind === "account" || kind === "status") {
            const account = ev.signed_in ? ev.account?.id : null;
            if (this.hub.account !== account) { this.hub.reset(null); cx.notify(); }
            if (kind === "account" || account !== (shared("mm.catalog")?.account ?? null)) {
              setShared("mm.sessionChanged", Date.now());
            }
          }
          if (kind === "inbox_open") this.inbox(cx, api, ev);
          if (["chat", "hub_inbox", "inbox_open", "outbox"].includes(kind)) this.hub.refresh(cx, this.hub.cat, kind !== "chat");
        });
        if (this.closed) this.stream?.close();
        else await this.stream?.run();
      } catch (e) { console.warn("mm-space events", e); }
      this.stream = null;
    });
  }

  inbox(cx, api, ev) {
    const done = shared("mm.inbox") ?? []; // several copies of this panel may listen; the first claims it
    if (done.includes(ev.id)) return;
    setShared("mm.inbox", [ev.id, ...done].slice(0, 30));
    let result;
    try { result = { ok: true, terminal_handle: openInbox(ev) }; } catch (e) { console.warn("inbox_open", e); result = { ok: false, error_code: "app_failed" }; }
    cx.spawn(() => fetch(api.url + "/v1/inbox-open/" + encodeURIComponent(ev.id) + "/result", { method: "POST",
      headers: { Authorization: "Bearer " + api.token, "Content-Type": "application/json" }, body: JSON.stringify(result) }).catch(() => null));
  }

  button(t, id, title, action, primary) {
    const busy = this.share ? this.share.busy : this.hub.busy;
    return stop(div().id(id).h(24).px(9).flex().items_center().rounded(6).flex_none().text_size(12)
      .bg(primary ? t.solid ?? t.foreground : t.raised).text_color(primary ? t.solid_foreground ?? t.background : t.foreground)
      .when(busy, (el) => el.opacity(0.5)).when(!busy, (el) => el.cursor_pointer().hover((s) => s.opacity(0.85))))
      .on_click((_e, cx) => busy || action(cx)).child(title);
  }

  // A person's initials (with a presence dot), or an icon.
  face(t, size, name, icon, online) {
    const hue = FACES[[...(name || "")].reduce((n, c) => n + c.charCodeAt(0), 0) % FACES.length];
    return div().relative().size(size).rounded(size / 2).flex_none().flex().items_center().justify_center().font_semibold().text_size(size * 0.38)
      .bg(icon ? t.raised : hue).text_color("#1b1b1e")
      .child(icon ? svg(ICON(icon)).size(size / 2).text_color(t.foreground) : (name || "?").trim().split(/\s+/).map((w) => w[0]).slice(0, 2).join("").toUpperCase())
      .when(online, (el) => el.child(div().absolute().right(-1).bottom(-1).size(8).rounded(4).bg("#3aa76d").border(1.5).border_color(t.chrome)));
  }

  row(t, id, o) {
    this.rows++;
    return h_flex().id(id).mx(8).px(8).h(46).gap(10).items_center().rounded(7).cursor_pointer().flex_none()
      .hover((s) => s.bg(t.hover)).on_click((_e, cx) => { this.compose.set_value(""); this.hub.show(cx, o.open); cx.notify(); }).child(o.icon)
      .child(v_flex().flex_1().min_w(0).gap(1)
        .child(h_flex().gap(6).child(div().flex_1().truncate().when(o.unread, (el) => el.font_semibold()).child(o.name)).child(text(11.5, t.dim, when(o.time))))
        .child(h_flex().gap(6).items_center().child(text(12, o.unread ? t.foreground : t.muted, o.last).flex_1().truncate())
          .when(o.unread, (el) => el.child(div().size(7).rounded(4).flex_none().bg(t.done)))));
  }

  preview(d, c) {
    const m = c?.last_message, who = m?.author_name && (d.mine?.includes(m.author_name) ? "You" : m.author_name);
    return m ? (who ? who + ": " : "") + (m.body_placeholder ? "Attachment" : m.body) : "";
  }

  header(t, title, sub, back) {
    const icon = (id, name, click) => stop(div().id(id).when(id === "mm-space-x", el => el.role("button").accessibility_label("Hide panel").tooltip("Hide panel")).p(4).rounded(5).cursor_pointer().hover((s) => s.bg(t.hover)).on_click(click)).child(svg(ICON(name)).size(14).text_color(t.muted));
    return h_flex().h(props()?.desk ? 34 : 46).flex_none().pl(back ? 8 : 14).pr(8).gap(8).items_center()
      .child(back ? icon("mm-back", "chevron-left", back) : svg(ICON("chat")).size(15).text_color(t.muted))
      .child(div().flex_none().max_w(170).truncate().font_semibold().child(title)).child(text(12, t.muted, sub).flex_1().min_w(0).truncate())
      .child(icon("mm-space-x", "panel-right", () => run("layout.hide", { id: props()?.panel ?? "space-side" })));
  }

  field(t, state, lead, tail) {
    return h_flex().m(8).h(36).px(10).gap(8).rounded(8).bg(t.raised).items_center().flex_none()
      .child(lead ?? div()).child(Input.new(state).flex_1().min_w(0).text_color(t.foreground)).child(tail ?? div());
  }

  // A request in the conversation (prototype "Pedido ao agente"): progress, and answers when it is mine.
  ask(t, d, q) {
    const h = this.hub, mine = h.toMe(d, q), open = this.expanded.has(q.id), at = Object.keys(STEPS).indexOf(q.status);
    const replying = h.reply?.ask.id === q.id, body = lines(q.body);
    const b = (title, status, primary) => this.button(t, status + q.id, title, (cx) => h.answer(cx, d.slug, q, status, ANSWER[status]), primary);
    return h_flex().gap(9).items_start().flex_none().child(this.face(t, 22, "", "agent"))
      .child(v_flex().flex_1().min_w(0).gap(4)
        .child(h_flex().gap(6).child(div().flex_1().text_size(12.5).font_semibold().truncate().child(mine ? q.from_label || "agent" : "Request to the agent of " + q.to_owner_name))
          .child(text(11.5, t.dim, when(q.created_at))))
        .child(v_flex().id("ask-" + q.id).p(9).gap(4).rounded(8).cursor_pointer().bg(t.background).border(1).border_color(replying ? t.accent : t.border)
          .on_click((_e, cx) => { open ? this.expanded.delete(q.id) : this.expanded.add(q.id); cx.notify(); })
          .child(div().text_size(13).font_semibold().when(!open, (el) => el.truncate()).child(q.title))
          .children((open ? body : body.slice(0, 1)).map((l) => text(12.5, t.muted, l).when(!open, (el) => el.truncate())))
          .child(h_flex().pt(2).gap(4).items_center().flex_wrap().text_size(11.5).children(ENDED[q.status] ? [text(11.5, t.blocked, ENDED[q.status])]
            : Object.values(STEPS).flatMap((l, i) => [i && svg(ICON("chevron-right")).size(10).text_color(t.dim),
              text(11.5, i === at && i < 3 ? t.working : i <= at ? t.foreground : t.dim, l)]).filter(Boolean))))
        .when(Boolean(q.result), (el) => el.child(text(12, t.muted, "Answer: " + q.result)))
        .when(mine && ACTIVE.includes(q.status), (el) => el.child(h_flex().gap(6).flex_wrap()
          .children(q.status === "sent" ? [b("Approve", "accepted", true), b("Decline", "declined")] : [b("Done", "done", true)])
          .child(this.button(t, "re-" + q.id, replying ? "Cancel" : "Reply", (cx) => {
            h.reply = replying ? null : { slug: d.slug, ask: q };
            if (h.reply) this.compose.focus();
            cx.notify();
          })))));
  }

    // Guests of the space (shared from the Spaces list), each revocable.
  passPanel(t, o) {
    const h = this.hub, space = o.with.slice(6), live = h.pass.items.filter((p) => !["revoked", "expired"].includes(p.status));
    return v_flex().px(14).pb(8).gap(6)
      .children(live.map((p) => h_flex().gap(8).items_center().text_size(12.5).child(this.face(t, 18, p.guest_name))
        .child(div().flex_1().truncate().child(p.guest_name)).child(text(11.5, t.dim, (p.status === "active" ? "until " : "invite until ") + when(p.status === "active" ? p.expires_at : p.invite_expires_at)))
        .child(this.button(t, "revoke-" + p.id, "Revoke", (cx) => h.revoke(cx, o.slug, space, p.id)))));
  }

  // What needs me, on top: answers my agents are about to send, and asks waiting for me.
  forYou(t, shown) {
    const h = this.hub, box = h.outbox, drafts = (box?.items ?? []).filter((o) => shown.has(o.company));
    const asks = h.companies.filter((d) => shown.has(d.slug)).flatMap((d) => d.asks.filter((a) => h.toMe(d, a) && ACTIVE.includes(a.status) && a.from_owner !== d.me
      && !drafts.some((o) => o.request_id === a.id)).map((a) => ({ d, a }))).sort((x, y) => y.a.created_at.localeCompare(x.a.created_at)).slice(0, 5);
    if (!drafts.length && !asks.length && !box) return null;
    const card = (id) => v_flex().id(id).mx(12).p(10).gap(6).rounded(9).bg(t.background).border(1).border_color(t.border).flex_none();
    const head = (who, d, at) => h_flex().gap(7).items_center().child(this.face(t, 18, who)).child(div().text_size(12.5).font_semibold().truncate().child(who))
      .child(text(12, t.muted, d)).child(div().flex_1()).child(text(11.5, t.dim, at));
    const left = (o) => Math.max(0, Math.ceil((Date.parse(o.send_at) - Date.now()) / 1000));
    return v_flex().gap(8).pb(4)
      .child(h_flex().px(16).pt(14).gap(6).items_center().child(text(12.5, t.muted, "For you"))
        .child(div().flex_1()).when(Boolean(box), (el) => el.child(stop(h_flex().id("mm-auto").gap(6).items_center().cursor_pointer()
          .on_click((_e, cx) => h.autoReply(cx, !box.auto))
          .child(text(12, t.muted, "Auto-reply"))
          .child(div().w(26).h(15).p(2).rounded(8).flex().when(box.auto, (el) => el.justify_end()).bg(box.auto ? t.done : t.input).child(div().size(11).rounded(6).bg(t.background)))))))
      .children(drafts.map((o) => card("ob-" + o.id).child(head(o.to_name || "Someone", "· answer ready", ""))
        .child(text(12.5, t.foreground, o.title).truncate())
        .child(text(12.5, t.muted, lines(o.result).join(" ")).px(8).py(6).rounded(6).bg(t.raised))
        .child(stop(h_flex().gap(6).items_center()
          .child(this.button(t, "obs-" + o.id, "Send", (cx) => h.outboxDo(cx, o.id, "send"), true))
          .child(o.send_at ? this.button(t, "obh-" + o.id, "Stop", (cx) => h.outboxDo(cx, o.id, "hold")) : this.button(t, "obd-" + o.id, "Discard", (cx) => h.outboxDo(cx, o.id)))
          .child(div().flex_1()).when(Boolean(o.send_at), (el) => el.child(text(11.5, t.dim, "sends in " + left(o) + "s")))))))
      .children(asks.map(({ d, a }) => card("fy-" + a.id).cursor_pointer().hover((s) => s.border_color(t.muted))
        .on_click((_e, cx) => { const p = d.people.find((p) => p.id === a.from_owner); if (p) { this.hub.show(cx, { slug: d.slug, kind: "dm", title: p.name, with: "@" + p.handle, person: p.handle, project: here(d.slug) }); cx.notify(); } })
        .child(head(a.from_owner_name || a.from_label || "Someone", "asked · " + d.name, when(a.created_at)))
        .child(text(13, t.foreground, a.title))
        .child(h_flex().gap(6).items_center().child(a.status === "sent" ? div().size(7).rounded(4).bg(t.done) : svg(ICON("spinner")).size(11).text_color(t.working).spin(900))
          .child(text(12, a.status === "sent" ? t.muted : t.working, a.status === "sent" ? "Waiting · open to answer" : "Your agent is on it")))))
      .when(!drafts.length && !asks.length, (el) => el.child(text(12.5, t.dim, "Nothing waiting for you.").px(16)));
  }

  list(t) {
    const h = this.hub, q = this.search.value().trim().toLowerCase(), match = (s) => !q || (s || "").toLowerCase().includes(q);
    const waiting = (d) => d.asks.filter((a) => h.toMe(d, a) && a.status === "sent").length + d.convs.filter((c) => h.unread(c, d.slug)).length;
    const chip = (key, label, n) => h_flex().id("f-" + key).h(24).px(8).gap(6).items_center().rounded(6).cursor_pointer().text_size(12)
      .bg(this.filter === key ? t.selected : t.chrome).text_color(this.filter === key ? t.foreground : t.muted).hover((s) => s.bg(t.hover))
      .on_click((_e, cx) => { this.filter = key; localStorage.setItem("filter:" + h.account, key); cx.notify(); })
      .child(shared("mm.catalog")?.avatar?.[key] ? image(shared("mm.catalog").avatar[key]).size(14).rounded(3) : div()).child(label)
      .when(n > 0, (el) => el.child(div().px(5).rounded(7).bg(t.blocked).text_color("#fff").text_size(10).child(String(n))));

    if (!h.company(this.filter)) this.filter = "all";
    this.rows = 0;
    const body = v_flex().id("mm-list").flex_1().min_h(0).overflow_y_scrollbar().pb(8);
    if (h.hint && h.companies.length) body.child(text(12, t.blocked, h.hint).px(16).py(4));
    if (h.legacyOutbox) body.child(text(12, t.muted, "Update mm to review held replies for this account.").px(16).py(4));
    if (!q) body.child(this.forYou(t, new Set(h.companies.filter((d) => this.filter === "all" || d.slug === this.filter).map((d) => d.slug))) ?? div());
    for (const d of h.companies.filter((d) => this.filter === "all" || d.slug === this.filter)) {
      body.child(h_flex().px(16).pr(12).pt(16).pb(4).gap(6).items_center().child(text(12.5, t.muted, d.name).truncate())
        .when(d.guest != null, (el) => el.child(text(11.5, t.working, "Guest" + (d.guest && " · expires " + when(d.guest)))).child(div().flex_1())
          .child(this.button(t, "leave-" + d.slug, "Leave", (cx) => h.leave(cx, d.slug)))));
      if (d.error) body.child(text(12, t.blocked, d.error).px(16).py(4));
      const own = h.asks(d, null).filter((a) => ACTIVE.includes(a.status)), n = own.filter((a) => a.status === "sent").length;
      if (own.length && match("your agents")) body.child(this.row(t, "own-" + d.slug, { icon: this.face(t, 24, "", "agent"), name: "Your agents",
        time: own[0].created_at, unread: n > 0, last: (n ? n + " waiting for you · " : "") + own[0].title, open: { slug: d.slug, kind: "own", title: "Your agents" } }));
      const g = d.convs.find((c) => c.kind === "group");
      if (g && match("geral")) body.child(this.row(t, "g-" + d.slug, { icon: this.face(t, 24, "", "hash"), name: "geral", time: g.last_message_at,
        unread: h.unread(g, d.slug), last: this.preview(d, g), open: { slug: d.slug, kind: "group", title: "geral", with: g.channel } }));
      for (const c of d.convs.filter((c) => c.kind === "space" && match(c.name))) body.child(this.row(t, "s-" + c.channel, { icon: this.face(t, 24, "", "hash"),
        name: c.name, time: c.last_message_at, unread: h.unread(c, d.slug), last: this.preview(d, c), open: { slug: d.slug, kind: "space", title: c.name, with: c.channel } }));
      const people = d.people.filter((p) => match(p.name)).map((p) => {
        const c = d.convs.find((c) => c.kind === "dm" && c.handle === p.handle), asks = h.asks(d, p), newer = asks.find((a) => a.created_at > (c?.last_message_at ?? ""));
        return { p, c, newer, waiting: asks.some((a) => h.toMe(d, a) && a.status === "sent"), time: newer?.created_at ?? c?.last_message_at ?? "" };
      }).sort((a, b) => b.time.localeCompare(a.time) || a.p.name.localeCompare(b.p.name));
      for (const { p, c, newer, waiting, time } of people) body.child(this.row(t, "p-" + d.slug + p.handle, {
        icon: this.face(t, 24, p.name, null, p.online), name: p.name, time, unread: h.unread(c, d.slug) || waiting,
        last: newer ? (h.toMe(d, newer) ? "asked: " : "you asked: ") + newer.title : this.preview(d, c) || (p.agents?.length ? agents(p.agents.length) : "@" + p.handle),
        open: { slug: d.slug, kind: "dm", title: p.name, with: "@" + p.handle, person: p.handle, project: here(d.slug) } }));
    }
    body.child(this.joining
      ? v_flex().child(this.field(t, this.joinUrl, null, this.button(t, "join-go", "Join", (cx) => h.join(cx, this.joinUrl.value().trim(), () => { this.joinUrl.set_value(""); this.joining = false; }), true)))
        .child(text(12, h.error ? t.blocked : t.dim, h.error || "A Space Pass gives you one space of another company for a while.").px(16))
      : h_flex().id("mm-join").mx(16).mt(14).gap(6).items_center().cursor_pointer().text_size(12.5).text_color(t.muted).hover((s) => s.text_color(t.foreground))
        .on_click((_e, cx) => { this.joining = true; h.error = ""; this.joinUrl.focus(); cx.notify(); })
        .child(svg(ICON("plus")).size(12)).child(h.joined ? "Joined. The space shows up in a moment." : "Join with a Space Pass"));
    if (h.hint === signedOut) body.child(h_flex().px(16).pt(14).gap(8).items_center().child(text(12.5, t.blocked, signedOut).flex_1())
      .child(this.button(t, "mm-signin", "Sign in again", (cx) => h.signIn(cx), true)));
    else if (!this.rows) body.child(text(12.5, t.dim, h.companies.length ? q ? "No one found for “" + q + "”." : "" : h.hint || "No companies in Megamind.").px(16).py(10));

    return v_flex().size_full().child(this.header(t, "Megamind"))
      .child(stop(v_flex().flex_1().min_h(0))
        .when(h.companies.length > 1, (el) => el.child(h_flex().px(14).pb(6).gap(4).flex_wrap()
          .child(chip("all", "All", 0)).children(h.companies.map((d) => chip(d.slug, d.name, waiting(d))))))
        .child(body).child(this.field(t, this.search, svg(ICON("search")).size(13).text_color(t.dim))));
  }

  conversation(t) {
    const h = this.hub, o = h.open, d = h.company(o.slug), p = d?.people.find((x) => x.handle === o.person);
    // DMs carry their asks as messages (kind "ask"); the inbox copy has the body and sender.
    const items = !d ? [] : o.kind === "own" ? h.asks(d, null).toReversed() : h.messages.map((m) => m.kind === "ask"
      ? d.asks.find((a) => a.id === m.ask.id) ?? { ...m.ask, created_at: m.created_at, from_label: m.author_name, to_owner: m.author_id === d.me ? p?.id : d.me, to_owner_name: o.title }
      : { ...m, agent: m.author_kind === "agent", who: m.author_id === d.me && m.author_kind === "human" ? "You" : m.author_name || "?" });
    if (h.fresh) { h.fresh = false; this.scroll.scroll_to_item(items.length); }
    const note = o.kind === "own" && !h.reply && "Answer with the buttons on each request.";
    return v_flex().size_full()
      .child(this.header(t, o.title, [d?.name, p?.online && "online", p?.agents?.length && agents(p.agents.length)].filter(Boolean).join(" · "),
        (_e, cx) => { h.open = h.reply = null; cx.notify(); }))
      .child(stop(v_flex().flex_1().min_h(0))
        .children((p?.agents ?? []).map((a) => h_flex().pl(44).pr(14).h(24).gap(7).items_center().text_size(12.5)
          .child(svg(ICON("agent")).size(12).text_color(t.muted)).child(div().flex_1().truncate().child(a.note || a.label || "Agent"))
          .child(a.state === "working" ? svg(ICON("spinner")).size(11).text_color(t.working).spin(900) : div().size(7).mx(2).rounded(4).border(1.3).border_color(t[a.state] ?? t.dim))))
        .when(o.kind === "space" && Boolean(h.pass), (el) => el.child(this.passPanel(t, o)))
        .child(div().h(1).flex_none().bg(t.border))
        .child(v_flex().id("mm-messages").flex_1().min_h(0).px(14).py(8).gap(12).overflow_y_scrollbar().track_scroll(this.scroll).child(div().flex_1())
          .children(items.map((m) => m.title !== undefined ? this.ask(t, d, m) : h_flex().gap(9).items_start().flex_none()
            .child(m.agent ? this.face(t, 22, "", "agent") : this.face(t, 22, m.who))
            .child(v_flex().flex_1().min_w(0).gap(2)
              .child(h_flex().gap(6).items_center().child(div().text_size(12.5).font_semibold().truncate().child(m.who))
                .when(m.author_role === "guest", (el) => el.child(text(10.5, t.working, "guest").px(5).rounded(4).border(1).border_color(t.border)))
                .child(text(11.5, t.dim, when(m.created_at))))
              .children(lines(m.body).map((l) => div().text_size(13).child(l))))))
          .when(!items.length && !o.readError && !d?.error && !h.hint, (el) => el.child(text(12.5, t.dim, o.kind === "dm" ? "No messages with " + o.title + " yet." : "No messages yet."))))
        .when(Boolean(o.readError || d?.error || h.hint || h.error), (el) => el.child(text(12, t.blocked, o.readError || d?.error || h.hint || h.error).px(14)))
        .when(Boolean(h.reply), (el) => el.child(text(12, t.muted, "Reply to the request: " + h.reply?.ask.title).px(14).truncate()))
        // Prototype "Ask their agent": the next message becomes a request with status.
        .when(o.kind === "dm" && !h.reply, (el) => el.child(stop(h_flex().id("mm-ask").px(14).pt(6).gap(8).items_center().cursor_pointer().text_size(12.5))
          .on_click((_e, cx) => { o.ask = !o.ask; cx.notify(); })
          .child(div().w(26).h(15).p(2).rounded(8).flex().when(o.ask, (el) => el.justify_end()).bg(o.ask ? t.foreground : t.border).child(div().size(11).rounded(6).bg(t.background)))
          .child(text(12.5, o.ask ? t.foreground : t.muted, "Ask " + o.title.split(/[ .]/)[0])).child(text(12.5, t.dim, "becomes a task with status"))))
        .child(note ? text(12.5, t.dim, note).m(8).px(10).py(9).rounded(8).bg(t.raised)
          : this.field(t, this.compose, null, svg(ICON(h.busy ? "spinner" : "enter")).size(13).text_color(t.dim).when(h.busy, (el) => el.spin(900)))));
  }

  // The sidebar only asks to view a space. A persisted click can never join
  // a team or grant access to a conversation. Resolve it against the live roster.
  teamSpace(target) {
    const team = shared("mm.teamSpaces"), cat = shared("mm.catalog");
    if (!team || team.session !== shared("mm.sessionChanged") || team.account !== target.account ||
        cat?.account !== target.account || !cat.companies.some(c => c.slug === target.slug && c.user === target.user && c.role !== "guest")) return null;
    return team.rows.find(s => s.slug === target.slug && s.user === target.user && s.id === target.id && s.project === target.project);
  }

  joinTeam(cx, target, space) {
    const h = this.hub;
    h.act(cx, async () => {
      const path = "/spaces/" + encodeURIComponent(space.id);
      const current = () => {
        const selected = this.teamSpace(target);
        return this.team === target && !this.closed && h.account === target.account && h.company(space.slug)?.me === space.user &&
          selected?.name === space.name && selected.branch === space.branch;
      };
      if (!current()) throw Error("Space or account changed. Reopen the space.");
      const live = await h.call(space.slug, path);
      if (!current() || live?.id !== space.id || live.project_id !== space.project || live.name !== space.name ||
          live.branch !== space.branch || live.visibility !== "shared") throw Error("This space changed. Reopen it from Spaces.");
      const result = await h.call(space.slug, path + "/join", "POST");
      if (result?.id !== space.id) throw Error("Could not confirm membership. Try again.");
      await h.api.verify();
      if (h.account !== target.account) return;
      setShared("mm.teamChanged", Date.now());
      if (current()) target.joined = true;
    });
  }

  teamView(t, cx) {
    const h = this.hub, target = this.team, s = this.teamSpace(target), d = h.company(target.slug);
    const ready = s && h.api && d?.me === s.user && d.guest == null && !h.busy;
    if (ready && (s.joined || target.joined)) {
      this.team = null;
      this.compose.set_value("");
      h.show(cx, { slug: s.slug, kind: "space", title: s.name, with: "space:" + s.id });
      return this.conversation(t);
    }
    return v_flex().size_full()
      .child(this.header(t, s?.name || "Shared space", d?.name || target.slug, (_e, cx) => { this.team = null; h.error = ""; cx.notify(); }))
      .child(v_flex().p(14).gap(10).overflow_y_scrollbar().id("team-preview")
        .when(!s, el => el.child(text(13, t.muted, "Space unavailable. Check Spaces again.")))
        .when(!!s, el => el.child(text(12, t.muted, `${s.project} · ${s.branch}`))
          .child(text(13, t.foreground, s.faces.map(p => p.name).join(", ")))
          .when(!s.joined && !target.joined, el => el.child(text(12, t.muted, "Join the conversation as a member. Your terminals and files stay local."))
            .when(ready, el => el.child(this.button(t, "join-team-space", "Join space", cx => this.joinTeam(cx, target, s), true)))))
        .when(!!s && !ready, el => el.child(text(12, t.muted, h.hint || (h.busy ? "Please wait…" : "Connecting…"))))
        .when(!!h.error, el => el.child(text(12, t.blocked, h.error))));
  }

  render(cx) {
    const t = theme();
    if (this.share) return this.shareView(t);
    if (!checking() && this.hub.account && shared("mm.catalog")?.account !== this.hub.account) this.hub.reset(null);
    const request = shared("mm.openSpace");
    if (request && !checking() && this.hub.account) {
      setShared("mm.openSpace", null);
      if (request.account === this.hub.account && Math.abs(Date.now() - request.at) < 15000 && this.teamSpace(request)) {
        this.team = { ...request, joined: false };
        this.hub.error = "";
      }
    }
    const body = this.team ? this.teamView(t, cx) : this.hub.open ? this.conversation(t) : this.list(t);
    return v_flex().id("mm-space").size_full().when(!props()?.desk, el => el.bg(t.chrome)).text_color(t.foreground).text_size(props()?.desk ? 12 : 13).child(body);
  }
}
