import { View, div, image, svg } from "gpui-kit";
import { v_flex, h_flex } from "gpui-base";
import { run, layout, spaces, agents, panes, theme, checking, shared, setShared, openOverlay, exec, appHome, readTextFile, pickFolder } from "herdr";
import { binding } from "./binding.js";
import { Discovery } from "./discovery.js";
import { PERSONAL, norm, mmApi, mmCall, personalProjects, addPersonal } from "./mm.js";

// Megamind sidebar: company icons on top, then the selected company's projects.
const ONBOARD = { mod: "mm-onboard", kind: "dialog", width: 520, height: 460 };
const BLOCK = "megamind"; // this mod's block in layouts/main.json
const FOLDED = 48; // px at or under which the block shows only its header
const RANK = { blocked: 0, working: 1, done: 2, idle: 3 };
const PALETTE = ["#3b2f63:#c9b8ff", "#1f3b37:#8ee0cf", "#4a2a22:#ffb59c", "#2a3550:#a8c3ff", "#45391c:#f2d27a"];
const under = (dir, folder) => Boolean(dir && folder) && (dir === folder || dir.startsWith(folder + "/")); // both norm()ed
const ICON = (name) => "mods/workspace-chrome/" + name + ".svg";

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
  init(_props, cx) {
    this.companies = [];
    this.projects = {}; // slug -> [project]
    this.personal = [];
    this.avatar = {};
    if (checking()) return;
    this.reset(null);
    this.onboard = shared("mm.onboard")?.at;
    this.session = shared("mm.sessionChanged");
    cx.timer.after(0, (cx) => this.refresh(cx));
    cx.timer.every(15000, (cx) => this.refresh(cx));
  }

  // Folded is the block's real height, not a flag: a divider drag that opens the block shows the list,
  // and one that squeezes it to the header folds it. The layout keeps the size across restarts.
  get collapsed() {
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
    Object.assign(this, { account, companies: [], projects: {}, avatar: {}, me: null, mark: null,
      fetched: 0, hubSpaces: {}, company: account && localStorage.getItem("company:" + account), showOff: false });
    this.discovery = this.pendingLink = null;
    this.publish("mm.catalog", null);
    this.publish("space.people", {});
    this.publish("mm.usage", null);
  }

  refresh(cx) {
    if (this.loading) { this.again = true; return; }
    this.loading = true;
    const session = this.session;
    cx.spawn(async (cx) => {
      try {
        this.personal = await personalProjects();
        const api = await mmApi();
        const status = api && await mmCall(api, "GET", "/v1/status");
        if (session !== this.session) return;
        const account = status?.signed_in && status.account?.id;
        if (!account) {
          this.reset(null);
          if (!this.asked && !shared("mm.onboard")) { this.asked = true; openOverlay(ONBOARD); }
          this.signedOut = api ? "signin" : "install";
          throw Error(api ? "You are not signed in to Megamind yet." : "Megamind (mm) is not installed.");
        }
        if (this.account !== account) { this.reset(account); cx.notify(); }
        this.signedOut = null;
        const get = (path) => mmCall(api, "GET", path, undefined, account);
        const all = await get("/v1/companies");
        const companies = all.filter((c) => c.enrolled);
        const mark = JSON.stringify([account, companies.map((c) => [c.slug, c.user, c.role]), shared("mm.onboard")]);
        const fetchProjects = mark !== this.mark || Date.now() - (this.fetched ?? 0) > 120000;
        const failures = [];
        const rows = await Promise.all(companies.map(async (c) => {
          const base = "/v1/companies/" + encodeURIComponent(c.slug);
          const prior = this.mark === mark ? this.projects[c.slug] ?? [] : [];
          const [projects, hub] = await Promise.all([
            fetchProjects ? get(base + "/projects").catch(() => { failures.push(c.name || c.slug); return prior; }) : prior,
            get(base + "/spaces").catch(() => null),
          ]);
          return { slug: c.slug, projects: Array.isArray(projects) ? projects : [], spaces: hub?.items ?? [] };
        }));
        // The local mm may have switched users during the slower project scan.
        const latest = await get("/v1/status");
        if (session !== this.session) return;
        if (!latest.signed_in || latest.account?.id !== account) {
          this.reset(null);
          throw Error("Account changed. Refreshing…");
        }
        this.companies = companies;
        this.projects = Object.fromEntries(rows.map((r) => [r.slug, r.projects]));
        this.hubSpaces = Object.fromEntries(rows.map((r) => [r.slug, r.spaces]));
        this.mark = mark;
        if (fetchProjects) this.fetched = failures.length ? 0 : Date.now();
        if (this.company !== PERSONAL.slug && !this.projects[this.company]) this.company = companies[0]?.slug ?? null;
        const { email = "", name = "" } = status.account;
        const initials = (name || email).split(/[\s@._-]+/).filter(Boolean).slice(0, 2).map((w) => w[0].toUpperCase()).join("");
        this.me = { initials: initials || "?", name: name || email, color: "#0f6f74", fg: "#ffffff" };
        this.publish("mm.catalog", { account, companies, projects: this.projects, avatar: this.avatar, email, name });
        if (!failures.length) this.discover(cx, account);
        else this.discovery = this.pendingLink = null;
        this.error = failures.length ? "Could not refresh projects: " + failures.join(", ") : null;
        cx.notify();
        await Promise.all(companies.map((c) => this.fetchAvatar(c)));
      } catch (e) {
        this.discovery = this.pendingLink = null;
        this.error = String(e?.message ?? e);
      } finally {
        this.loading = false;
        cx.notify();
        if (this.again) { this.again = false; this.fetched = 0; this.refresh(cx); }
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

  // Asks first: the dialog sets the name, branch and who sees the space.
  open(project) {
    const props = project.personal ? { folder: project.folder } : { company: this.company, project: project.id };
    openOverlay({ mod: "mm-new-space", kind: "dialog", width: 500, height: 540, props });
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
    const views = Object.fromEntries(Object.entries(this.projects).map(([slug, list]) => [slug, view(list)]));
    views[PERSONAL.slug] = view(this.personal);
    const meta = shared("mm.spaces") ?? {};
    const company = dirs(Object.values(this.projects).flat());
    const personal = dirs(this.personal);
    const bindings = new Map(local.map((sp) => [sp.id, binding(sp, this, meta, local)]));
    const inCompany = (sp) => bindings.get(sp.id) || company.some((p) => under(sp.dir, p.dir));
    if (this.me) this.publish("space.people", Object.fromEntries(local.filter((sp) => bindings.get(sp.id))
      .map((sp) => [sp.id, this.people(sp, bindings.get(sp.id))])));
    const unlinked = local.filter((sp) => !inCompany(sp) && !personal.some((p) => under(sp.dir, p.dir)));
    return { views, unlinked };
  }

  // A project and name are not a hub identity: only show a confirmed roster.
  people(sp, m) {
    const slug = m.company;
    const hub = m.hub?.account === this.account && this.hubSpaces?.[slug]?.find((h) => h.id === m.hub.id && h.project_id === m.project);
    const me = this.companies.find((c) => c.slug === slug)?.user;
    if (!hub?.members?.length) return [this.me];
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
      .when(badge > 0, (el) => el.child(div().absolute().top(-5).right(-6).min_w(12).h(12).px(2).rounded(6).flex().items_center().justify_center()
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

  // Signed out or mm missing: a short note with the action, not an error line.
  callout(t) {
    const [lead, rest, action] = this.signedOut === "install"
      ? ["Install Megamind to see your companies' projects.", " Terminals keep working without it.", "Set up"]
      : this.signedOut === "signin"
        ? ["See your companies' projects here.", " Sign in to Megamind; terminals keep working without an account.", "Sign in"]
        : [this.error, "", "Try again"];
    return v_flex().mx(8).my(4).p(10).pl(12).gap(8).rounded(8).bg(t.background).border_1().border_color(t.border)
      .child(div().text_size(12.5).line_height("18px").text_color(this.signedOut ? t.muted : t.blocked)
        .child(h_flex().flex_wrap().child(div().font_semibold().text_color(t.foreground).child(lead)).child(rest)))
      .child(div().id("mm-signin").self_start().h(28).px(12).rounded(7).flex().items_center().cursor_pointer()
        .bg(t.solid).text_color(t.solid_foreground).text_size(12.5).font_medium().hover((s) => s.opacity(0.9))
        .on_click((_e, cx) => this.signedOut ? openOverlay(ONBOARD) : this.refresh(cx)).child(action));
  }

  render(cx) {
    const session = shared("mm.sessionChanged");
    if (session !== this.session && !checking()) {
      this.session = session;
      this.reset(null);
      this.refresh(cx);
    }
    const onboard = shared("mm.onboard")?.at;
    if (onboard && this.onboard !== onboard && !checking()) {
      this.onboard = onboard;
      this.refresh(cx);
    }
    const t = theme();
    const collapsed = this.collapsed;
    const { views, unlinked } = this.model();
    const personal = this.company === PERSONAL.slug;
    const off = personal ? [] : (this.projects[this.company] ?? []).filter((p) => !p.folder);
    const list = (el) => el
      .children((views[this.company] ?? []).map((i) => this.row(t, i)))
      .when(Boolean(off.length && this.discovery), (el) => el.child(this.discovery.render(t, this.company, off, ONBOARD)))
      .when(personal && unlinked.length > 0, (el) => el
        .child(this.label(t, "mm-unlinked", "Open spaces without a project"))
        .children(unlinked.map((sp) => h_flex().id("u-" + sp.id).mx(8).px(8).h(30).flex_none().gap(9).items_center().rounded(7).hover((s) => s.bg(t.hover))
          .child(div().size(7).flex_none())
          .child(div().flex_1().min_w(0).truncate().text_size(13).text_color(t.muted).child(sp.name))
          .child(h_flex().id("link-" + sp.id).flex_none().gap(4).px(6).py(2).rounded(5).items_center().cursor_pointer().text_size(11.5)
            .text_color(t.muted).hover((s) => s.bg(t.raised).text_color(t.foreground)).tooltip(sp.folder)
            .on_click((_e, cx) => this.addFolder(cx, sp.folder))
            .child(svg(ICON("plus")).size(11)).child("Save as project")))))
      .when(personal, (el) => el.child(h_flex().id("mm-add").mx(8).px(8).h(30).flex_none().gap(9).items_center().rounded(7)
        .text_size(13).text_color(t.muted).cursor_pointer().hover((s) => s.bg(t.hover).text_color(t.foreground))
        .on_click((_e, cx) => this.addFolder(cx))
        .child(svg(ICON("folder-plus")).size(13)).child("Add a folder…")));
    return v_flex().id("root").size_full().bg(t.chrome).text_color(t.foreground)
      .child(h_flex().px(16).pt(8).pb(4).gap(6).items_center()
        .child(h_flex().id("mm-fold").flex_1().gap(4).items_center().cursor_pointer().text_size(11.5).font_medium().text_color(t.muted)
          .hover((s) => s.text_color(t.foreground)).on_click(() => this.fold(!collapsed))
          .child("Projects").child(svg(ICON(collapsed ? "chevron-right" : "chevron-down")).size(11)))
        .child(this.chip("agent-accounts", t, false, svg("icons/claude.svg").size(15).text_color("#D97757"), 0, t.working,
          "Claude accounts · Add or switch for Agent", () => openOverlay({ mod: "mm-usage", kind: "dialog", width: 390, height: 390, props: { menu: "anthropic" } })))
        .children(this.companies.map((c) => {
          const avatar = this.avatar[c.slug];
          return this.chip("c-" + c.slug, t, c.slug === this.company,
            avatar ? image(avatar).size(18).rounded(4) : (c.name || c.slug).slice(0, 2).toUpperCase(),
            (views[c.slug] ?? []).filter((i) => i.blocked).length, t.blocked, c.name || c.slug, (_e, cx) => this.select(c.slug, cx));
        }))
        .child(this.chip("c-pessoal", t, personal, svg(ICON("folder")).size(13), personal ? 0 : unlinked.length, t.working,
          "Personal: folders outside your companies", (_e, cx) => this.select(PERSONAL.slug, cx))))
      .when(Boolean(this.error), (el) => el.child(this.callout(t)))
      .when(!collapsed, (el) => el.child(list(v_flex().id("list").flex_1().min_h(0).overflow_y_scrollbar().pb(8))));
  }
}
