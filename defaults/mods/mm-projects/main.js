import { View, div, image, svg } from "gpui-kit";
import { v_flex, h_flex } from "gpui-base";
import { run, layout, props, spaces, agents, panes, theme, checking, shared, setShared, openOverlay, closeOverlay, exec, appHome, readTextFile, pickFolder, window, notify } from "herdr";
import { PAGES, siteUrl, diagnose, teamState, TeamSync, FollowUp } from "./entry.js";
import { mmInstalled } from "./local.js";
import { ensureSelfUpdatingMm } from "./mm-bootstrap.js";

import { binding, pathKey, spaceKey } from "./binding.js";
import { QUEUE, removeQueued } from "./removal.js";
import { Directory } from "./directory.js";
import { Discovery } from "./discovery.js";
import { PERSONAL, norm, mmApi, mmCall, personalProjects, addPersonal } from "./mm.js";

// One catalog for the Herdr sidebar, Megamind title bar and Projects directory.
const ONBOARD = { mod: "mm-onboard", kind: "dialog", width: 520, height: 460 };
const BLOCK = "megamind"; // this mod's block in layouts/main.json
const FOLDED = 48; // px at or under which the block shows only its header
const RANK = { blocked: 0, working: 1, done: 2, idle: 3 };
const PALETTE = ["#3b2f63:#c9b8ff", "#1f3b37:#8ee0cf", "#4a2a22:#ffb59c", "#2a3550:#a8c3ff", "#45391c:#f2d27a"];
const under = (dir, folder) => Boolean(dir && folder) && (dir === folder || dir.startsWith(folder + "/")); // both norm()ed
const ICON = (name) => "mods/workspace-chrome/" + name + ".svg";

const ASK = ["missing", "stopped", "signed_out", "login_failed"]; // opens the onboarding once by itself
const SEEN = "mm.accountSeen"; // the account state last seen: "connected" or "signed_out"
const PROBE = 60000; // how long a look for the mm program counts
const IDLE_DAYS = 3; // a shared space of mine with nobody in it this long suggests archiving

// The GitHub org of a company: the owner most of its project repos live under.
function orgOf(projects) {
  const count = {};
  for (const r of (projects ?? []).flatMap((p) => p.repos ?? [])) {
    const org = /github\.com\/([^/]+)\//.exec(r)?.[1];
    if (org) count[org] = (count[org] ?? 0) + 1;
  }
  return Object.entries(count).sort((a, b) => b[1] - a[1])[0]?.[0] ?? null;
}

export default class MegamindProjects extends View {
  init(initial, cx) {
    const mode = initial ?? props();
    this.desk = mode?.desk;
    if (mode?.directory) {
      this.directory = new Directory(cx);
      this.directory.bound = shared("mm.catalog")?.account;
    }
    this.companies = [];
    this.projects = {}; // slug -> [project]
    this.personal = [];
    this.avatar = {};
    this.teams = [];
    this.follow = new FollowUp();
    this.sync = new TeamSync({
      call: (method, path, body) => mmCall(this.api, method, path, body, this.account),
      last: () => shared("mm.sync")?.at ?? 0,
      mark: (at) => setShared("mm.sync", { at }),
    });
    if (checking()) return;
    this.reset(null);
    this.onboard = shared("mm.onboard")?.at;
    this.session = shared("mm.sessionChanged");
    this.teamChanged = shared("mm.teamChanged");
    cx.timer.after(0, (cx) => this.refresh(cx));
    if (!this.directory) cx.timer.every(15000, (cx) => this.refresh(cx));
    // Only while the person is in the browser for a team: back in the window, or on schedule, sync.
    cx.timer.every(2000, (cx) => { const want = this.follow.tick(window()?.active); if (want) this.refresh(cx, want); });
    // An mm older than 0.5.0 cannot update itself: install a self-updating one once (mm-bootstrap.js).
    if (!this.directory) {
      const bootstrap = (cx) => cx.spawn(async (cx) => { if ((await ensureSelfUpdatingMm()) === "installed") this.refresh(cx); });
      cx.timer.after(60000, bootstrap);
      cx.timer.every(6 * 60 * 60 * 1000, bootstrap);
    }
  }

  async installed() {
    if (!this.probe || Date.now() - this.probe.at > PROBE) this.probe = { at: Date.now(), value: await mmInstalled() };
    return this.probe.value;
  }

