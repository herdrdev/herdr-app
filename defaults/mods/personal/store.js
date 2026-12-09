// Personal tickets: the data model. One JSON file per ticket and sprint under <appHome>/personal/,
// plus config.json. Agents may edit these files by hand; the mod re-reads the folder (load()).
// Everything that touches no file is a plain exported function, so it can be tested on its own.
import { appHome, checking, exec, readTextFile, writeTextFile } from "herdr";

export const STATUSES = ["todo", "doing", "blocked", "done"];
export const STATUS_NAMES = { todo: "To Do", doing: "In Progress", blocked: "Blocked", done: "Done" };
export const PRIORITIES = ["high", "medium", "low"];
export const SPRINT_STATES = ["planning", "active", "done"];
export const DEFAULT_CAPACITY = 18;
export const DEFAULT_CONFIG = {
  prefix: "ME", nextId: 1, sprintDays: 14, nextSprint: 1,
  labels: [{ name: "Side project" }, { name: "Learning" }, { name: "Home" }, { name: "Health" }, { name: "Finance" }],
};

// ---- dates ("YYYY-MM-DD", local day)

export function today(now = new Date()) {
  const p = (n) => String(n).padStart(2, "0");
  return `${now.getFullYear()}-${p(now.getMonth() + 1)}-${p(now.getDate())}`;
}
export function addDays(day, n) {
  const d = new Date(`${day}T00:00:00Z`);
  d.setUTCDate(d.getUTCDate() + n);
  return d.toISOString().slice(0, 10);
}
/** Whole days from a to b (b later is positive). */
export function daysBetween(a, b) {
  return Math.round((Date.parse(`${b}T00:00:00Z`) - Date.parse(`${a}T00:00:00Z`)) / 86400000);
}
/** Days left in a sprint, counting today; 0 once it ended. */
export function daysLeft(sprint, day = today()) {
  return sprint?.end ? Math.max(0, daysBetween(day, sprint.end) + 1) : 0;
}

// ---- normalizing what's on disk (unknown fields are kept, so agents' extras survive a save)

const str = (v, d = null) => (typeof v === "string" ? v : d);
const num = (v, d = null) => (typeof v === "number" && Number.isFinite(v) ? v : d);
const arr = (v) => (Array.isArray(v) ? v : []);
/** "ME-42" -> 42, "S-15" -> 15; 0 when there's no number. */
export function keyNum(key) {
  const m = String(key ?? "").match(/(\d+)\s*$/);
  return m ? Number(m[1]) : 0;
}

export function normTicket(raw, key) {
  const r = raw && typeof raw === "object" ? raw : {};
  const k = str(r.key, key);
  return {
    ...r,
    key: k,
    title: str(r.title, ""),
    description: str(r.description, ""),
    status: STATUSES.includes(r.status) ? r.status : "todo",
    label: str(r.label),
    priority: PRIORITIES.includes(r.priority) ? r.priority : "medium",
    points: num(r.points),
    due: str(r.due),
    sprint: str(r.sprint),
    icebox: r.icebox === true,
    rank: num(r.rank, keyNum(k) * 1000),
    checklist: arr(r.checklist).map((c) => ({ text: str(c?.text, ""), done: c?.done === true })),
    links: arr(r.links).filter((l) => l && typeof l === "object").map((l) => ({ ...l, kind: str(l.kind, "url"), ref: str(l.ref, ""), title: str(l.title, "") })),
    activity: arr(r.activity).filter((a) => a && typeof a === "object").map((a) => ({ ...a, at: str(a.at, ""), by: a.by === "agent" ? "agent" : "you", what: str(a.what, "") })),
    created: str(r.created),
    updated: str(r.updated),
    done: str(r.done),
  };
}

