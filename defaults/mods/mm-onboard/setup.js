import { div, svg } from "gpui-kit";
import { v_flex, h_flex } from "gpui-base";
import { macAccess } from "./mac-access.js";
import { mmApi, mmCall } from "./mm.js";
import { scrub } from "./entry.js";

const ICON_CHECK = "mods/workspace-chrome/check.svg";

// Project setup after sign-in. mm scans, clones and registers; this view only chooses.
const KIND = { found: "Register folder", clone: "Clone", manual: "No automatic clone", conflict: "Resolve in mm", registered: "Ready", failed: "Failed" };
const RANK = Object.keys(KIND);
const STEP = {
  loading: ["Looking for projects", "mm is reading your companies and the folders on this computer."],
  choose: ["Projects on this computer", "We found these in your companies. Check what to set up; no folder is moved."],
  confirm: ["Clone and set up?", "mm clones these into each company's default folder and registers them. No folder is moved."],
  applying: ["Setting up projects", "mm is registering the folders and cloning what you checked."],
  done: ["Projects set up"],
  partial: ["Some projects weren't set up"],
  none: ["Projects weren't set up"],
  error: ["Could not continue"],
};

// A plan's rows, by company, what is left to do first. Apply compares rows of two plans. Only
// connected teams (when known): a team still joining has nothing to set up yet.
function rows(plan, teams) {
  const usable = teams?.length ? new Set(teams.filter((t) => t.usable).map((t) => t.slug)) : null;
  return (plan?.companies ?? []).filter((c) => !usable || usable.has(c.slug)).flatMap((c) => {
    const row = (key, title, path, kind) => ({ key, company: c.name || c.slug, title, path, kind });
    return [
      ...(c.matched ?? []).map((m) => row(c.slug + "/" + m.project_id, m.title || m.project_id, m.folder, m.by === "already_mapped" ? "registered" : "found")),
      ...(c.missing ?? []).map((m) => row(c.slug + "/" + m.project_id, m.title || m.project_id, m.target, m.clone_url && m.target ? "clone" : "manual")),
      ...(c.conflicts ?? []).map((x) => row("conflict:" + x.folder, "Conflicting folder", x.folder, "conflict")),
    ];
  }).sort((a, b) => a.company.localeCompare(b.company) || RANK.indexOf(a.kind) - RANK.indexOf(b.kind));
}

export class ProjectSetup {
  constructor(account, teams = []) {
    this.account = account;
    this.teams = teams;
    this.items = [];
    this.pick = new Set();
  }

  run(cx, step, work) {
    this.step = step;
    cx.spawn(async (cx) => {
      try {
        const api = await mmApi();
        if (!api) throw Error("mm is not running.");
        this.step = await work((method, path, body) => mmCall(api, method, path, body, this.account));
      } catch (e) {
        // A team that is still joining can keep mm from reading every catalog: say so, not a bare error.
        const waiting = this.teams.some((t) => !t.usable);
        this.error = waiting ? "Projects can be listed once all your teams are connected. Go back to see each team's state." : String(e?.message ?? e);
        this.step = "error";
      }
      cx.notify();
    });
  }

  load(cx) {
    this.run(cx, "loading", async (mm) => {
      // The owner already asked mm to sync the teams; the plan reads their catalogs.
      const plan = await mm("GET", "/v1/onboard/plan?dry_run=true");
      this.items = rows(plan, this.teams);
      this.partial = Boolean(plan?.partial);
      this.pick = new Set(this.items.filter((i) => i.kind === "found").map((i) => i.key));
      return "choose";
    });
  }

  // Only a non-dry plan can be applied, and only if it still says what was confirmed. Layout moves are never sent.
  apply(cx) {
    this.run(cx, "applying", async (mm) => {
      const want = this.selected();
      const plan = await mm("GET", "/v1/onboard/plan");
      const fresh = new Map(rows(plan, this.teams).map((i) => [i.key, i]));
      if (want.some((i) => fresh.get(i.key)?.kind !== i.kind || fresh.get(i.key)?.path !== i.path)) throw Error("The projects changed. Refresh the search.");
      const keys = (kind) => want.filter((i) => i.kind === kind).map((i) => i.key);
      const r = await mm("POST", "/v1/onboard/apply", { plan_id: plan.plan_id, accept: keys("found"), clone: keys("clone") });
      // Only what mm reports as applied counts as ready; the rest of the selection says why it isn't.
      const applied = new Set(r?.applied ?? []), failed = new Map((r?.failed ?? []).map((f) => [f.project_id, scrub(f.error)]));
      this.results = want.map((i) => applied.has(i.key) && !failed.has(i.key) ? { ...i, kind: "registered" }
        : { ...i, kind: "failed", path: failed.get(i.key) || "mm did not confirm this project." });
      const ok = this.results.filter((i) => i.kind === "registered").length;
      this.summary = ok === want.length ? `${ok} project${ok === 1 ? "" : "s"} ready.` : `${ok} of ${want.length} ready. The others are listed with the reason.`;
      return ok === want.length ? "done" : ok ? "partial" : "none";
    });
  }