  // A team page (or the invites) in the browser, then a check when the person comes back.
  browse(cx, path) {
    cx.open_url(siteUrl(this.status, path));
    this.follow.start();
  }

  // Folded is the block's real height, not a flag: a divider drag that opens the block shows the list,
  // and one that squeezes it to the header folds it. The layout keeps the size across restarts.
  get collapsed() {
    if (this.directory || this.desk) return false;
    const find = (n) => n?.id === BLOCK ? n : (n?.children ?? []).map(find).find(Boolean);
    const px = find(layout())?.size?.px;
    return px !== undefined && px <= FOLDED;
  }

  fold(on) {
    run("layout.resize", on ? { id: BLOCK, px: 38 } : { id: BLOCK, weight: 1.2 });
  }

  select(slug, cx) {
    this.company = slug;
    localStorage.setItem("company:" + this.account, slug);
    if (this.directory) return; // navigation is local, not another scan
    if (this.collapsed) this.fold(false);
    this.fetched = 0; // a click re-reads the projects
    this.refresh(cx);
  }

  // Saves a folder as a personal project: an open space's (linking it), or a picked one, then opened.
  addFolder(cx, linking) {
    cx.spawn(async (cx) => {
      const folder = linking ?? await pickFolder({ prompt: "Choose the project folder" }).catch(() => null);
      if (!folder) return;
      let p;
      try { p = await addPersonal(folder); } catch (e) { this.error = e.message; cx.notify(); return; }
      this.personal = await personalProjects();
      cx.notify();
      if (!linking) { this.select(PERSONAL.slug, cx); this.open(p); }
    });
  }

  // Never reuse a catalog or roster across identity changes.
  reset(account) {
    Object.assign(this, { account, teams: [], companies: [], projects: {}, avatar: {}, me: null, mark: null,
      fetched: 0, hubSpaces: {}, company: account && localStorage.getItem("company:" + account), showOff: false });
    this.follow.stop();
    this.discovery = this.pendingLink = null;
    // Opening a directory must not sign the chat out or interrupt active agents.
    if (this.directory) {
      if (this.directory.catalog) this.directory.clear();
      this.directory.catalog = null;
      return;
    }
    this.publish("mm.catalog", null);
    this.publish("space.people", {});
    this.publish("mm.teamSpaces", null);
    this.publish("mm.usage", null);
  }