export function normSprint(raw, id) {
  const r = raw && typeof raw === "object" ? raw : {};
  const i = str(r.id, id);
  const retro = r.retro && typeof r.retro === "object" ? r.retro : {};
  const texts = (v) => arr(v).map((x) => (typeof x === "string" ? x : str(x?.text, ""))).filter((x) => x !== null);
  return {
    ...r,
    id: i,
    name: str(r.name, `Sprint ${keyNum(i)}`),
    goal: str(r.goal, ""),
    start: str(r.start),
    end: str(r.end),
    state: SPRINT_STATES.includes(r.state) ? r.state : "planning",
    capacity: num(r.capacity, DEFAULT_CAPACITY),
    committed: arr(r.committed).filter((k) => typeof k === "string"),
    added: arr(r.added).filter((k) => typeof k === "string"),
    result: r.result && typeof r.result === "object" ? { carry: "next", done: [], unfinished: [], ...r.result } : null,
    retro: {
      ...retro,
      well: texts(retro.well),
      bad: texts(retro.bad),
      try: arr(retro.try).map((x) => (typeof x === "string" ? { text: x, done: false } : { text: str(x?.text, ""), done: x?.done === true })),
    },
  };
}

export function normConfig(raw) {
  const r = raw && typeof raw === "object" ? raw : {};
  return {
    ...DEFAULT_CONFIG,
    ...r,
    prefix: str(r.prefix, DEFAULT_CONFIG.prefix),
    nextId: num(r.nextId, 1),
    sprintDays: num(r.sprintDays, 14),
    nextSprint: num(r.nextSprint, 1),
    labels: arr(r.labels ?? DEFAULT_CONFIG.labels).map((l) => (typeof l === "string" ? { name: l } : l)).filter((l) => typeof l?.name === "string"),
  };
}

// ---- reading the data (data = { config, tickets, sprints, ... } as Store.data holds it)

export const findTicket = (data, key) => data.tickets.find((t) => t.key === key) ?? null;
export const findSprint = (data, id) => data.sprints.find((s) => s.id === id) ?? null;
export const activeSprint = (data) => data.sprints.find((s) => s.state === "active") ?? null;
export const planningSprint = (data) => data.sprints.find((s) => s.state === "planning") ?? null;
/** Done sprints, newest first. */
export const doneSprints = (data) => data.sprints.filter((s) => s.state === "done").sort((a, b) => keyNum(b.id) - keyNum(a.id));
/** All sprints, newest first. */
export const sprintsNewestFirst = (data) => [...data.sprints].sort((a, b) => keyNum(b.id) - keyNum(a.id));
const byRank = (a, b) => a.rank - b.rank || keyNum(a.key) - keyNum(b.key);
/** Open tickets in no sprint and not iced, in rank order. */
export const backlogTickets = (data) => data.tickets.filter((t) => !t.sprint && !t.icebox && t.status !== "done").sort(byRank);
export const iceboxTickets = (data) => data.tickets.filter((t) => !t.sprint && t.icebox && t.status !== "done").sort(byRank);
export const sprintTickets = (data, id) => data.tickets.filter((t) => t.sprint === id).sort(byRank);
/** Sum of points; unestimated counts 0. */
export const points = (tickets) => tickets.reduce((n, t) => n + (t.points ?? 0), 0);
export const statusCounts = (tickets) => Object.fromEntries(STATUSES.map((s) => [s, tickets.filter((t) => t.status === s).length]));
export const statusPoints = (tickets) => Object.fromEntries(STATUSES.map((s) => [s, points(tickets.filter((t) => t.status === s))]));
/** Average donePts of the last n done sprints, rounded to one decimal; null before the first. */
export function velocity(data, n = 3) {
  const last = doneSprints(data).slice(0, n);
  if (!last.length) return null;
  return Math.round((last.reduce((s, x) => s + (x.result?.donePts ?? 0), 0) / last.length) * 10) / 10;
}
/** Open tickets due within `days` (overdue included), soonest first. Iced tickets are left out. */
export function dueSoon(data, days = 14, day = today()) {
  const until = addDays(day, days);
  return data.tickets.filter((t) => t.due && t.status !== "done" && !t.icebox && t.due <= until).sort((a, b) => a.due.localeCompare(b.due));
}
export const isOverdue = (t, day = today()) => Boolean(t.due) && t.status !== "done" && t.due < day;
/** The latest activity across all tickets: [{ ...entry, key, title }], newest first. */
export function recentActivity(data, n = 6) {
  return data.tickets.flatMap((t) => t.activity.map((a) => ({ ...a, key: t.key, title: t.title })))
    .sort((a, b) => b.at.localeCompare(a.at)).slice(0, n);
}
/** A rank between two neighbours' ranks (either may be null: the list's end). */
export function rankBetween(before, after) {
  if (before == null && after == null) return 1000;
  if (before == null) return after - 1000;
  if (after == null) return before + 1000;
  return (before + after) / 2;
}
/** The sprint result: points of done vs all of the sprint's tickets. */
export function sprintResult(sprint, tickets, carry = "next") {
  const done = tickets.filter((t) => t.status === "done"), unfinished = tickets.filter((t) => t.status !== "done");
  return { committedPts: points(tickets), donePts: points(done), done: done.map((t) => t.key), unfinished: unfinished.map((t) => t.key), carry };
}
/** The next free ticket number: config.nextId, or past any key already on disk. */
export function nextTicketNum(data) {
  return Math.max(data.config.nextId, ...data.tickets.map((t) => keyNum(t.key) + 1));
}
export function nextSprintNum(data) {
  return Math.max(data.config.nextSprint, ...data.sprints.map((s) => keyNum(s.id) + 1));
}

