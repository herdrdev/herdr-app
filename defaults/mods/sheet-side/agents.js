// The sub-agents an agent runs inside its own process are listed too: Claude Code and
// Hermes report each as an OSC 7501 record, which terminals() carries as `records`. Each
// sub-agent record gets a helper row under its agent, and a subagent started by another
// subagent sits under that one.
import { div, image, svg } from "gpui-kit";
import { h_flex } from "gpui-base";
import { agents, terminals, panes, focused, spaces, hc, run, shared, setAgentOrder, window, layoutOptions, exec } from "herdr";

// Records are flat: who started a subagent is only in the file Claude Code keeps per subagent
// (`parentAgentId` in agent-<id>.meta.json, beside the session's transcript). Undocumented, so
// when it's missing or changes the rows still show, all directly under the agent.
// $1 is the agent's pid. Prints `path:json` for every subagent of that pid's session.
const META = `for s in "$HOME"/.claude*/sessions/"$1".json; do [ -f "$s" ] || continue
sid=$(sed -n 's/.*"sessionId":"\\([^"]*\\)".*/\\1/p' "$s" | head -1); [ -n "$sid" ] || continue
grep -H . "$(dirname "$(dirname "$s")")"/projects/*/"$sid"/subagents/agent-*.meta.json 2>/dev/null
done; true`;
// Claude Code's subagent ids; a background shell's record has a short id and no file.
const SUBAGENT = /^a[0-9a-f]{12,}$/;
// Which records are sub-agents, by the app that sent them: a record has no field that says so.
// Claude Code also reports each background shell and monitor (ids like b1ri45apb), Codex only
// its startup dialogs (startup/trust), Pi nothing below its root; Hermes only its helpers.
const SUBAGENT_RECORDS = new Map([
  ["claude-code", id => SUBAGENT.test(id)],
  ["hermes", () => true],
]);
const subagentRecord = (app, id) => SUBAGENT_RECORDS.get(app)?.(id) ?? false;

const rank = { blocked: 4, done: 3, working: 2, idle: 1 };
const urgency = status => rank[status] ?? 0;
const sections = { blocked: "Needs you", done: "Done", working: "Working", idle: "Idle" };
export const groupedBySpace = () => shared("agents.sort") === "grouped";