  refresh(cx, want) {
    if (this.loading) {
      this.again = true;
      if (want && this.queued !== "manual") this.queued = want;
      return;
    }
    this.checkingNow = want === "manual";
    this.loading = true;
    const session = this.session;
    cx.spawn(async (cx) => {
      try {
        this.personal = await personalProjects();
        let api = null, apiError = null, status = null, statusError = null;
        try { api = await mmApi(); } catch (e) { apiError = e; }
        if (api) status = await mmCall(api, "GET", "/v1/status").catch((e) => { statusError = e; return null; });
        const unreachable = (!api && !apiError) || (statusError && !statusError.status);
        this.diag = diagnose({ api, apiError, status, statusError, installed: unreachable ? await this.installed() : undefined });
        if (session !== this.session) return;
        this.noticeAccount(this.diag);
        this.api = api;
        this.status = status;
        this.error = null;
        const account = this.diag.account;
        if (!account) {
          this.hubSpaces = {};
          if (!["stopped", "api_error", "checking"].includes(this.diag.kind)) this.reset(null);
          if (!this.directory && !this.asked && !shared("mm.onboard") && ASK.includes(this.diag.kind)) { this.asked = true; openOverlay(ONBOARD); }
          return;
        }
        if (this.account !== account) { this.reset(account); cx.notify(); }
        const get = (path) => mmCall(api, "GET", path, undefined, account);
        const all = want ? (await this.sync.refresh({ manual: want === "manual" })).companies : await get("/v1/companies");
        const teams = all.map(teamState);
        const companies = all.filter((_c, i) => teams[i].usable);
        const mark = JSON.stringify([account, companies.map((c) => [c.slug, c.user, c.role]), shared("mm.onboard")]);
        // A link made in the directory may be newer than this copy's cache.
        const changed = !this.directory && shared("mm.catalog")?.relinked;
        const fetchProjects = changed || mark !== this.mark || Date.now() - (this.fetched ?? 0) > 120000;
        // Deletions asked for in the close dialog or the Spaces list, before the list is read again.
        if (!this.directory) await removeQueued(api, account);
        const failures = [];
        const rows = await Promise.all(companies.map(async (c) => {
          const base = "/v1/companies/" + encodeURIComponent(c.slug);
          const prior = this.mark === mark ? this.projects[c.slug] ?? [] : [];
          const [projects, hub] = await Promise.all([
            fetchProjects ? get(base + "/projects").catch(() => { failures.push(c.name || c.slug); return prior; }) : prior,
            this.directory ? null : get(base + "/spaces").catch(() => null),
          ]);
          return { slug: c.slug, projects: Array.isArray(projects) ? projects : [], spaces: Array.isArray(hub?.items) ? hub.items : [] };
        }));
        // The local mm may have switched users during the slower project scan.
        const latest = await get("/v1/status");
        if (session !== this.session) return;
        if (!latest.signed_in || latest.account?.id !== account) {
          this.reset(null);
          throw Error("Account changed. Refreshing…");
        }
        this.teams = teams;
        this.companies = companies;
        const ob = shared("mm.onboard");
        this.onboard = ob?.at;
        if (ob?.outcome === "personal" && ob.at !== this.seenOnboard && (!ob.account || ob.account === account)) {
          this.seenOnboard = ob.at;
          this.company = PERSONAL.slug;
          localStorage.setItem("company:" + account, PERSONAL.slug);
        }
        this.projects = Object.fromEntries(rows.map((r) => [r.slug, r.projects]));
        this.hubSpaces = Object.fromEntries(rows.map((r) => [r.slug, r.spaces]));
        this.mark = mark;
        if (fetchProjects) this.fetched = failures.length ? 0 : Date.now();
        if (this.company !== PERSONAL.slug && !teams.some(t => t.slug === this.company)) this.company = companies[0]?.slug ?? teams[0]?.slug ?? PERSONAL.slug;
        const { email = "", name = "" } = status.account;
        const initials = (name || email).split(/[\s@._-]+/).filter(Boolean).slice(0, 2).map((w) => w[0].toUpperCase()).join("");
        this.me = { initials: initials || "?", name: name || email, color: "#0f6f74", fg: "#ffffff" };
        const catalog = { account, companies, teams: teams.map(({slug, name, state}) => ({slug, name, state})), projects: this.projects, avatar: this.avatar, email, name };
        // Browsing must not overwrite the live catalog (or its avatars) with a
        // partial read. Only hand off a newly verified folder to New space.
        if (this.directory) this.directory.catalog = failures.length ? null : catalog;
        else if (!changed || !failures.length) {
          if (changed) delete this.sent["mm.catalog"];
          this.publish("mm.catalog", catalog);
        }
        if (!failures.length && !this.desk) this.discover(cx, account);
        else this.discovery = this.pendingLink = null;
        this.error = failures.length ? "Could not refresh projects: " + failures.join(", ") : null;
        cx.notify();
        if (!this.directory) await Promise.all(companies.map((c) => this.fetchAvatar(c)));
      } catch (e) {
        if (session !== this.session) return;
        this.hubSpaces = {};
        this.discovery = this.pendingLink = null;
        this.error = String(e?.message ?? e);
      } finally {
        this.checkingNow = this.loading = false;
        cx.notify();
        if (this.again) { const next = this.queued; this.queued = null; this.again = false; this.fetched = 0; this.refresh(cx, next); }
      }
    });
  }

  // Re-read the catalog after linking. New space only sees a verified folder,
  // and only if the same account and team are still on screen.
  discover(cx, account) {
    if (!account) { this.discovery = null; return; }
    if (account !== this.discovery?.account) {
      this.pendingLink = null;
      this.discovery = new Discovery(account, (cx, choice) => {
        if (this.discovery?.account !== account) return;
        this.pendingLink = choice;
        this.fetched = 0;
        this.refresh(cx);
      });
    }
    this.discovery.update(cx, this.projects);
    const pending = this.pendingLink;
    if (!pending) return;
    this.pendingLink = null;
    const linked = this.projects[pending.slug]?.find((p) => p.id === pending.p.id);
    if (this.company === pending.slug && norm(linked?.folder) === norm(pending.folder)) this.open(linked);
  }