  selected() { return this.items.filter((i) => this.pick.has(i.key)); }

  row(t, item, choosing) {
    const can = choosing && (item.kind === "found" || item.kind === "clone");
    const on = this.pick.has(item.key);
    const ready = item.kind === "registered";
    return h_flex().id("p-" + item.key).gap(10).px(8).mx(-8).py(7).rounded(7).items_center()
      .when(can, (el) => el.cursor_pointer().hover((s) => s.bg(t.hover)).on_click((_e, cx) => { on ? this.pick.delete(item.key) : this.pick.add(item.key); cx.notify(); }))
      .child(div().size(16).flex_none().rounded(4).flex().items_center().justify_center()
        .when(can, (el) => el.border_1().border_color(on ? t.solid : t.input).when(on, (b) => b.bg(t.solid)))
        .when(can && on, (el) => el.child(svg(ICON_CHECK).size(11).text_color(t.solid_foreground)))
        .when(ready, (el) => el.child(svg(ICON_CHECK).size(12).text_color(t.done))))
      .child(v_flex().flex_1().min_w(0)
        .child(div().truncate().text_size(13).text_color(ready ? t.muted : t.foreground).child(item.title))
        .when(Boolean(item.path) && !ready, (el) => el.child(div().truncate().text_size(11.5).text_color(t.dim).child(item.path))))
      .child(div().flex_none().text_size(11.5).px(ready ? 0 : 7).py(2).rounded(5)
        .when(!ready, (el) => el.bg(t.raised)).text_color(item.kind === "clone" ? t.accent : item.kind === "failed" ? t.blocked : t.muted).child(KIND[item.kind]));
  }

  render(t, owner) {
    const step = this.step;
    const chosen = this.selected();
    const finished = ["done", "partial", "none"].includes(step);
    const list = step === "confirm" ? chosen : step === "choose" ? this.items : finished ? this.results ?? [] : [];
    const [title, about] = STEP[step];
    const hint = finished ? this.summary : step === "error" ? this.error : step === "choose" && this.partial ? about + " Some folders couldn't be checked." : about;
    const go = (to) => (_e, cx) => { this.step = to; cx.notify(); };
    const close = () => owner.close("signed_in");
    const clones = chosen.filter((i) => i.kind === "clone").length;
    const registers = chosen.length - clones;
    const summary = [registers && `${registers} folder${registers > 1 ? "s" : ""} to register`, clones && `${clones} to clone`].filter(Boolean).join(", ");
    const setUp = `Set up ${chosen.length} project${chosen.length > 1 ? "s" : ""}`;
    const buttons = {
      // Cloning writes new folders, so it gets a second look; registering alone goes straight through.
      choose: [["setup-later", "Not now", false, close], chosen.length && ["setup-go", setUp, true, clones ? go("confirm") : (_e, cx) => this.apply(cx)]],
      confirm: [["setup-back", "Back", false, go("choose")], ["setup-apply", "Clone and set up", true, (_e, cx) => this.apply(cx)]],
      error: [["setup-back", "Back", false, (_e, cx) => owner.backFromSetup(cx)], ["setup-retry", "Refresh search", true, (_e, cx) => this.load(cx)]],
      done: [["setup-done", "Done", true, close]],
      partial: [["setup-retry", "Search again", false, (_e, cx) => this.load(cx)], ["setup-done", "Done", true, close]],
      none: [["setup-retry", "Search again", false, (_e, cx) => this.load(cx)], ["setup-done", "Close", true, close]],
    }[step] ?? [];
    const header = (name) => {
      const of = list.filter((i) => i.company === name);
      const todo = of.filter((i) => i.kind === "found" || i.kind === "clone").length;
      const ready = of.filter((i) => i.kind === "registered").length;
      return h_flex().pt(12).pb(4).text_size(11.5).font_semibold().text_color(t.muted).child(div().flex_1().child(name))
        .when(step === "choose", (el) => el.child(div().font_normal().text_color(t.dim)
          .child([todo && `${todo} to set up`, ready && `${ready} ready`].filter(Boolean).join(" · "))));
    };
    return v_flex().id("root").size_full().bg(t.popover).px(24).pt(22).pb(18).gap(6)
      .child(div().text_size(17).font_semibold().text_color(t.foreground).child(title))
      .child(owner.para(t, hint ?? ""))
      .when(step !== "confirm" && step !== "applying", (el) => macAccess(el, owner, t))
      .child(v_flex().id("projects").flex_1().min_h(0).mt(4).overflow_y_scrollbar()
        .when(step === "choose" && !list.length, (el) => el.child(owner.para(t, "No projects found in your connected teams.")))
        .children(list.flatMap((i, n) => [...(list[n - 1]?.company !== i.company ? [header(i.company)] : []), this.row(t, i, step === "choose")])))
      .child(h_flex().gap(8).pt(12).items_center().border_t_1().border_color(t.border)
        .child(div().flex_1().text_size(12.5).text_color(t.muted).child(step === "choose" ? summary : ""))
        .children(buttons.filter(Boolean).map((b) => owner.button(t, ...b))));
  }
}