// Keep the same title rules as the shipped Agents list.
const clean = s => (s ?? "").replace(/^(?:\[ [!.] \] |[✋⏳]\uFE0F?(?=\s)|(?!(?:\p{Emoji}\uFE0F|[#*]\u20E3))[^\p{L}\p{N}\p{Ps}\p{Pi}\p{Emoji_Presentation}])+/u, "").trim();

function labelsFor(list) {
  const leads = new Map();
  for (const pane of panes()) {
    if (!pane.terminal) continue;
    const lead = leads.get(pane.tab);
    if (!lead || (!lead.program?.agent && (pane.program?.agent || (!lead.focused && pane.focused)))) leads.set(pane.tab, pane);
  }
  const tabs = new Map(spaces().flatMap(s => s.tabs).map(tab => [tab.id, tab]));
  const counts = new Map();
  for (const a of list) counts.set(a.tab, (counts.get(a.tab) ?? 0) + 1);
  const labels = new Map();
  const seen = new Map();
  for (const a of list) {
    const tab = tabs.get(a.tab);
    const many = counts.get(a.tab) > 1;
    const lead = many ? a : leads.get(a.tab);
    const program = lead?.program?.name;
    const live = clean(lead?.title);
    const path = /^[~/]|^[A-Za-z]:\\/.test((lead?.title ?? "").replace(/^[^\p{L}\p{N}~/]+/u, ""));
    const telling = live && live !== (lead?.terminal ?? lead?.address) && live !== program && !path && !live.includes("@") && live.toLowerCase() !== lead?.program?.key;
    const label = tab ? ((tab.name === program || !tab.named || many) && telling ? live : tab.name) : a.title || a.program?.name || "";
    const detail = /^\d+$/.test(label) ? null : label;
    const key = JSON.stringify([a.space_name, detail]);
    seen.set(key, (seen.get(key) ?? 0) + 1);
    labels.set(a.address, { label, detail, key });
  }
  for (const entry of labels.values()) {
    if (entry.detail === null && seen.get(entry.key) > 1) entry.detail = entry.label;
  }
  return labels;
}

function age(ms) {
  const minutes = Math.floor(ms / 60000);
  if (minutes < 1) return "<1m";
  if (minutes < 60) return `${minutes}m`;
  const hours = Math.floor(minutes / 60);
  return hours < 24 ? `${hours}h` : `${Math.floor(hours / 24)}d`;
}

function appIcon(program, size, t) {
  if (!program?.icon) return null;
  return program.tint
    ? svg(program.icon).size(size).flex_none().text_color(t.foreground)
    : image(program.icon).size(size).flex_none();
}

function mark(t, status, compact = false) {
  if (status === "blocked") return h_flex().h(18).px(compact ? 4 : 6).flex_none().items_center().justify_center().rounded(5)
    .bg(t.blocked + "26").text_color(t.blocked).text_size(10.5).font_semibold().child(compact ? "!" : "Needs you");
  const slot = h_flex().w(14).flex_none().items_center().justify_center();
  if (status === "working") return slot.child(svg("mods/workspace-chrome/spinner.svg").size(12).text_color(t.working).spin(900));
  const dot = div().size(7).rounded_full();
  if (status === "idle") return slot.child(dot.border(1.5).border_color(t.idle ?? t.dim));
  return status === "done" ? slot.child(dot.bg(t.done)) : slot;
}

// Agent address -> helpers folded (true) or shown (false), as the person last chose. Read fresh
// each time: several copies of this mod share the store, and none may write over another's click.
function helperChoices() {
  try {
    const value = JSON.parse(localStorage.getItem("helpers.folded") ?? "{}");
    return value && typeof value === "object" && !Array.isArray(value) ? value : {};
  } catch { return {}; }
}
const saveHelperChoices = choices => localStorage.setItem("helpers.folded", JSON.stringify(choices));

export class AgentList {
  constructor(cx, persist) {
    this.persist = persist;
    this.idleOpen = localStorage.getItem("idle.open") === "true";
    this.folded = new Set();
    this.pendingPins = new Map();
    this.writingPins = new Set();
    this.restoringPins = new Set();
    try { this.changed = JSON.parse(localStorage.getItem("agents.changed") ?? "{}"); }
    catch { this.changed = {}; }
    if (!this.changed || typeof this.changed !== "object" || Array.isArray(this.changed)) this.changed = {};

    if (persist) cx.timer.every(30000, cx => { if (window()?.visible && agents().length) cx.notify(); });
    // "<agent address>#<record id>" -> { up, name }: read once per subagent, never polled.
    this.meta = new Map();
    this.tries = new Map();
    this.loading = new Set();
    this.recs = new Map();
    this.waits = new Set();
  }

  // Looks up the subagents of `address` that rows() met for the first time. The file can
  // land a moment after the record does: look again, each time later.
  lookup(cx, address, job) {
    if (!cx || this.loading.has(address)) return;
    this.loading.add(address);
    cx.spawn(async cx => {
      for (let n = await this.loadMeta(address, job); n; n = await this.loadMeta(address, job)) {
        cx.notify();
        await cx.sleep(Math.min(500 * 2 ** (n - 1), 8000));
      }
      this.loading.delete(address);
      cx.notify();
    });
  }

  // How many looks the least lucky of `ids` has had, 0 when none needs another.
  async loadMeta(address, { pid, ids }) {
    const machine = address.includes("/") ? address.split("/")[0] : null;
    let out = "";
    if (pid) {
      try { out = (await exec("sh", ["-c", META, "sh", String(pid)], { on: machine, timeout: 8000 })).stdout ?? ""; } catch {}
    }
    for (const line of out.split("\n")) {
      const m = /agent-([0-9a-z]+)\.meta\.json:(\{.*\})\s*$/.exec(line);
      if (!m) continue;
      try {
        const j = JSON.parse(m[2]);
        this.meta.set(`${address}#${m[1]}`, { up: j.parentAgentId ?? null, name: j.description ?? null });
      } catch {}
    }
    let again = 0;
    for (const id of ids) {
      const key = `${address}#${id}`;
      if (this.meta.has(key)) continue;
      const n = (this.tries.get(key) ?? 0) + 1;
      this.tries.set(key, n);
      // Give up: the row stays, directly under its agent.
      if (n >= 6) this.meta.set(key, {});
      else again = Math.max(again, n);
    }
    return again;
  }

  // Each agent's sub-agent records as helpers shaped like terminals, so the tree, the fold
  // count and the priority sections treat them as they treat `hc run` helpers. Also notes
  // in `waits` the agents with a record that gets no row but waits for the user, as a Codex
  // startup dialog does: it still puts its agent under Needs you, and never says Working.
  records(all, cx) {
    this.recs = new Map();
    this.waits = new Set();
    for (const t of all) {
      if (t.state !== "live" || !t.records || typeof t.records !== "object") continue;
      // Sub-agents only, each record judged by its own app.
      const app = id => t.records[id]?.app ?? t.report?.app;
      const every = Object.keys(t.records);
      const ids = every.filter(id => subagentRecord(app(id), id));
      if (every.some(id => !ids.includes(id) && t.records[id]?.state === "blocked")) this.waits.add(t.address);
      if (!ids.length) continue;
      const meta = id => this.meta.get(`${t.address}#${id}`);
      const node = (id, more) => ({ rec: true, owner: t.address, id, address: `${t.address}#${id}`, ...more });
      const nodes = new Map(ids.map(id => {
        const r = t.records[id] ?? {};
        // Only work and a wait for the user count: a program may keep a finished or failed
        // run's record, and that must not hold its agent under Needs you.
        const status = r.state === "working" || r.state === "blocked" ? r.state : "idle";
        return [id, node(id, { name: r.title || meta(id)?.name || id, status, program: t.program })];
      }));
      for (const start of [...nodes.values()]) {
        let cur = start;
        for (let hop = 0; hop < 8; hop++) {
          const up = meta(cur.id)?.up;
          if (!up) break;
          cur.up = up;
          if (nodes.has(up)) break;
          // Claude Code can drop a subagent from the records while it waits on its own
          // subagent: keep it as an idle row so the child stays under it.
          cur = node(up, { ghost: true, name: meta(up)?.name || "subagent", status: "idle", program: t.program });
          nodes.set(up, cur);
        }
      }
      // Meta files that name each other as parent would leave their rows under no one:
      // cut each such cycle where the walk from one of its rows comes back to it.
      for (const start of nodes.values()) {
        const seen = new Set();
        for (let cur = nodes.get(start.up); cur && !seen.has(cur.id); cur = nodes.get(cur.up)) {
          if (cur === start) { start.up = null; break; }
          seen.add(cur.id);
        }
      }
      this.recs.set(t.address, [...nodes.values()]);
      const unknown = ids.filter(id => app(id) === "claude-code" && !this.meta.has(`${t.address}#${id}`));
      if (unknown.length) this.lookup(cx, t.address, { pid: t.foreground?.pid, ids: unknown });
    }
  }

  restorePins(all) {
    const stored = localStorage.getItem("agents.pendingPins");
    if (!stored) return;
    let pins;
    try { pins = JSON.parse(stored); } catch { return; }
    if (!Array.isArray(pins) || !pins.length) return;

    const live = new Map(all.filter(terminal => terminal.state === "live").map(terminal => [terminal.address, terminal]));
    // The core's label is the confirmation, even if the write was sent earlier.
    const pending = pins.filter(address => {
      if (typeof address !== "string" || !address) return false;
      const terminal = live.get(address);
      if (!terminal || terminal.labels?.["herdr.pinned"]) {
        this.restoringPins.delete(address);
        return !terminal;
      }
      if (!this.restoringPins.has(address)) {
        this.restoringPins.add(address);
        run("terminal.pin", { terminal: address, pinned: true });
      }
      return true;
    });
    if (pending.length !== pins.length) localStorage.setItem("agents.pendingPins", JSON.stringify(pending));
  }

  togglePin(agent, cx) {
    const request = this.pendingPins.get(agent.address);
    this.writePin(agent.address, !(request?.visible ? request.pinned : agent.pinned), cx);
  }

  writePin(address, pinned, cx) {
    const request = { pinned, accepted: false, visible: true };
    this.pendingPins.set(address, request);
    this.hovered = null;
    cx.notify();
    // The feedback can expire while an older request still holds up this one.
    cx.timer.after(4000, cx => {
      if (this.pendingPins.get(address) !== request) return;
      request.visible = false;
      if (request.accepted) this.pendingPins.delete(address);
      cx.notify();
    });

    // Use the same core label as terminal.pin, with a result we can check.
    // Serialize clicks on one row so a slow pin cannot overwrite a newer unpin.
    if (this.writingPins.has(address)) return;
    this.writingPins.add(address);
    cx.spawn(async cx => {
      try {
        for (let next = this.pendingPins.get(address); next; next = this.pendingPins.get(address)) {
          let accepted = false;
          try {
            const result = await hc(["label", address, `herdr.pinned=${next.pinned ? "1" : ""}`]);
            accepted = result.code === 0;
          } catch {}
          if (this.pendingPins.get(address) !== next) continue;
          if (accepted && next.visible) next.accepted = true;
          else this.pendingPins.delete(address);
          cx.notify();
          break;
        }
      } finally {
        this.writingPins.delete(address);
      }
    });
  }

  track(list, now) {
    let dirty = false;
    for (const a of list) {
      const status = a.status === "done" ? "idle" : a.status;
      const previous = this.changed[a.address];
      if ((previous?.s ?? previous?.status) === status) continue;
      this.changed[a.address] = { s: status, at: now };
      dirty = true;
    }
    if (!dirty) return;
    const addresses = new Set(list.map(a => a.address));
    for (const [address, entry] of Object.entries(this.changed)) {
      if (!addresses.has(address) && now - entry.at > 30 * 86400000) {
        delete this.changed[address];
      }
    }
    // A fold outlives its agent only as long as the agent's age record does.
    if (this.persist) {
      const choices = helperChoices();
      const stale = Object.keys(choices).filter(a => !addresses.has(a) && !(a in this.changed));
      if (stale.length) { for (const a of stale) delete choices[a]; saveHelperChoices(choices); }
    }
    if (this.persist) localStorage.setItem("agents.changed", JSON.stringify(this.changed));
  }

  row(t, a, { label, detail }, members, now, byPriority, folded, forced) {
    const toggle = (_e, cx) => {
      cx.stop_propagation();
      saveHelperChoices({ ...helperChoices(), [a.address]: !folded });
      cx.notify();
    };
    const duration = age(now - this.changed[a.address].at);
    const machine = a.address.includes("/") ? a.address.split("/")[0] : null;
    const pic = appIcon(a.program, 15, t);
    const full = byPriority || a.pinned;
    const title = full ? a.space_name || label : detail ?? (/^\d+$/.test(label) ? a.program?.name || label : label);
    const helperStatus = members.reduce((top, kid) => urgency(kid.status) > urgency(top) ? kid.status : top, null);
    const busy = this.busy(a, members);
    return h_flex().id(`agent-${a.address}`).h(30).px(8).gap(7).rounded(7).flex_none().items_center()
      .when(a.focused, el => el.bg(t.selected))
      .hover(s => s.bg(t.hover)).cursor_pointer()
      .tooltip([a.space_name, detail, machine].filter(Boolean).join(" · "))
      .on_hover((over, cx) => {
        if (over) this.hovered = a.address;
        else if (this.hovered === a.address) this.hovered = null;
        cx.notify();
      })
      .on_click(() => run("pane.focus", { pane: a.pane }))
      .when(Boolean(pic), el => el.child(div().id(`agent-icon-${a.address}`).flex_none().child(pic)
        .when(members.length > 0 && !forced, icon => icon.on_click(toggle))))
      .child(h_flex().flex_1().min_w(0).items_center().gap(5)
        .child(div().min_w(0).max_w(full && detail ? 112 : 200).truncate().text_color(a.status === "idle" && !a.focused && !busy ? t.muted : t.foreground).child(title))
        .when(full && Boolean(detail), el => el.child(div().flex_1().min_w(0).truncate().text_color(t.dim).child(`· ${detail}`))))
      .when(Boolean(machine), el => el.child(div().text_size(10).text_color(t.dim).child(machine)))
      .when(members.length > 0, el => el.child(h_flex().id(`helper-fold-${a.address}`).gap(2).flex_none().items_center()
        .text_size(11.5).text_color(folded ? t[helperStatus] ?? t.dim : t.dim)
        .when(!forced, btn => btn.h(18).px(3).rounded(4).cursor_pointer()
          .hover(s => s.bg(t.hover).text_color(t.foreground))
          .on_click(toggle).tooltip(folded ? "Show helpers" : "Hide helpers"))
        .child(svg(`mods/workspace-chrome/chevron-${folded ? "right" : "down"}.svg`).size(11))
        .when(folded, btn => btn.child(String(members.length)))))
      .when(this.hovered === a.address, el => el.child(
        div().id(`pin-${a.address}`).p(2).rounded(4).flex_none().text_color(t.dim).cursor_pointer()
          .hover(s => s.bg(t.hover).text_color(t.foreground))
          .tooltip(a.pinned ? "Unpin" : "Pin to the top")
          .on_click((_e, cx) => {
            cx.stop_propagation();
            this.togglePin(a, cx);
          })
          .child(svg(`mods/workspace-chrome/${a.pinned ? "pin-off" : "pin"}.svg`).size(13))))
      .when(this.hovered !== a.address, el => el.child(div().flex_none().text_size(11.5).text_color(t.dim).child(duration)))
      .child(mark(t, busy ?? a.status, byPriority && !a.pinned));
  }

  // Its own turn ended but something it started still works or needs the user: say that.
  // A hidden record that waits for the user counts too.
  busy(a, members) {
    if (a.status !== "idle") return null;
    const under = [this.waits.has(a.address) ? "blocked" : "idle", ...members.map(kid => kid.status)];
    return under.includes("blocked") ? "blocked" : under.includes("working") ? "working" : null;
  }

  subRow(t, parent, { terminal: k, status, lines }, shown, listed, byPriority) {
    const pic = appIcon(k.program, 14, t);
    return h_flex().id(`helper-${parent}-${k.address}`).h(26).pl(28).pr(8).rounded(7).flex_none().items_center()
      .when(k.address === shown, el => el.bg(t.selected)).hover(s => s.bg(t.hover)).cursor_pointer()
      .on_click(() => k.rec ? run("pane.focus", { terminal: k.owner }) : run(listed.has(k.address) ? "pane.focus" : "terminal.peek", { terminal: k.address }))
      .children(lines.map(line => div().self_start().mt(-4).w(9).h(17).mr(4).flex_none()
        .when(Boolean(line), el => el.border_l(1.5).border_color(t.input))
        .when(line === "└" || line === "├", el => el.border_b(1.5).rounded_bl(6))))
      .when(Boolean(pic), el => el.child(div().mr(8).child(pic)))
      .child(div().flex_1().min_w(0).truncate().text_color(k.address === shown ? t.foreground : k.ghost ? t.dim : t.muted).child(k.name || k.template || k.program?.name || k.address))
      .child(mark(t, status, byPriority));
  }

  rows(t, rail, cx) {
    const all = terminals();
    this.records(all, cx);
    if (this.persist) this.restorePins(all);
    const list = agents().map(agent => {
      const request = this.pendingPins.get(agent.address);
      if (!request?.visible) return agent;
      if (request.accepted && agent.pinned === request.pinned) {
        this.pendingPins.delete(agent.address);
        return agent;
      }
      return { ...agent, pinned: request.pinned };
    });
    const listed = new Map(list.map(a => [a.address, a.status]));
    const families = new Map();
    for (const k of all) {
      if (!k.parent || k.state !== "live") continue;
      if (!families.has(k.parent)) families.set(k.parent, []);
      families.get(k.parent).push(k);
    }
    // `rec`: the record row whose own subagents are wanted. An idle helper whose hidden
    // record waits for the user counts as blocked.
    const tree = (parent, lead = [], rec = null) => {
      const members = rec
        ? (this.recs.get(rec.owner) ?? []).filter(n => n.up === rec.id)
        : [...(families.get(parent) ?? []), ...(this.recs.get(parent) ?? []).filter(n => !n.up)];
      return members.flatMap((k, i) => {
        const last = i === members.length - 1;
        const own = listed.get(k.address) ?? (k.status === "error" ? "blocked" : k.status === "done" ? "idle" : k.status);
        const status = own === "idle" && this.waits.has(k.address) ? "blocked" : own;
        return [{ terminal: k, status, lines: [...lead, last ? "└" : "├"] }, ...tree(k.address, [...lead, last ? "" : "│"], k.rec ? k : null)];
      });
    };
    const helpers = new Map(list.map(a => [a.address, tree(a.address)]));
    const nested = new Set([...helpers.values()].flatMap(ks => ks.map(k => k.terminal.address)));
    const status = a => [a.status === "idle" && this.waits.has(a.address) ? "blocked" : a.status,
      ...helpers.get(a.address).map(k => k.status === "done" ? "idle" : k.status)]
      .reduce((top, next) => urgency(next) > urgency(top) ? next : top, null);
    const now = Date.now();
    this.track(list, now);
    const top = list.filter(a => rail || a.pinned || !nested.has(a.address)).map(a => ({ agent: a, state: status(a) }));
    const byPriority = !groupedBySpace();
    if (byPriority) top.sort((a, b) => urgency(b.state) - urgency(a.state)
      || this.changed[b.agent.address].at - this.changed[a.agent.address].at
      || b.agent.seq - a.agent.seq);
    const pinned = top.filter(item => item.agent.pinned);
    const rest = top.filter(item => !item.agent.pinned);

    const ordered = [...pinned, ...rest];
    setAgentOrder(ordered.map(({ agent }) => agent.address));
    // A fixed cell centered in the rail: the rail is wider where window buttons sit above it.
    if (rail) return ordered.map(({ agent: a }, i) => h_flex().flex_none().justify_center().child(h_flex().id(`agent-${a.address}`).w(36).h(26).px(1).gap(3)
      .rounded(6).flex_none().items_center().when(a.focused, el => el.bg(t.selected)).hover(s => s.bg(t.hover))
      .tooltip(`${a.space_name} · ${a.tab_name}`).on_click(() => run("pane.focus", { pane: a.pane }))
      .child(h_flex().flex_1().min_w(0).justify_end().child(appIcon(a.program, 15, t) ?? div().text_color(a.focused ? t.foreground : t.muted).child(String(i + 1))))
      .child(mark(t, this.busy(a, helpers.get(a.address)) ?? a.status, true))));

    const titles = labelsFor(ordered.map(({ agent }) => agent));
    const shown = focused()?.agent;
    const groups = pinned.length ? [{ id: "pinned", label: "Pinned", members: pinned }] : [];
    for (const item of rest) {
      const { agent, state } = item;
      const section = state ?? "idle";
      const id = byPriority ? `status-${section}` : `space-${agent.space}`;
      if (groups.at(-1)?.id === id) groups.at(-1).members.push(item);
      else groups.push({ id, label: byPriority ? sections[section] : agent.space_name, members: [item], state: byPriority ? section : null });
    }
    return groups.flatMap(({ id, label, members, state }) => {
      const idle = state === "idle";
      const open = idle ? this.idleOpen : !this.folded.has(id);
      const top = members.reduce((top, { agent }) => urgency(agent.status) > urgency(top) ? agent.status : top, null);
      const header = h_flex().id(`agent-section-${id}`).mt(4).h(26).px(8).gap(7).flex_none().items_center().text_size(11.5)
        .text_color(idle ? t.muted : t[state] ?? t.dim).child(div().font_medium().truncate().child(label))
        .when(byPriority || !open, el => el.child(div().text_color(t.dim).child(String(members.length))))
        .rounded(7).hover(s => s.bg(t.hover)).cursor_pointer()
        .on_click((_e, cx) => {
          if (idle) {
            this.idleOpen = !open;
            if (this.persist) localStorage.setItem("idle.open", String(this.idleOpen));
          } else if (open) this.folded.add(id);
          else this.folded.delete(id);
          cx.notify();
        })
        .child(div().flex_1())
        .when(!open && !byPriority && top && top !== "idle", el => el.child(mark(t, top, true)))
        .when(!open || idle, el => el.child(svg(`mods/workspace-chrome/chevron-${open ? "down" : "right"}.svg`).size(13).text_color(t.dim)));
      const choices = helperChoices();
      return [header, ...(open ? members.flatMap(({ agent: a }) => {
        const kids = helpers.get(a.address);
        const forced = kids.some(k => k.status === "blocked");
        // Until the person chooses, the layout's option decides; a helper that needs you always shows.
        const folded = (choices[a.address] ?? layoutOptions().helpers === "folded") && !forced;
        return [this.row(t, a, titles.get(a.address), kids, now, byPriority, folded, forced),
          ...(folded ? [] : kids.map(k => this.subRow(t, a.address, k, shown, listed, byPriority)))];
      }) : [])];
    });
  }
}