  publish(key, value) {
    const json = JSON.stringify(value);
    if (json !== this.sent?.[key] || (value == null && shared(key) != null)) { this.sent = { ...this.sent, [key]: json }; setShared(key, value); }
  }

  // The company's GitHub org avatar, downloaded once into data/mm-avatars.
  async fetchAvatar(c) {
    const org = orgOf(this.projects[c.slug]), avatars = this.avatar;
    if (!org || this.avatar[c.slug]) return;
    const rel = "data/mm-avatars/" + org + ".png";
    const file = appHome() + "/" + rel;
    const cached = await readTextFile(file).then((t) => t !== null, () => true); // a PNG is not UTF-8: it throws, so it exists
    const ok = cached || (await exec("curl", ["-fsSL", "--create-dirs", "--max-time", "15", "-o", file, `https://github.com/${org}.png?size=96`]).catch(() => null))?.code === 0;
    if (ok) avatars[c.slug] = rel;
  }

  directoryExpired() {
    const bound = this.directory.bound;
    return this.session !== shared("mm.sessionChanged") || (bound && bound !== shared("mm.catalog")?.account);
  }

  // Asks first: the dialog sets the name, branch and who sees the space.
  open(project) {
    if (this.directory) {
      if (this.directoryExpired()) return;
      if (!project.personal) {
        const current = shared("mm.catalog");
        if (!this.account || (current && current.account !== this.account) || !this.projects[this.company]?.includes(project)) return;
        const linked = current?.projects?.[this.company]?.find(p => p.id === project.id);
        if (norm(linked?.folder) !== norm(project.folder)) {
          if (this.directory.catalog?.account !== this.account) return;
          this.publish("mm.catalog", { ...this.directory.catalog, avatar: current?.avatar ?? {}, relinked: true });
        }
      }
      closeOverlay(props().overlay);
    }
    const target = project.personal ? { folder: project.folder } : { company: this.company, project: project.id };
    openOverlay({ mod: "mm-new-space", kind: "dialog", width: 500, height: 540, props: target });
  }

  // One pass over the window per render: each project's space and agents, the unlinked spaces,
  // and who is in each space (shared "space.people", drawn by the Spaces list).
  model() {
    const cwd = Object.fromEntries((panes() ?? []).map((p) => [p.pane, norm(p.cwd)]));
    const local = spaces().filter((s) => !s.machine && s.folder).map((s) => ({ ...s, dir: norm(s.folder) }));
    const live = agents().map((a) => ({ status: a.status, dir: cwd[a.pane] }));
    const dirs = (list) => list.filter((p) => p.folder).map((p) => ({ p, dir: norm(p.folder) }));
    const view = (list) => dirs(list).map(({ p, dir }) => {
      const mine = live.filter((a) => under(a.dir, dir));
      const count = (s) => mine.filter((a) => a.status === s).length;
      const space = local.find((s) => under(s.dir, dir));
      const status = mine.map((a) => a.status).sort((a, b) => (RANK[a] ?? 4) - (RANK[b] ?? 4))[0] ?? (space ? "idle" : null);
      return { p, space, status, working: count("working"), blocked: count("blocked") };
    }).sort((a, b) => (RANK[a.status] ?? 5) - (RANK[b.status] ?? 5) || (a.p.title || a.p.id).localeCompare(b.p.title || b.p.id));
    const views = Object.create(null);
    if (!this.desk) {
      for (const [slug, list] of Object.entries(this.projects)) views[slug] = view(list);
      views[PERSONAL.slug] = view(this.personal);
    }
    const meta = shared("mm.spaces") ?? {};
    const company = dirs(Object.values(this.projects).flat());
    const personal = dirs(this.personal);
    const bindings = new Map(local.map((sp) => [sp.id, binding(sp, this, meta, local)]));
    if (this.me && !this.directory && !checking()) this.migrate(bindings, meta, local);
    const inCompany = (sp) => bindings.get(sp.id) || company.some((p) => under(sp.dir, p.dir));
    if (this.me && !this.directory) this.publishSpaces(bindings);
    const unlinked = local.filter((sp) => !inCompany(sp) && !personal.some((p) => under(sp.dir, p.dir)));
    return { views, unlinked };
  }