// ---- the store: the files, loaded into `data`, and every change written back through one queue

const STATUS_WHAT = { todo: "moved to To Do", doing: "moved to In Progress", blocked: "marked blocked", done: "marked done" };
const nowIso = () => new Date().toISOString();
const json = (o) => `${JSON.stringify(o, null, 2)}\n`;

export class Store {
  constructor(dir = `${appHome()}/personal`) {
    this.dir = dir;
    // errors: files that couldn't be read (bad JSON), one line each. writeError: the last failed save.
    this.data = { config: normConfig(null), tickets: [], sprints: [], errors: [], writeError: null, loaded: false };
    this.raw = new Map(); // path -> text last seen on disk: a save expects it, so a file changed meanwhile isn't overwritten
    this.queue = Promise.resolve();
    this.pending = 0;
    this.rev = 0; // bumped by every change: a load that raced one is thrown away
    this.onChange = null; // called when queued writes finish (or fail) and after a load
  }

  get busy() { return this.pending > 0; }

  path(kind, id) {
    return kind === "config" ? `${this.dir}/config.json` : `${this.dir}/${kind}/${id}.json`;
  }

  // Reads the whole folder. Skipped while a write is pending. Bad files are listed in data.errors.
  async load() {
    if (this.pending) return false;
    const rev = this.rev, errors = [], raw = new Map();
    if (!checking()) await exec("mkdir", ["-p", `${this.dir}/tickets`, `${this.dir}/sprints`]);
    const read = async (path, label) => {
      const text = await readTextFile(path);
      if (text == null) return { text: null, value: null };
      raw.set(path, text);
      try { return { text, value: JSON.parse(text) }; } catch (e) { errors.push(`${label}: ${e.message ?? e}`); return { text, value: undefined }; }
    };
    const list = async (sub) => {
      const r = await exec("ls", [`${this.dir}/${sub}`]);
      return r.code === 0 ? r.stdout.split("\n").filter((n) => n.endsWith(".json")).map((n) => n.slice(0, -5)) : [];
    };

    const cfg = await read(this.path("config"), "config.json");
    const config = normConfig(cfg.value);
    const tickets = [], sprints = [];
    const [tk, sp] = await Promise.all([list("tickets"), list("sprints")]);
    await Promise.all(tk.map(async (k) => {
      const { value } = await read(this.path("tickets", k), `tickets/${k}.json`);
      if (value && typeof value === "object") tickets.push(normTicket(value, k));
      else if (value !== undefined && value !== null) errors.push(`tickets/${k}.json: not an object`);
    }));
    await Promise.all(sp.map(async (id) => {
      const { value } = await read(this.path("sprints", id), `sprints/${id}.json`);
      if (value && typeof value === "object") sprints.push(normSprint(value, id));
      else if (value !== undefined && value !== null) errors.push(`sprints/${id}.json: not an object`);
    }));
    if (rev !== this.rev || this.pending) return false; // changed while reading: keep the newer in-memory data

    this.raw = raw;
    Object.assign(this.data, { config, tickets, sprints, errors: errors.sort(), loaded: true });
    if (cfg.text == null && !checking()) this.saveConfig(); // first run: write the defaults
    return true;
  }

