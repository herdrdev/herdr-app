// Open an existing company space, never POST a second space or use a server
// string as a path, program, or git argument. Terminals belong to this machine.
import { div } from "gpui-kit";
import { h_flex, v_flex } from "gpui-base";
import { exec, home, run, shared, setShared, spaces } from "herdr";
import { binding, pathKey, spaceKey } from "./binding.js";
import { mmApi, mmCall } from "./mm.js";

const changed = "Space or account changed. Reopen Shared.";
const esc = encodeURIComponent;

function selection(t) {
  const team = shared("mm.teamSpaces"), cat = shared("mm.catalog");
  if (!t.account || t.account !== cat?.account || team?.account !== t.account ||
      team.session !== t.session || team.session !== shared("mm.sessionChanged")) return null;
  const c = cat.companies.find(c => c.slug === t.slug && c.user === t.user && c.role !== "guest");
  const s = team.rows.find(s => s.slug === t.slug && s.user === t.user && s.id === t.id && s.project === t.project);
  if (!c || !s || !s.name?.trim() || !s.branch) return null;
  const folder = cat.projects?.[t.slug]?.find(p => p.id === t.project)?.folder;
  return { ...s, company: c.name || c.slug, folder };
}

// A pre-ID binding whose local alias has changed is only a suggestion. Never
// attach by a similar name, a project, or even the same checkout alone.
function existing(t) {
  const local = spaces().filter(sp => !sp.machine && sp.folder), cat = shared("mm.catalog"), records = shared("mm.spaces") ?? {};
  const matches = m => m?.hub?.id === t.id && m.hub.account === t.account && m.company === t.slug && m.project === t.project;
  const bound = local.filter(sp => matches(binding(sp, cat, records, local)));
  if (bound.length > 1) throw Error("More than one local space is linked. Choose it in Spaces.");
  if (bound.length) return { sp: bound[0], confirmed: true };
  const prior = local.filter(sp => !records[spaceKey(t.account, sp.id)] && matches(records[pathKey(sp.folder)] ?? records[sp.folder]));
  if (prior.length > 1) throw Error("This older link has more than one local space. Check Spaces first.");
  return prior.length ? { sp: prior[0], confirmed: false } : null;
}

// Recovery of my own space whose link was lost (a closed or reset profile, an old link by
// folder): one unlinked local space with the same name in the branch's checkout. Only a
// suggestion: the dialog names it and the person confirms before it is linked.
function suggestion(t, s, folder) {
  if (!s.mine || !folder) return null;
  const local = spaces().filter(sp => !sp.machine && sp.folder), cat = shared("mm.catalog"), records = shared("mm.spaces") ?? {};
  const same = local.filter(sp => pathKey(sp.folder) === pathKey(folder) && sp.name.trim() === s.name.trim() &&
    !binding(sp, cat, records, local)?.hub && !records[spaceKey(t.account, sp.id)]?.hub);
  return same.length === 1 ? { sp: same[0], confirmed: false } : null;
}

// Read only. Creating or switching a branch based on another person's input
// is not part of joining. Missing checkout: offer an ordinary local shell.
async function checkout(s) {
  if (!s.folder) return null;
  const r = await exec("git", ["-C", s.folder, "worktree", "list", "--porcelain", "-z"]);
  if (r.code !== 0) return null;
  for (const entry of r.stdout.split("\0\0")) {
    const [path, ...info] = entry.split("\0");
    if (path.startsWith("worktree ") && info.includes("branch refs/heads/" + s.branch) && !info.some(v => v.startsWith("prunable"))) return path.slice(9);
  }
  return null;
}

export class TeamSpace {
  constructor(target) {
    this.target = target;
    this.space = selection(target);
  }

  current() {
    const s = selection(this.target), old = this.space;
    return !this.closed && s && old && s.name === old.name && s.branch === old.branch && s.folder === old.folder && s.joined === old.joined;
  }

  async prepare() {
    if (!this.current()) throw Error(changed);
    this.local = existing(this.target);
    this.folder = this.local?.sp.folder || await checkout(this.space);
    this.local ??= suggestion(this.target, this.space, this.folder);
    this.ready = true;
  }