  // An old link by folder holds only while the space keeps its name. Once it is confirmed,
  // keep it by the space's ID instead, so a rename or a second space in the folder can't lose it.
  migrate(bindings, meta, local) {
    let next = null;
    for (const sp of local) {
      const m = bindings.get(sp.id), folder = pathKey(sp.folder), key = spaceKey(this.account, sp.id);
      const legacy = meta[folder] ?? meta[sp.folder];
      if (!m || m !== legacy || meta[key] || m.hub?.account !== this.account) continue;
      next ??= { ...meta };
      next[key] = { ...m, account: this.account, folder };
      delete next[folder]; delete next[sp.folder];
    }
    if (next) setShared("mm.spaces", next);
  }

  // Shared is the same company list as the agents' spaces_list, independent
  // of local folders and aliases. Never collapse distinct IDs on one branch.
  publishSpaces(bindings) {
    const feature = "space_sessions_v1";
    const capable = this.status?.signed_in && this.status.account?.id === this.account && this.status.features?.includes(feature);
    const people = {}, rows = [], linked = new Map(), seen = new Set();
    const key = (slug, project, id) => JSON.stringify([slug, project, id]);
    for (const [id, m] of bindings) {
      if (!m) continue;
      people[id] = [this.me];
      if (!m.hub?.id || m.hub.account !== this.account) continue;
      const k = key(m.company, m.project, m.hub.id);
      if (!linked.has(k)) linked.set(k, []);
      linked.get(k).push(id);
    }
    for (const c of this.companies) {
      if (!c.user || c.role === "guest") continue;
      for (const h of this.hubSpaces?.[c.slug] ?? []) {
        if (!h?.id || !h.project_id || !h.name || h.visibility !== "shared" || !Array.isArray(h.members)) continue;
        const identity = JSON.stringify([c.slug, h.id]);
        if (seen.has(identity)) continue;
        seen.add(identity);
        const joined = h.members.some(x => x.id === c.user && x.role !== "guest");
        const faces = this.faces(h, c.user);
        const ids = joined && linked.get(key(c.slug, h.project_id, h.id));
        if (ids) for (const id of ids) people[id] = faces;
        // Only a count, never agent notes, messages or local paths.
        const exact = capable && c.features?.includes(feature);
        const agentCount = exact ? h.members.reduce((n, m) => n + (m.agents?.length ?? 0), 0) : 0;
        // Mine, and nobody in it (no agent, no guest) since last_active_at: suggest archiving.
        // An older hub has no last_active_at and never suggests it.
        const mine = h.owner ? h.owner === c.user : h.members.some(x => x.id === c.user && x.role === "owner");
        const busy = h.members.some(x => x.role === "guest" || x.agents?.length);
        const last = Date.parse(h.last_active_at ?? "");
        const days = mine && !busy && Number.isFinite(last) ? Math.floor((Date.now() - last) / 864e5) : 0;
        rows.push({ slug: c.slug, user: c.user, id: h.id, project: h.project_id, name: h.name, branch: h.branch,
          work: !!(joined && exact), joined, faces, agentCount, localId: ids?.length === 1 ? ids[0] : null,
          localIds: ids || [], mine, idleDays: days >= IDLE_DAYS ? days : 0 });
      }
    }
    this.publish("space.people", people);
    this.publish("mm.teamSpaces", rows.length ? { account: this.account, session: this.session, rows } : null);
  }

  faces(hub, me) {
    const face = (x) => {
      if (x.id && x.id === me) return this.me;
      const label = x.name || x.handle || "?", [bg, fg] = PALETTE[[...label].reduce((n, ch) => n + ch.charCodeAt(0), 0) % PALETTE.length].split(":");
      const initials = label.split(/[\s@._-]+/).filter(Boolean).slice(0, 2).map((w) => w[0].toUpperCase()).join("") || "?";
      return x.role === "guest" ? { initials, name: label + " (guest)", color: "#45391c", fg: "#f2d27a" } : { initials, name: label, color: bg, fg };
    };
    const rank = (x) => (x.id === me ? 0 : x.role === "guest" ? 2 : 1);
    return [...hub.members].sort((a, b) => rank(a) - rank(b)).map(face);
  }