  // Queues one file write; writes run one at a time, in order. A failed write (the file changed on
  // disk since it was read) shows in data.writeError and reloads the folder once the queue is empty.
  write(path, text) {
    this.rev++;
    this.pending++;
    const run = async () => {
      try {
        await writeTextFile(path, text, this.raw.has(path) ? this.raw.get(path) : null);
        this.raw.set(path, text);
      } catch (e) {
        this.data.writeError = `Not saved ${path.slice(this.dir.length + 1)}: ${e.message ?? e}`;
        this.stale = true;
      } finally {
        this.pending--;
      }
      if (this.pending) return;
      if (this.stale) { this.stale = false; try { await this.load(); } catch (e) { this.data.writeError = String(e.message ?? e); } }
      this.onChange?.();
    };
    this.queue = this.queue.then(run, run);
    return this.queue;
  }

  remove(path) {
    this.rev++;
    this.pending++;
    const run = async () => {
      try { await exec("rm", ["-f", path]); this.raw.delete(path); }
      catch (e) { this.data.writeError = `Not deleted: ${e.message ?? e}`; }
      finally { this.pending--; }
      if (!this.pending) this.onChange?.();
    };
    this.queue = this.queue.then(run, run);
    return this.queue;
  }

  /** Resolves when every queued write has finished. */
  idle() { return this.queue; }

  saveConfig() { return this.write(this.path("config"), json(this.data.config)); }
  saveTicket(t) { t.updated = nowIso(); return this.write(this.path("tickets", t.key), json(t)); }
  saveSprint(s) { return this.write(this.path("sprints", s.id), json(s)); }

  log(t, what, by = "you") { t.activity.push({ at: nowIso(), by, what }); }

  updateConfig(patch) {
    Object.assign(this.data.config, patch);
    this.saveConfig();
  }

  // ---- tickets

  /** A new ticket in the backlog (at its end), from any ticket fields. Returns it. */
  createTicket(fields = {}) {
    const d = this.data, n = nextTicketNum(d), at = nowIso();
    const list = backlogTickets(d), last = list[list.length - 1];
    const t = normTicket({
      title: "", status: "todo", priority: "medium", points: null, sprint: null, icebox: false,
      rank: rankBetween(last?.rank ?? null, null), created: at, done: null, ...fields,
      key: `${d.config.prefix}-${n}`, activity: [{ at, by: "you", what: "created" }],
    });
    d.tickets.push(t);
    d.config.nextId = n + 1;
    this.saveConfig();
    if (t.sprint) this.noteAdded(t);
    this.saveTicket(t);
    return t;
  }

  /** Changes fields of a ticket. Status, priority, points, label, due and icebox changes are logged;
   *  done gets stamped when the status becomes done. Use setSprint to move between sprints. */
  updateTicket(key, patch, what = null) {
    const t = findTicket(this.data, key);
    if (!t) return null;
    const logs = [];
    if ("status" in patch && patch.status !== t.status && STATUSES.includes(patch.status)) {
      logs.push(STATUS_WHAT[patch.status]);
      t.done = patch.status === "done" ? nowIso() : null;
    }
    if ("priority" in patch && patch.priority !== t.priority) logs.push(`set priority to ${patch.priority}`);
    if ("points" in patch && patch.points !== t.points) logs.push(patch.points == null ? "cleared points" : `set points to ${patch.points}`);
    if ("label" in patch && patch.label !== t.label) logs.push(patch.label ? `labelled ${patch.label}` : "cleared label");
    if ("due" in patch && patch.due !== t.due) logs.push(patch.due ? `set due ${patch.due}` : "cleared due date");
    if ("icebox" in patch && patch.icebox !== t.icebox) logs.push(patch.icebox ? "moved to icebox" : "moved out of icebox");
    const { key: _k, activity: _a, done: _d, sprint: _s, ...rest } = patch;
    Object.assign(t, rest);
    for (const w of what ? [...logs, what] : logs) this.log(t, w);
    this.saveTicket(t);
    return t;
  }