  async open(launch) {
    const t = this.target, s = this.space;
    const verify = () => {
      if (!this.ready || !this.current()) throw Error(changed);
      const now = existing(t) ?? suggestion(t, s, this.folder);
      if (now?.sp.id !== this.local?.sp.id || now?.sp.name !== this.local?.sp.name || now?.sp.folder !== this.local?.sp.folder) throw Error(changed);
    };
    verify();
    const api = await mmApi();
    if (!api) throw Error("Megamind is offline. Try again.");
    const call = (method, path) => mmCall(api, method, path, undefined, t.account);
    const checkLogin = async () => {
      const status = await call("GET", "/v1/status");
      if (!status?.signed_in || status.account?.id !== t.account) throw Error(changed);
      verify();
    };
    await checkLogin();
    const base = "/v1/companies/" + esc(t.slug), path = base + "/spaces/" + esc(t.id);
    const live = await call("GET", path);
    if (live?.id !== t.id || live.project_id !== t.project || live.name !== s.name || live.branch !== s.branch ||
        live.visibility !== "shared" || !Array.isArray(live.members)) throw Error(changed);
    if (!this.local && this.folder) {
      const project = (await call("GET", base + "/projects")).find(p => p.id === s.project);
      if (pathKey(project?.folder) !== pathKey(s.folder) || await checkout(s) !== this.folder) throw Error(changed);
    }
    if (!live.members.some(m => m.id === t.user)) {
      if (s.joined) throw Error(changed);
      verify();
      const joined = await call("POST", path + "/join");
      if (joined?.id !== t.id) throw Error("Could not confirm membership. Try again.");
    }
    await checkLogin();
    const folder = this.folder || home();
    const record = { account: t.account, company: t.slug, project: s.project, folder: pathKey(folder), name: s.name,
      branch: s.branch, shared: true, hub: { account: t.account, id: t.id }, noCheckout: !this.folder };
    if (this.local) {
      const id = this.local.sp.id;
      if (!this.local.confirmed) setShared("mm.spaces", { ...shared("mm.spaces"), [spaceKey(t.account, id)]: record });
      run("space.select", { id });
    } else {
      return launch({ machine: "", name: s.name.trim(), folder }, record, () => shared("mm.catalog")?.account === t.account && shared("mm.sessionChanged") === t.session);
    }
    setShared("mm.teamChanged", Date.now());
    return "";
  }

  render(t, view) {
    const s = this.space, error = this.current() ? view.error : changed;
    const label = !s?.joined ? "Join & open" : this.local ? "Use existing space" : "Open space";
    const text = (value, color = t.muted) => div().truncate().text_color(color).tooltip(value).child(value);
    const enabled = this.ready && this.current() && !view.busy;
    return v_flex().id("team-preview").size_full().p(20).gap(10).text_size(13).bg(t.popover).text_color(t.foreground)
      .child(div().text_size(17).truncate().child(s?.name || "Shared space"))
      .when(!!s && this.current(), el => el.child(text(`${s.company} / ${s.project} · ${s.branch}`))
        .child(text(s.faces.map(m => m.name).join(", ")))
        .when(this.ready, el => el.child(div().h(1).bg(t.border))
          .child(text(this.local ? `Link to “${this.local.sp.name}” and keep its tabs` : this.folder ? "Open a local terminal in this checkout" : "No checkout. Start in your home folder.", t.foreground))
          .child(text(this.folder || home()))))
      .when(!!error, el => el.child(div().text_color(t.blocked).child(error)))
      .child(div().flex_1())
      .child(h_flex().gap(8).justify_end()
        .child(div().id("mm-cancel").px(12).py(7).bg(t.raised).cursor_pointer().on_click(() => view.close()).child("Cancel"))
        .when(enabled, el => el.child(div().id("open-team-space").px(12).py(7).bg(t.foreground).text_color(t.background)
          .cursor_pointer().on_click((_e, cx) => view.go(cx)).child(label)))
        .when(view.busy, el => el.child(text("Opening…"))));
  }
}