  // Company chips at full strength; the selected one is lifted. The badge counts what needs you.
  chip(id, t, on, body, badge, badgeColor, tooltip, onClick) {
    return div().id(id).relative().w(24).h(24).rounded(6).flex().items_center().justify_center().cursor_pointer()
      .text_size(10.5).font_semibold().text_color(on ? t.foreground : t.muted).tooltip(tooltip)
      .when(on, (el) => el.bg(t.background).border_1().border_color(t.input))
      .when(!on, (el) => el.hover((s) => s.bg(t.hover)))
      .on_click(onClick).child(body)
      .when(Boolean(badge), (el) => el.child(div().absolute().top(-5).right(-6).min_w(12).h(12).px(2).rounded(6).flex().items_center().justify_center()
        .bg(badgeColor).border_2().border_color(t.chrome).text_size(8.5).font_bold().text_color("#ffffff").child(String(badge))));
  }

  // A dot only when something runs or a space is open; an idle project is muted text.
  row(t, { p, space, status, working, blocked }) {
    const note = blocked ? "needs you" : working ? `${working} agent${working > 1 ? "s" : ""}` : space?.branch ?? "";
    return h_flex().id("p-" + p.id).mx(8).px(8).h(30).flex_none().gap(9).items_center().rounded(7)
      .when(Boolean(space?.active), (el) => el.bg(t.selected))
      .when(Boolean(p.folder), (el) => el.cursor_pointer().hover((s) => s.bg(t.hover)).on_click(() => this.open(p)))
      .child(div().size(7).rounded_full().flex_none()
        .when(Boolean(status), (el) => el.bg(blocked ? t.blocked : working ? t.working : status === "done" ? t.done : t.idle))
        .when(Boolean(working && !blocked), (el) => el.loop("opacity", { from: 0.35, to: 1, period: 1200 })))
      .child(div().flex_1().min_w(0).truncate().text_size(13).text_color(status ? t.foreground : t.muted).child(p.title || p.id))
      .when(Boolean(note), (el) => el.child(div().flex_none().max_w(120).truncate().text_size(12)
        .when(Boolean(blocked), (n) => n.font_medium()).text_color(blocked ? t.blocked : working ? t.working : t.dim).child(note)));
  }

  label(t, id, text, onClick, open) {
    return h_flex().id(id).px(16).pt(10).pb(4).gap(4).items_center().text_size(11.5).text_color(t.dim)
      .when(Boolean(onClick), (el) => el.cursor_pointer().hover((s) => s.text_color(t.muted)).on_click(onClick)
        .child(svg(ICON(open ? "chevron-down" : "chevron-right")).size(11)))
      .child(text);
  }

  // mm missing, stopped, failing, or signed out: a short note with the action, not an error line.
  // mm lost the Megamind account: say so once, when it goes from connected to signed out (also
  // across restarts), with Entrar one click away. The onboarding opens by itself only on a first run.
  noticeAccount(d) {
    if (this.directory || checking()) return;
    const now = d.kind === "signed_in" ? "connected" : d.kind === "signed_out" ? "signed_out" : null;
    const seen = shared(SEEN);
    if (!now || seen === now) return;
    setShared(SEEN, now);
    if (seen === "connected" && now === "signed_out") notify({
      title: "Conta Megamind desconectada",
      body: (d.email ? d.email + " · " : "") + "Entre de novo para reconectar as empresas.",
      level: "warning",
      action: { name: "mod.open", args: { name: "mm-integrations" } },
    });
  }

  // The onboarding dialog does the fixing (download, start, sign in), so every action opens it.
  get problem() {
    const kind = this.diag?.kind;
    return Boolean(this.error) || (Boolean(kind) && !["signed_in", "checking"].includes(kind));
  }

  callout(t) {
    const d = this.diag ?? {};
    const signIn = ["See your teams' projects here.", " Entre na conta Megamind; os terminais funcionam sem conta.", "Entrar"];
    const [lead, rest, action] = this.error ? [this.error, "", "Try again"] : {
      missing: ["Install Megamind to see your teams' projects.", " Terminals keep working without it.", "Set up"],
      stopped: ["Megamind isn't running.", " Start it to see your teams' projects; terminals keep working.", "Start"],
      api_error: ["Megamind had a problem.", " " + (d.detail || "Try again in a moment."), "Open Megamind"],
      login_pending: ["Termine a entrada no navegador.", "", "Abrir"],
      login_failed: ["A entrada não terminou.", " " + (d.detail || "Tente de novo."), "Entrar"],
      signed_out: d.email ? ["Conta Megamind desconectada.", ` Entre de novo como ${d.email} para reconectar as empresas.`, "Entrar"] : signIn,
    }[d.kind] ?? signIn;
    const bad = Boolean(this.error) || d.kind === "api_error";
    return v_flex().mx(8).my(4).p(10).pl(12).gap(8).rounded(8).bg(t.background).border_1().border_color(t.border)
      .child(div().text_size(12.5).line_height("18px").text_color(bad ? t.blocked : t.muted)
        .child(h_flex().flex_wrap().child(div().font_semibold().text_color(t.foreground).child(lead)).child(rest)))
      .child(div().id("mm-signin").self_start().h(28).px(12).rounded(7).flex().items_center().cursor_pointer()
        .bg(t.solid).text_color(t.solid_foreground).text_size(12.5).font_medium().hover((s) => s.opacity(0.9))
        .on_click((_e, cx) => this.error ? this.refresh(cx) : openOverlay(ONBOARD)).child(action));
  }

