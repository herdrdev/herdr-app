import { div, svg } from "gpui-kit";
import { v_flex, h_flex } from "gpui-base";
import { macAccess } from "./mac-access.js";
import { mmApi, mmCall } from "./mm.js";

const ICON_CHECK = "mods/workspace-chrome/check.svg";

// Project setup after sign-in. mm scans, clones and registers; this view only chooses.
const KIND = { found: "Register folder", clone: "Clone", manual: "No automatic clone", conflict: "Resolve in mm", registered: "Ready" };
const RANK = Object.keys(KIND);
const STEP = {
  loading: ["Looking for projects", "mm is reading your companies and the folders on this computer."],
  choose: ["Projects on this computer", "We found these in your companies. Check what to set up; no folder is moved."],
  confirm: ["Clone and set up?", "mm clones these into each company's default folder and registers them. No folder is moved."],
  applying: ["Setting up projects", "mm is registering the folders and cloning what you checked."],
  done: ["Projects set up"],
  error: ["Could not continue"],
};

// A plan's rows, by company, what is left to do first. Apply compares rows of two plans.
function rows(plan) {
  return (plan?.companies ?? []).flatMap((c) => {
    const row = (key, title, path, kind) => ({ key, company: c.name || c.slug, title, path, kind });
    return [
      ...(c.matched ?? []).map((m) => row(c.slug + "/" + m.project_id, m.title || m.project_id, m.folder, m.by === "already_mapped" ? "registered" : "found")),
      ...(c.missing ?? []).map((m) => row(c.slug + "/" + m.project_id, m.title || m.project_id, m.target, m.clone_url && m.target ? "clone" : "manual")),
      ...(c.conflicts ?? []).map((x) => row("conflict:" + x.folder, "Conflicting folder", x.folder, "conflict")),
    ];
  }).sort((a, b) => a.company.localeCompare(b.company) || RANK.indexOf(a.kind) - RANK.indexOf(b.kind));
}

export class ProjectSetup {
  constructor(account) {
    this.account = account;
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
        this.error = String(e?.message ?? e);
        this.step = "error";
      }
      cx.notify();
    });
  }

  load(cx) {
    this.run(cx, "loading", async (mm) => {
      await mm("GET", "/v1/companies"); // refreshes the account's companies before the scan
      this.items = rows(await mm("GET", "/v1/onboard/plan?dry_run=true"));
      this.pick = new Set(this.items.filter((i) => i.kind === "found").map((i) => i.key));
      return "choose";
    });
  }

  // Only a non-dry plan can be applied, and only if it still says what was confirmed. Layout moves are never sent.
  apply(cx) {
    this.run(cx, "applying", async (mm) => {
      const want = this.selected();
      const plan = await mm("GET", "/v1/onboard/plan");
      const fresh = new Map(rows(plan).map((i) => [i.key, i]));
      if (want.some((i) => fresh.get(i.key)?.kind !== i.kind || fresh.get(i.key)?.path !== i.path)) throw Error("The projects changed. Refresh the search.");
      const keys = (kind) => want.filter((i) => i.kind === kind).map((i) => i.key);
      const r = await mm("POST", "/v1/onboard/apply", { plan_id: plan.plan_id, accept: keys("found"), clone: keys("clone") });
      this.summary = `${r?.applied?.length ?? 0} registered, ${r?.failed?.length ?? 0} failed.`;
      return "done";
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
        .when(!ready, (el) => el.bg(t.raised)).text_color(item.kind === "clone" ? t.accent : t.muted).child(KIND[item.kind]));
  }

  render(t, owner) {
    const step = this.step;
    const chosen = this.selected();
    const list = step === "confirm" ? chosen : ["choose", "done"].includes(step) ? this.items : [];
    const [title, hint = step === "done" ? this.summary : this.error] = STEP[step];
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
      error: [["setup-close", "Close", false, close], ["setup-retry", "Refresh search", true, (_e, cx) => this.load(cx)]],
      done: [["setup-done", "Done", true, close]],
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
        .when(step === "choose" && !list.length, (el) => el.child(owner.para(t, "No projects found in this account's companies.")))
        .children(list.flatMap((i, n) => [...(list[n - 1]?.company !== i.company ? [header(i.company)] : []), this.row(t, i, step === "choose")])))
      .child(h_flex().gap(8).pt(12).items_center().border_t_1().border_color(t.border)
        .child(div().flex_1().text_size(12.5).text_color(t.muted).child(step === "choose" ? summary : ""))
        .children(buttons.filter(Boolean).map((b) => owner.button(t, ...b))));
  }
}