  setStatus(key, status) { return this.updateTicket(key, { status }); }

  /** Moves a ticket into a sprint, or to the backlog with null. Adding to the active sprint after
   *  its start records it in the sprint's `added`. */
  setSprint(key, sprintId) {
    const t = findTicket(this.data, key);
    if (!t || t.sprint === sprintId) return t;
    const s = sprintId ? findSprint(this.data, sprintId) : null;
    if (sprintId && !s) return null;
    t.sprint = sprintId ?? null;
    t.icebox = false;
    if (!s) t.rank = rankBetween(null, backlogTickets(this.data).filter((x) => x.key !== key)[0]?.rank ?? null); // back on top of the backlog
    this.log(t, s ? `moved to ${s.name}` : "moved to backlog");
    if (s) this.noteAdded(t);
    this.saveTicket(t);
    return t;
  }

  noteAdded(t) {
    const s = findSprint(this.data, t.sprint);
    if (s?.state === "active" && !s.committed.includes(t.key) && !s.added.includes(t.key)) { s.added.push(t.key); this.saveSprint(s); }
  }

  /** Puts a ticket in the backlog right before `beforeKey` (null: at the end). */
  placeTicket(key, beforeKey = null) {
    const t = findTicket(this.data, key);
    if (!t) return null;
    const list = backlogTickets(this.data).filter((x) => x.key !== key);
    const i = beforeKey ? list.findIndex((x) => x.key === beforeKey) : -1;
    const at = i < 0 ? list.length : i;
    t.rank = rankBetween(list[at - 1]?.rank ?? null, list[at]?.rank ?? null);
    if (t.sprint) { t.sprint = null; this.log(t, "moved to backlog"); }
    t.icebox = false;
    this.saveTicket(t);
    return t;
  }

  deleteTicket(key) {
    const d = this.data, t = findTicket(d, key);
    if (!t) return;
    d.tickets = d.tickets.filter((x) => x !== t);
    this.remove(this.path("tickets", key));
  }

  addComment(key, text) {
    const t = findTicket(this.data, key);
    if (!t || !text.trim()) return null;
    t.activity.push({ at: nowIso(), by: "you", what: text.trim(), comment: true });
    this.saveTicket(t);
    return t;
  }

  addCheck(key, text) {
    const t = findTicket(this.data, key);
    if (!t || !text.trim()) return;
    t.checklist.push({ text: text.trim(), done: false });
    this.saveTicket(t);
  }
  toggleCheck(key, i) {
    const t = findTicket(this.data, key), c = t?.checklist[i];
    if (!c) return;
    c.done = !c.done;
    this.saveTicket(t);
  }
  editCheck(key, i, text) {
    const t = findTicket(this.data, key), c = t?.checklist[i];
    if (!c) return;
    c.text = text;
    this.saveTicket(t);
  }
  removeCheck(key, i) {
    const t = findTicket(this.data, key);
    if (!t?.checklist[i]) return;
    t.checklist.splice(i, 1);
    this.saveTicket(t);
  }

  /** link: { kind: "space"|"worktree"|"pr"|"url", ref, title } */
  addLink(key, link) {
    const t = findTicket(this.data, key);
    if (!t) return;
    t.links.push({ kind: link.kind ?? "url", ref: link.ref ?? "", title: link.title ?? "" });
    this.saveTicket(t);
  }
  removeLink(key, i) {
    const t = findTicket(this.data, key);
    if (!t?.links[i]) return;
    t.links.splice(i, 1);
    this.saveTicket(t);
  }

  // ---- sprints

  /** The planning sprint, created if there is none: "Sprint <nextSprint>", starting the day after
   *  the active sprint ends (or today), sprintDays long, with the last sprint's capacity. */
  planNextSprint() {
    const d = this.data;
    const existing = planningSprint(d);
    if (existing) return existing;
    const n = nextSprintNum(d), active = activeSprint(d), last = sprintsNewestFirst(d)[0];
    const start = active?.end ? addDays(active.end, 1) : today();
    const s = normSprint({
      id: `S-${n}`, name: `Sprint ${n}`, goal: "", start, end: addDays(start, d.config.sprintDays - 1),
      state: "planning", capacity: last?.capacity ?? DEFAULT_CAPACITY, committed: [], added: [], result: null,
    });
    d.sprints.push(s);
    d.config.nextSprint = n + 1;
    this.saveConfig();
    this.saveSprint(s);
    return s;
  }