  // A team that isn't connected yet: its state in words, and what can be done from here.
  teamPanel(t, team) {
    const color = { done: t.done, working: t.working, blocked: t.blocked }[team.tone] ?? t.muted;
    const btn = (id, label, primary, onClick) => div().id(id).h(28).px(12).rounded(7).flex().items_center().cursor_pointer()
      .text_size(12.5).font_medium().hover((s) => s.opacity(0.9)).on_click(onClick).child(label)
      .bg(primary ? t.solid : t.raised).text_color(primary ? t.solid_foreground : t.foreground);
    return v_flex().id("team-" + team.slug).mx(8).my(4).p(10).pl(12).gap(6).rounded(8).bg(t.background).border_1().border_color(t.border)
      .child(h_flex().gap(6).items_center()
        .child(div().size(7).rounded_full().flex_none().bg(color))
        .child(div().flex_1().min_w(0).truncate().text_size(12.5).font_semibold().text_color(t.foreground).child(team.name))
        .child(div().flex_none().text_size(12).text_color(color).child(team.label)))
      .child(div().text_size(12.5).line_height("18px").text_color(t.muted).child(team.detail))
      .when(Boolean(team.error), (el) => el.child(div().truncate().text_size(11.5).text_color(t.dim).child(team.error)))
      .child(h_flex().gap(8).pt(2)
        .child(btn("team-check", this.checkingNow ? "Checking…" : "Check again", team.tone !== "blocked", (_e, cx) => this.refresh(cx, "manual")))
        .when(team.tone === "blocked", (el) => el.child(btn("team-site", "Open on the site", true, (_e, cx) => this.browse(cx, PAGES.team(team.slug))))));
  }

