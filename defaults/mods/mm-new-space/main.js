import { View, div, image, svg } from "gpui-kit";
import { v_flex, h_flex, InputState, Input } from "gpui-base";
import { run, props, closeOverlay, theme, checking, spaces, shared, setShared, exec, home, appHome, readTextFile, pickFolder } from "herdr";
import * as native from "herdr";
import { TeamSpace } from "./team.js";
import { binding, pathKey, spaceKey } from "./binding.js";
import { PERSONAL, UNAVAILABLE, norm, mmApi, mmCall, personalProjects, addPersonal } from "./mm.js";

// "New space": a name, a catalog project, an optional new branch (a git worktree) and who sees it.
const ICON = (name) => "mods/workspace-chrome/" + name + ".svg";
const slug = (s) => s.trim().toLowerCase().normalize("NFD").replace(/[\u0300-\u036f]/g, "").replace(/[^a-z0-9._/-]+/g, "-").replace(/^-+|-+$/g, "");
const dash = (s) => s.replace(/\//g, "-");

async function git(cwd, args) {
  const r = await exec("git", ["-C", cwd, ...args], { timeout: 600000 });
  return { ok: r.code === 0, out: r.stdout.trim(), err: r.stderr.trim() };
}

// The catalog project of a space: as recorded in shared "mm.spaces" when made here, else by folder.
function projectOf(space, cat, meta) {
  const m = binding(space, cat, meta, spaces());
  if (m?.noCheckout) return null;
  for (const c of cat?.companies ?? []) for (const p of cat.projects?.[c.slug] ?? [])
    if (m?.company === c.slug && m.project === p.id) return { company: c, project: p };
  return null;
}

// The space's hub entry, when shared and the hub has spaces; null keeps it local.
async function hubSpace(company, account, body) {
  const api = await mmApi();
  const status = api && await mmCall(api, "GET", "/v1/status");
  if (!status) return null;
  if (!status.signed_in || !account || status.account?.id !== account) throw Error("The account changed. Wait for the catalog to refresh.");
  if (!status.features?.includes("spaces_v1")) return null;
  try {
    const { id } = await mmCall(api, "POST", `/v1/companies/${encodeURIComponent(company)}/spaces`, body, status.account.id);
    return id ? { id, account } : null;
  } catch (e) { if (e.message !== UNAVAILABLE) throw e; return null; }
}

async function worktreeRoot() {
  const text = await readTextFile(appHome() + "/settings.json").catch(() => null);
  let dir = "~/.herdr/worktrees";
  try { dir = JSON.parse(text ?? "{}")?.worktrees?.directory || dir; } catch {}
  return norm(dir.replace(/^~(?=\/|$)/, home()));
}

// The fork's private launcher returns the actual committed space ID. The
// destination is fixed before its shell starts, even for simultaneous opens.
async function launch(args, record, current) {
  if (!current()) return "Account changed. Reopen New space.";
  const id = await native.launchWorkspace(args, record);
  if (!id || !current()) return "Space or account changed. Check Spaces before retrying.";
  setShared("mm.spaces", { ...shared("mm.spaces"), [spaceKey(record.account, id)]: record });
  setShared("mm.teamChanged", Date.now());
  return "";
}

export default class MegamindNewSpace extends View {
  init(_props, cx) {
    const p = props() ?? {};
    const cat = shared("mm.catalog");
    this.account = cat?.account;
    if (p.team) {
      this.team = new TeamSpace(p.team);
      if (!checking()) cx.spawn(async cx => {
        try { await this.team.prepare(); } catch (e) { this.error = e.message; }
        cx.notify();
      });
      return;
    }
    this.options = [{ c: null, p: null }, ...(cat?.companies ?? []).flatMap((c) => (cat.projects?.[c.slug] ?? []).filter((x) => x.folder).map((x) => ({ c, p: x })))];
    const here = projectOf(spaces().find((s) => s.active), cat, shared("mm.spaces"));
    // The last project and visibility picked here are the defaults next time.
    let last = null;
    try { last = JSON.parse(localStorage.getItem("last:" + this.account) ?? "null"); } catch {}
    this.want = p.folder ? { folder: p.folder } : p.project ? { c: p.company, p: p.project } : here ? { c: here.company.slug, p: here.project.id } : last;
    this.choose(this.want);
    if (this.pick === 0 && this.options.length > 1 && !this.want) this.pick = 1;
    this.shared = (localStorage.getItem("shared:" + this.account) ?? localStorage.getItem("shared")) !== "0";
    this.picking = false;
    this.error = "";
    this.busy = false;
    this.name = InputState.new({ placeholder: "checkout-novo" });
    this.branch = InputState.new({ value: "main", placeholder: "main" });
    this.focus = "name";
    for (const [key, input] of [["name", this.name], ["branch", this.branch]]) {
      input.on("change", (_e, cx) => { this.error = ""; cx.notify(); });
      input.on("submit", (_e, cx) => this.go(cx));
      input.on("focus", (_e, cx) => { this.focus = key; cx.notify(); });
    }
    this.handle = cx.focus_handle();
    if (checking()) return;
    cx.timer.every(1000, () => {
      if (this.account !== shared("mm.catalog")?.account) this.close();
    });
    cx.timer.after(0, (cx) => {
      cx.spawn(async (cx) => {
        const mine = await personalProjects();
        this.options.push(...mine.map((x) => ({ c: PERSONAL, p: x })));
        if (this.want && this.pick === 0) this.choose(this.want);
        cx.notify();
      });
    });
    cx.timer.after(60, () => this.name.focus());
  }

  close() { if (this.team) this.team.closed = true; closeOverlay(props().overlay); }

  choose(want) {
    const i = this.options.findIndex((o) => want && o.p && (want.folder ? o.p.personal && norm(o.p.folder) === norm(want.folder) : o.c?.slug === want.c && o.p?.id === want.p));
    if (i >= 0) this.pick = i;
    else if (this.pick === undefined) this.pick = 0;
  }

  // Any folder on this computer becomes a personal project, then the space's project.
  pickOther(cx) {
    this.picking = false;
    cx.spawn(async (cx) => {
      const folder = await pickFolder({ prompt: "Choose the space folder" }).catch(() => null);
      if (folder) {
        let p;
        try { p = await addPersonal(folder); } catch (e) { this.error = e.message; cx.notify(); return; }
        if (!this.options.some((o) => o.p?.id === p.id)) this.options.push({ c: PERSONAL, p });
        this.choose({ folder: p.folder });
        if (!this.name.value().trim()) this.name.set_value(p.title);
      }
      cx.notify();
    });
  }

  go(cx) {
    if (this.busy || checking()) return;
    this.busy = true; this.error = ""; cx.notify();
    cx.spawn(async (cx) => {
      try { this.error = this.team ? await this.team.open(launch) : await this.create(); } catch (e) { this.error = String(e?.message ?? e); }
      this.busy = false;
      if (!this.error) this.close();
      cx.notify();
    });
  }

  async create() {
    const name = this.name.value().trim();
    if (!name) return "Give the space a name.";
    const o = this.options[this.pick], share = this.shared;
    if (o?.p && !o.p.personal && (!this.account || shared("mm.catalog")?.account !== this.account)) return "Account changed. Reopen New space.";
    const remember = () => {
      localStorage.setItem("last:" + this.account, JSON.stringify(!o?.p ? null : o.p.personal ? { folder: o.p.folder } : { c: o.c.slug, p: o.p.id }));
      localStorage.setItem("shared:" + this.account, share ? "1" : "0");
      return "";
    };
    if (!o?.p) { run("space.new", { name }); return remember(); }
    const branch = slug(this.branch.value().trim()) || "main";
    let folder = norm(o.p.folder);
    const top = await git(folder, ["rev-parse", "--show-toplevel"]);
    // A personal folder does not need git: the space opens right there.
    if (!top.ok && o.p.personal) { run("space.new", { name, folder, argv: ["pi"] }); return remember(); }
    if (!top.ok) return "The project folder is not a git repository.";
    // A checkout already on that branch (the project folder, for main) is used as is.
    const list = await git(top.out, ["worktree", "list", "--porcelain"]);
    const there = list.out.split("\n\n").map((b) => ({ path: /^worktree (.+)$/m.exec(b)?.[1], branch: /^branch refs\/heads\/(.+)$/m.exec(b)?.[1] }))
      .find((w) => w.branch === branch);
    const exists = (await git(top.out, ["show-ref", "--verify", "--quiet", "refs/heads/" + branch])).ok;
    if (there?.path) folder = norm(there.path);
    else if (branch === "main" && !exists) folder = norm(top.out); // repo without main (master, trunk): its folder
    else {
      const path = (await worktreeRoot()) + "/" + top.out.split("/").pop() + "/" + dash(branch);
      const add = exists ? ["worktree", "add", path, branch] : ["worktree", "add", "-b", branch, path, "HEAD"];
      const r = await git(top.out, add);
      if (!r.ok) return r.err || "git worktree add failed.";
      folder = path;
    }
    if (o.p.personal) { run("space.new", { name, folder, argv: ["pi"] }); return remember(); }
    const account = this.account, company = o.c.slug, project = o.p.id;
    const current = () => account && account === shared("mm.catalog")?.account;
    if (!current()) return "Account changed. Reopen New space.";
    const hub = share ? await hubSpace(company, account, { project, name, branch }) : null;
    if (share && !hub) return "Sharing is unavailable. Choose Only me for a local space, or retry.";
    if (!current()) return "Account changed. Reopen New space.";
    const record = { account, folder: pathKey(folder), company, project, shared: !!hub, name, branch, hub };
    return await launch({ name, folder, argv: ["pi"] }, record, current) || remember();
  }

  field(t, label, body) {
    return v_flex().gap(6).child(div().text_size(12.5).text_color(t.muted).child(label)).child(body);
  }

  input(t, key, input, right) {
    const on = this.focus === key;
    return h_flex().h(38).px(12).gap(9).items_center().rounded(8).bg(t.background).border(1).border_color(on ? t.accent : t.input)
      .when(key === "branch", (el) => el.child(svg(ICON("git-branch")).size(13).text_color(t.muted)))
      .child(Input.new(input).flex_1().text_color(t.foreground))
      .when(Boolean(right), (el) => el.child(div().flex_none().text_size(12.5).text_color(t.dim).child(right)));
  }

  orgIcon(t, c) {
    if (c?.slug === PERSONAL.slug) return svg(ICON("folder")).size(15).flex_none().text_color(t.muted);
    const a = shared("mm.catalog")?.avatar?.[c.slug];
    return a ? image(a).size(16).rounded(4).flex_none() : div().size(16).rounded(4).flex_none().bg(t.raised);
  }

  render(cx) {
    if (!checking() && this.account !== shared("mm.catalog")?.account) return div().size_full();
    const t = theme();
    if (this.team) return this.team.render(t, this);
    const o = this.options[this.pick];
    const b = slug(this.branch.value().trim()) || "main";
    const branchHint = b === "main" ? "opens the project folder" : "new worktree";
    const local = !o?.p;
    // "Who sees it": one segmented control; the selected half is lifted.
    const choice = (on, title, sub, value) => v_flex().id("vis-" + value).flex_1().px(10).py(7).gap(1).rounded(7).cursor_pointer()
      .when(on, (el) => el.bg(t.background).border_1().border_color(t.border))
      .when(!on, (el) => el.hover((s) => s.bg(t.hover)))
      .on_click((_e, cx) => { this.shared = value; cx.notify(); })
      .child(div().text_size(13).text_color(on ? t.foreground : t.muted).child(title))
      .child(div().text_size(11.5).text_color(t.muted).child(sub));

    return v_flex().id("mm-new-space").track_focus(this.handle).size_full().px(26).pt(22).pb(20).gap(14)
      .bg(t.popover).text_color(t.foreground).text_size(13.5)
      .child(v_flex().gap(8)
        .child(div().text_size(18).child("New space"))
        .child(div().text_size(13).text_color(t.muted).child("A place to work inside a project.")))
      .child(this.field(t, "Name", this.input(t, "name", this.name)))
      .child(this.field(t, "Project", v_flex().gap(4)
        .child(h_flex().id("mm-proj").h(38).px(12).gap(9).items_center().rounded(8).bg(t.background).border(1)
          .border_color(this.picking ? t.accent : t.input).cursor_pointer()
          .on_click((_e, cx) => { this.picking = !this.picking; cx.notify(); })
          .when(!local, (el) => el.child(this.orgIcon(t, o.c)).child(div().flex_1().truncate().child(o.p.title || o.p.id))
            .child(div().text_size(12.5).text_color(t.muted).child(o.c.name || o.c.slug)))
          .when(local, (el) => el.child(svg(ICON("folder")).size(15).text_color(t.muted)).child(div().flex_1().text_color(t.muted).child("No project (local space)")))
          .child(svg(ICON("chevron-down")).size(12).text_color(t.muted)))
        .when(this.picking, (el) => el.child(v_flex().id("mm-proj-list").max_h(150).overflow_y_scroll().rounded(8).border(1).border_color(t.border).bg(t.background).py(4)
          .children(this.options.map((x, i) => h_flex().id("o-" + i).mx(4).px(8).h(28).gap(9).items_center().rounded(6).cursor_pointer()
            .bg(i === this.pick ? t.selected : t.background).hover((s) => s.bg(t.hover))
            .on_click((_e, cx) => { this.pick = i; this.picking = false; cx.notify(); })
            .when(!x.p, (el) => el.child(svg(ICON("folder")).size(15).text_color(t.muted)).child(div().flex_1().text_color(t.muted).child("No project (local space)")))
            .when(Boolean(x.p), (el) => el.child(this.orgIcon(t, x.c)).child(div().flex_1().truncate().child(x.p.title || x.p.id))
              .child(div().text_size(12).text_color(t.dim).child(x.c.name || x.c.slug)))))
          .child(h_flex().id("o-other").mx(4).px(8).h(28).gap(9).items_center().rounded(6).cursor_pointer().text_color(t.muted)
            .hover((s) => s.bg(t.hover).text_color(t.foreground)).on_click((_e, cx) => this.pickOther(cx))
            .child(svg(ICON("folder-plus")).size(15)).child(div().flex_1().child("Another folder on this computer…")))))))
      .when(!this.picking && !local, (el) => el
        .child(this.field(t, "Branch", this.input(t, "branch", this.branch, branchHint))))
      .when(!this.picking && !local && !o.p.personal, (el) => el
        .child(this.field(t, "Who sees it", h_flex().gap(4).p(3).rounded(9).bg(t.raised)
          .child(choice(this.shared, "Shared", `${o.c.name || o.c.slug} sees who is in it and can join`, true))
          .child(choice(!this.shared, "Only me", "Stays on this computer", false)))))
      .when(Boolean(this.error), (el) => el.child(div().text_size(12.5).text_color(t.blocked).child(this.error)))
      .child(div().flex_1())
      .child(h_flex().gap(8).justify_end()
        .child(div().id("mm-cancel").h(32).px(14).rounded(7).flex().items_center().bg(t.raised).cursor_pointer().hover((s) => s.bg(t.hover))
          .on_click(() => this.close()).child("Cancel"))
        .child(h_flex().id("mm-create").h(32).px(14).gap(8).rounded(7).items_center().bg(t.foreground).text_color(t.background).cursor_pointer()
          .on_click((_e, cx) => this.go(cx))
          .when(this.busy, (el) => el.child(svg(ICON("spinner")).size(12).text_color(t.background).spin(900)))
          .child(this.busy ? "Creating…" : "Create space")));
  }
}