  /** Changes a sprint's fields (name, goal, start, end, capacity, retro, ...). */
  updateSprint(id, patch) {
    const s = findSprint(this.data, id);
    if (!s) return null;
    const { id: _i, state: _s, committed: _c, added: _a, ...rest } = patch;
    Object.assign(s, rest);
    this.saveSprint(s);
    return s;
  }

  /** Starts a planning sprint. Returns an error message, or null when it started. */
  startSprint(id) {
    const d = this.data, s = findSprint(d, id);
    if (!s || s.state !== "planning") return "Only a planning sprint can start.";
    if (activeSprint(d)) return "Another sprint is still active: complete it first.";
    s.state = "active";
    s.committed = sprintTickets(d, id).map((t) => t.key);
    s.added = [];
    this.saveSprint(s);
    return null;
  }

  /** Completes the active sprint: records the result, then moves unfinished tickets to the planning
   *  sprint (made if needed) with carry "next", or to the backlog with "backlog".
   *  Returns { error } or { next: the planning sprint's id or null }. */
  completeSprint(id, carry = "next") {
    const d = this.data, s = findSprint(d, id);
    if (!s || s.state !== "active") return { error: "Only the active sprint can be completed." };
    const tickets = sprintTickets(d, id);
    s.result = sprintResult(s, tickets, carry);
    const next = carry === "next" && s.result.unfinished.length ? this.planNextSprint() : null; // planned while s is active: starts after it
    s.state = "done";
    this.saveSprint(s);
    this.carry(s, carry);
    return { next: next?.id ?? null };
  }

  /** Changes where a done sprint's unfinished tickets went ("next" or "backlog"), moving those
   *  that are still open and still where the last choice put them. */
  setCarry(id, carry) {
    const s = findSprint(this.data, id);
    if (!s?.result || s.result.carry === carry) return;
    s.result.carry = carry;
    this.saveSprint(s);
    this.carry(s, carry);
  }

  carry(s, carry) {
    const d = this.data;
    const open = s.result.unfinished.map((k) => findTicket(d, k)).filter((t) => t && t.status !== "done");
    if (carry === "next") {
      const moving = open.filter((t) => t.sprint === s.id || !t.sprint);
      if (!moving.length) return;
      const next = this.planNextSprint();
      for (const t of moving) { t.sprint = next.id; t.icebox = false; this.log(t, `carried to ${next.name}`); this.saveTicket(t); }
    } else {
      const plan = planningSprint(d);
      for (const t of open.filter((t) => t.sprint === s.id || (plan && t.sprint === plan.id))) {
        t.sprint = null; this.log(t, "carried to backlog"); this.saveTicket(t);
      }
    }
  }

  // ---- retro (lane: "well" | "bad" | "try"; try items are { text, done })

  addRetro(id, lane, text) {
    const s = findSprint(this.data, id);
    if (!s || !text.trim()) return;
    s.retro[lane].push(lane === "try" ? { text: text.trim(), done: false } : text.trim());
    this.saveSprint(s);
  }
  editRetro(id, lane, i, text) {
    const s = findSprint(this.data, id);
    if (!s || s.retro[lane][i] == null) return;
    if (lane === "try") s.retro.try[i].text = text; else s.retro[lane][i] = text;
    this.saveSprint(s);
  }
  removeRetro(id, lane, i) {
    const s = findSprint(this.data, id);
    if (!s || s.retro[lane][i] == null) return;
    s.retro[lane].splice(i, 1);
    this.saveSprint(s);
  }
  toggleTry(id, i) {
    const s = findSprint(this.data, id), x = s?.retro.try[i];
    if (!x) return;
    x.done = !x.done;
    this.saveSprint(s);
  }
}