  render(cx) {
    const session = shared("mm.sessionChanged");
    if (this.directory && !checking() && this.directoryExpired()) {
      closeOverlay(props().overlay);
      return div();
    }
    if (session !== this.session && !checking()) {
      this.session = session;
      this.reset(null);
      this.refresh(cx);
    }
    const removals = shared(QUEUE), asked = JSON.stringify(removals ?? []);
    if (!this.directory && !checking() && asked !== this.removals) {
      this.removals = asked;
      if (removals?.some((r) => r.account === this.account)) this.refresh(cx);
    }
    const changed = shared("mm.teamChanged");
    if (!this.directory && changed !== this.teamChanged && !checking()) {
      this.teamChanged = changed;
      this.refresh(cx);
    }
    const onboard = shared("mm.onboard")?.at;
    if (onboard && this.onboard !== onboard && !checking()) {
      this.onboard = onboard;
      this.refresh(cx);
    }
    const t = theme();
    const { views, unlinked } = this.model();
    // A zero-width title bar slot keeps accounts and the Spaces roster live even
    // with the sidebar hidden. Only the directory needs repository discovery.
    if (this.desk) return div().id("mm-catalog");
    const collapsed = this.collapsed;
    const personal = this.company === PERSONAL.slug || Boolean(this.directory && !this.company);
    const waiting = personal ? null : this.teams.find((x) => x.slug === this.company && !x.usable);
    const off = personal ? [] : (this.projects[this.company] ?? []).filter((p) => !p.folder);
    const list = (el, rows = views[this.company] ?? [], missing = off, loose = unlinked) => el
      .when(Boolean(waiting), (el) => el.child(this.teamPanel(t, waiting)))
      .children(rows.map((i, index) => this.directory ? this.directory.row(t, this, i, index) : this.row(t, i)))
      .when(Boolean(missing.length && this.discovery), (el) => el.child(this.discovery.render(t, this.company, missing, ONBOARD)))
      .when(personal && loose.length > 0, (el) => el
        .child(this.label(t, "mm-unlinked", "Open spaces without a project"))
        .children(loose.map((sp) => h_flex().id("u-" + sp.id).mx(8).px(8).h(30).flex_none().gap(9).items_center().rounded(7).hover((s) => s.bg(t.hover))
          .child(div().size(7).flex_none())
          .child(div().flex_1().min_w(0).truncate().text_size(this.directory ? 12 : 13).text_color(t.muted).child(sp.name))
          .child(h_flex().id("link-" + sp.id).flex_none().gap(4).px(6).py(2).rounded(5).items_center().cursor_pointer().text_size(11.5)
            .text_color(t.muted).hover((s) => s.bg(t.raised).text_color(t.foreground)).tooltip(sp.folder)
            .on_click((_e, cx) => this.addFolder(cx, sp.folder))
            .child(svg(ICON("plus")).size(11)).child("Save as project")))))
      .when(personal, (el) => el.child(h_flex().id("mm-add").mx(8).px(8).h(30).flex_none().gap(9).items_center().rounded(7)
        .text_size(this.directory ? 12 : 13).text_color(t.muted).cursor_pointer().hover((s) => s.bg(t.hover).text_color(t.foreground))
        .on_click((_e, cx) => this.addFolder(cx))
        .child(svg(ICON("folder-plus")).size(13)).child("Add a folder…")))
      // Signed in without a team: invites and joining live in the onboarding dialog.
      .when(personal && this.diag?.kind === "signed_in" && !this.teams.length, (el) => el.child(h_flex().id("mm-join").mx(8).px(8).h(30).flex_none().gap(9)
        .items_center().rounded(7).text_size(this.directory ? 12 : 13).text_color(t.muted).cursor_pointer().hover((s) => s.bg(t.hover).text_color(t.foreground))
        .on_click(() => openOverlay(ONBOARD)).child(svg(ICON("plus")).size(13)).child("Join a team…")));
    const accounts = this.chip("agent-accounts", t, false, svg("icons/claude.svg").size(15).text_color(this.directory ? t.megamind ?? t.foreground : "#D97757"), 0, t.working,
      "Claude accounts · Add or switch for Agent", () => openOverlay({ mod: "mm-usage", kind: "dialog", width: 390, height: 390, props: { menu: "anthropic" } }));
    if (this.directory) return this.directory.render(t, this, { views, off, unlinked, list, accounts, waiting });
    return v_flex().id("root").size_full().bg(t.chrome).text_color(t.foreground)
      .child(h_flex().px(16).pt(8).pb(4).gap(6).items_center()
        .child(h_flex().id("mm-fold").flex_1().gap(4).items_center().cursor_pointer().text_size(11.5).font_medium().text_color(t.muted)
          .hover((s) => s.text_color(t.foreground)).on_click(() => this.fold(!collapsed))
          .child("Projects").child(svg(ICON(collapsed ? "chevron-right" : "chevron-down")).size(11)))
        .child(accounts)
        .children(this.teams.map((c) => {
          const avatar = this.avatar[c.slug];
          // A team that isn't connected keeps its chip, marked: "…" while joining, "!" when blocked.
          const badge = c.usable ? (views[c.slug] ?? []).filter((i) => i.blocked).length : c.tone === "blocked" ? "!" : "…";
          return this.chip("c-" + c.slug, t, c.slug === this.company,
            avatar ? image(avatar).size(18).rounded(4) : (c.name || c.slug).slice(0, 2).toUpperCase(),
            badge, c.tone === "working" ? t.working : t.blocked, c.usable ? c.name : `${c.name}: ${c.label.toLowerCase()}`, (_e, cx) => this.select(c.slug, cx));
        }))
        .child(this.chip("c-pessoal", t, personal, svg(ICON("folder")).size(13), personal ? 0 : unlinked.length, t.working,
          "Personal: folders outside your companies", (_e, cx) => this.select(PERSONAL.slug, cx))))
      .when(this.problem, (el) => el.child(this.callout(t)))
      .when(!collapsed, (el) => el.child(list(v_flex().id("list").flex_1().min_h(0).overflow_y_scrollbar().pb(8))));
  }
}
