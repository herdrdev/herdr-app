// bond-board: «Nuevo hub» (the title bar's menu → Hubs). A dialog of this mod (it has the
// API client and the repo search), in three blocks and a summary:
//   1. Repo del hub: one search; «+ Crear «nombre» nuevo en <dueño ▾>» is its first option (the
//      owner is a search too: you, your GitHub organizations, the Azure projects), or an
//      existing empty repo (checked at once). The hub's name is the repo's (editable).
//   2. Flujo de ramas: main, or gitflow (develop) — it drives each repo's preselected base.
//   3. Repos: the same search as «Nuevo ticket»; each row has its base combo and a ⚠ when
//      something is worth a look.
//   «Qué va a pasar»: every consequence in plain sentences (model.hubPlan); what blocks the
//   creation is said there and keeps «Crear hub» off; «(no abrir PR)» lives there too.
// The orchestrator does the rest in a throwaway container (hub-create.ts); the dialog follows
// the job as a list of steps and ends with the PRs it opened.
//
// These are methods of BondBoard (main.js mixes them in), so `this` is the view.
import { div } from "gpui-kit";
import { v_flex, h_flex, InputState, Input } from "gpui-base";
import { theme, props, closeOverlay, shared, setShared, t as tr } from "herdr";
import { api } from "./api.js";
import { UI, markColor } from "./brand.js";
import { HUB_NAME_RE, catalogCreateBody, catalogPlan, hubCreateBody, hubJobSteps, hubJobView, hubNameFromRepo, hubPlan, isHubRepoUrl, ownerOptions, pickRepoBase } from "./model.js";

const slug = (s) => String(s).replace(/[^A-Za-z0-9_.-]/g, "_");
const LAST_OWNER_KEY = "bond.hub.owner";
const hostOfUrl = (url) => (String(url).includes("dev.azure.com") ? "azure" : "github");

export const hubNewMethods = {
  /** `kind`: "hub" (menu Hubs) or "catalog" (menu Catálogos: only the repo block, then bond catalog create). */
  initHubNew(cx, kind = "hub") {
    this.hub = {
      kind,
      targets: null,
      pick: null, // { kind: "create", owner, ownerCheck, private } | { kind: "existing", url, label, host, empty, error }
      ownerOpen: false,
      nameEdit: false,
      nameTouched: false,
      autoName: "",
      hubBase: "main",
      align: true,
      repos: [],
      hubSuggest: [],
      hubSuggestFor: null,
      suggest: [],
      suggestFor: null,
      job: null,
      sending: false,
      error: null,
    };
    this.hubFields = {
      hubQuery: InputState.new({ placeholder: tr("bond-board.hub.query.placeholder") }),
      name: InputState.new({ placeholder: tr("bond-board.hub.name.placeholder") }),
      ownerQuery: InputState.new({ placeholder: tr("bond-board.hub.owner.placeholder") }),
      query: InputState.new({ placeholder: tr("bond-board.create.repo_query.placeholder") }),
    };
    this.hubFields.hubQuery.on("change", (_e, cx) => this.hubSearchSoon(cx, "hub"));
    this.hubFields.query.on("change", (_e, cx) => this.hubSearchSoon(cx, "repos"));
    this.hubFields.ownerQuery.on("change", (_e, cx) => cx.notify());
    // Edited by the person = differs from the last name it got from the repo.
    this.hubFields.name.on("change", (_e, cx) => { this.hub.nameTouched = String(this.hubFields.name.value() ?? "") !== this.hub.autoName; cx.notify(); });
    cx.spawn(async (cx) => {
      try {
        this.hub.targets = await api("/hubs/targets");
      } catch (e) {
        this.hub.targets = { github: null, azure: null, errors: { api: String(e?.message ?? e) } };
      }
      cx.notify();
    });
    this.hubSearch(cx, "hub", "");
    this.hubSearch(cx, "repos", "");
  },

  /** Repo search (favorites, recent, Azure, GitHub) for the hub's repo or for its repos. */
  hubSearch(cx, which, q) {
    const h = this.hub;
    if (which === "hub") h.hubSuggestFor = q;
    else h.suggestFor = q;
    cx.spawn(async (cx) => {
      let repos = [];
      try {
        const res = await api(`/repos/suggest?q=${encodeURIComponent(q)}`);
        repos = Array.isArray(res?.repos) ? res.repos : [];
      } catch {}
      if (which === "hub" && h.hubSuggestFor === q) h.hubSuggest = repos;
      if (which === "repos" && h.suggestFor === q) h.suggest = repos;
      cx.notify();
    });
  },

  hubSearchSoon(cx, which) {
    const state = which === "hub" ? this.hubFields.hubQuery : this.hubFields.query;
    const asked = String(state.value() ?? "").trim();
    // A pasted URL for the hub's repo is the pick at once (and is checked for emptiness).
    if (which === "hub" && isHubRepoUrl(asked)) {
      this.hubPickExisting(cx, { url: asked, label: asked });
      return;
    }
    cx.notify();
    if (asked === (which === "hub" ? this.hub.hubSuggestFor : this.hub.suggestFor)) return;
    cx.spawn(async (cx) => {
      await cx.sleep(350);
      if (String(state.value() ?? "").trim() !== asked) return;
      this.hubSearch(cx, which, asked);
    });
  },

  /** The hub's name follows its repo until the person edits it. */
  hubSetName(name) {
    if (this.hub.nameTouched) return;
    this.hub.autoName = name;
    this.hubFields.name.set_value(name);
  },

  /** «+ Crear «nombre» nuevo»: the owner is the last one used, else the person's user. */
  hubPickCreate(cx, name) {
    const options = ownerOptions(this.hub.targets);
    const last = shared(LAST_OWNER_KEY);
    const owner = options.find((o) => o.key === last) ?? options[0] ?? null;
    this.hub.pick = { kind: "create", owner, ownerCheck: null, private: true };
    this.hub.ownerOpen = !owner;
    this.hubSetName(name);
    cx.notify();
  },

  hubPickOwner(cx, o) {
    const pick = this.hub.pick;
    if (!pick || pick.kind !== "create") return;
    pick.owner = o;
    pick.ownerCheck = null;
    this.hub.ownerOpen = false;
    this.hubFields.ownerQuery.set_value("");
    if (o.kind === "typed") {
      // An organization typed by hand: does it exist, and is the person in it?
      pick.ownerCheck = { state: "checking" };
      cx.spawn(async (cx) => {
        try {
          const res = await api(`/hubs/owner?name=${encodeURIComponent(o.owner)}`);
          pick.ownerCheck = res?.ok ? { state: "ok", note: res.note ?? null } : { state: "bad", error: res?.error ?? tr("bond-board.hub.owner.check_failed") };
        } catch (e) {
          pick.ownerCheck = { state: "bad", error: String(e?.message ?? e) };
        }
        cx.notify();
      });
    }
    cx.notify();
  },

  /** An existing repo for the hub: it must be empty (checked at once). */
  hubPickExisting(cx, r) {
    const sel = { kind: "existing", url: r.url, label: r.label ?? r.url, host: r.host ?? hostOfUrl(r.url), empty: undefined, error: null };
    this.hub.pick = sel;
    this.hubSetName(hubNameFromRepo(sel.label) || hubNameFromRepo(sel.url));
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        const res = await api(`/hubs/empty?url=${encodeURIComponent(sel.url)}`);
        sel.empty = res?.empty ?? null;
        sel.error = res?.error ?? null;
      } catch (e) {
        sel.empty = null;
        sel.error = String(e?.message ?? e);
      }
      cx.notify();
    });
  },

  hubAddRepo(cx, r) {
    if (this.hub.repos.some((x) => x.url.toLowerCase() === r.url.toLowerCase())) return;
    const row = {
      url: r.url,
      label: r.label ?? r.url,
      host: r.host ?? hostOfUrl(r.url),
      base: r.base || "main",
      branches: null, // loading
      defaultBranch: r.base || null,
      noDevelop: false,
      baseTouched: false,
      open: false,
      branchError: null,
      otherHubs: [], // the person's other hubs with this repo, and the base they give it
      description: InputState.new({ placeholder: tr("bond-board.hub.repo_description.placeholder") }),
    };
    this.hub.repos = [...this.hub.repos, row];
    this.hubFields.query.set_value("");
    // Its real branches, for the combo, and the base preselected from them.
    cx.spawn(async (cx) => {
      try {
        const info = await api(`/repos/branches?url=${encodeURIComponent(row.url)}`);
        row.branches = Array.isArray(info?.branches) ? info.branches : [];
        row.defaultBranch = info?.default_branch ?? row.defaultBranch;
        row.branchError = info?.error ?? null;
      } catch (e) {
        row.branches = [];
        row.branchError = String(e?.message ?? e);
      }
      this.hubPickBases();
      cx.notify();
    });
    cx.spawn(async (cx) => {
      try {
        const res = await api(`/repos/hubs?url=${encodeURIComponent(row.url)}`);
        row.otherHubs = Array.isArray(res?.hubs) ? res.hubs : [];
      } catch {
        row.otherHubs = [];
      }
      cx.notify();
    });
  },

  /** The preselected base of every repo the person has not set (on add, and when the flow changes). */
  hubPickBases() {
    for (const r of this.hub.repos) {
      if (r.branches === null) continue;
      const pick = pickRepoBase({ branches: r.branches, default_branch: r.defaultBranch }, this.hub.hubBase);
      r.noDevelop = pick.noDevelop;
      if (!r.baseTouched) r.base = pick.base;
    }
  },

  /** What the summary needs (model.hubPlan). */
  hubPlanState() {
    const h = this.hub;
    return { pick: h.pick, name: this.hubFields.name.value(), hubBase: h.hubBase, align: h.align, repos: h.repos };
  },

  hubPlan() {
    return this.hub.kind === "catalog" ? catalogPlan(this.hubPlanState()) : hubPlan(this.hubPlanState());
  },

  hubSubmit(cx) {
    const h = this.hub;
    const plan = this.hubPlan();
    if (plan.blockers.length > 0 || !h.pick) return;
    const pick = h.pick;
    const name = String(this.hubFields.name.value() ?? "").trim();
    const { body, errors } = (h.kind === "catalog" ? catalogCreateBody : hubCreateBody)({
      name,
      base: h.hubBase,
      align: h.align,
      source: pick.kind === "create" ? "create" : "existing",
      host: pick.owner?.host,
      owner: pick.owner?.owner,
      project: pick.owner?.project,
      private: pick.private !== false,
      repoName: name,
      url: pick.url,
      repos: h.repos.map((r) => ({ url: r.url, base: r.base, description: r.description.value() })),
    });
    if (!body) {
      h.error = Object.values(errors ?? {}).join(" · ");
      cx.notify();
      return;
    }
    if (pick.kind === "create" && pick.owner) setShared(LAST_OWNER_KEY, pick.owner.key);
    h.sending = true;
    h.error = null;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        h.job = await api(h.kind === "catalog" ? "/catalogs" : "/hubs", { method: "POST", body });
        h.sending = false;
        cx.notify();
        while (h.job && h.job.state === "running") {
          await cx.sleep(1000);
          h.job = await api(`/hubs/jobs/${h.job.id}`);
          cx.notify();
        }
      } catch (e) {
        h.sending = false;
        h.error = String(e?.message ?? e);
      }
      cx.notify();
    });
  },

  renderHubNew() {
    const t = theme();
    const p = props() ?? {};
    const h = this.hub;
    const f = this.hubFields;
    const job = hubJobView(h.job);
    const steps = hubJobSteps(h.job);
    const busy = h.sending || Boolean(job?.running);
    const locked = busy || Boolean(job?.done);
    const catalog = h.kind === "catalog";
    const plan = this.hubPlan();
    const close = () => closeOverlay(p.overlay);
    const hint = (text) => div().text_size(UI.text.tiny).text_color(t.dim).child(text);
    const input = (state, w) => {
      const el = Input.new(state).h(28).px(8).rounded(UI.radius).border_1().border_color(t.input).bg(t.background).text_size(12.5);
      return w ? div().w(w).child(el) : div().flex_1().min_w(0).child(el);
    };
    const seg = (id, text, on, action) => h_flex().id(id).flex_1().h(26).items_center().justify_center().rounded(UI.radius)
      .text_size(UI.text.small).font_semibold().cursor_pointer()
      .bg(on ? t.selected : t.raised).text_color(on ? t.foreground : t.dim).border_1().border_color(on ? t.accent : t.raised)
      .hover((st) => st.text_color(t.foreground)).on_click((_e, cx) => { action(); cx.notify(); }).child(text);
    const link = (id, text, action) => div().id(id).text_size(UI.text.small).text_color(t.accent).cursor_pointer()
      .hover((st) => st.opacity(0.8)).on_click((_e, cx) => { cx.stop_propagation(); action(cx); cx.notify(); }).child(text);
    const block = (n, title, children) => v_flex().id(`hub-block-${n}`).gap(6)
      .child(h_flex().gap(8).items_center()
        .child(div().w(20).h(20).rounded(10).flex().items_center().justify_center().bg(t.raised).text_size(UI.text.tiny).font_semibold().text_color(t.muted).child(String(n)))
        .child(div().text_size(12.5).font_semibold().text_color(t.foreground).child(title)))
      .child(v_flex().gap(6).pl(28).children(children));
    const repoRowLook = (id, r, right, action) => h_flex().id(id).h(28).px(8).gap(10).items_center().rounded(UI.radius).cursor_pointer().min_w(0)
      .hover((st) => st.bg(t.hover)).on_click((_e, cx) => action(cx))
      .child(div().w(14).flex_none().text_size(12).text_color(r.favorite ? markColor(t, "star") : t.dim).child(r.favorite ? "★" : r.recent ? "↺" : "·"))
      .child(this.hostBadge(r.host ?? hostOfUrl(r.url)))
      .child(div().flex_1().min_w(0).truncate().text_size(12.5).child(String(r.label ?? r.url)))
      .when(Boolean(right), (el) => el.child(div().flex_none().text_size(UI.text.small).text_color(t.dim).child(right)));

    // ---- 1. Repo del hub -----------------------------------------------------------------
    const one = [];
    const pick = h.pick;
    if (!pick) {
      const q = String(f.hubQuery.value() ?? "").trim();
      const ql = q.toLowerCase();
      const found = (h.hubSuggest ?? []).filter((r) => !ql || `${r.label} ${r.url}`.toLowerCase().includes(ql)).slice(0, 6);
      const canCreate = Boolean(h.targets?.github || h.targets?.azure);
      one.push(input(f.hubQuery));
      const createRow = HUB_NAME_RE.test(q)
        ? h_flex().id("hub-create-new").h(30).px(8).gap(10).items_center().rounded(UI.radius).cursor_pointer()
          .bg(t.surface).border_1().border_color(t.border).hover((st) => st.bg(t.hover))
          .on_click((_e, cx) => this.hubPickCreate(cx, q))
          .child(div().w(14).flex_none().text_size(13).text_color(t.accent).child("+"))
          .child(div().flex_1().text_size(12.5).text_color(t.foreground).child(tr("bond-board.hub.create_new", { name: q })))
          .child(div().flex_none().text_size(UI.text.tiny).text_color(t.dim).child(tr("bond-board.hub.create_new.note")))
        : h_flex().id("hub-create-new").h(30).px(8).gap(10).items_center().rounded(UI.radius).bg(t.surface).border_1().border_color(t.border).opacity(0.7)
          .child(div().w(14).flex_none().text_size(13).text_color(t.dim).child("+"))
          .child(div().flex_1().text_size(12.5).text_color(t.dim).child(q ? tr("bond-board.hub.create_new.bad_name") : tr("bond-board.hub.create_new.type_name")));
      if (canCreate) one.push(createRow);
      one.push(v_flex().gap(1).children(found.map((r) => repoRowLook(`hub-ex-${slug(r.url)}`, r, "", (cx) => this.hubPickExisting(cx, r)))));
      if (!canCreate && h.targets) one.push(hint(tr("bond-board.hub.create_needs_credentials")));
    } else if (pick.kind === "create") {
      const o = pick.owner;
      const ownerLabel = !o ? `${tr("bond-board.hub.owner.choose")} ▾` : `${o.host === "azure" ? "Azure · " : ""}${o.label} ▾`;
      one.push(h_flex().gap(8).items_center().flex_wrap()
        .child(div().text_size(UI.text.small).text_color(t.dim).child(tr("bond-board.hub.new_repo_in")))
        .child(h_flex().id("hub-owner").h(26).px(8).gap(6).items_center().rounded(UI.radius).cursor_pointer()
          .border_1().border_color(h.ownerOpen ? t.accent : t.input).bg(t.background).hover((st) => st.bg(t.hover))
          .text_size(12.5).on_click((_e, cx) => { h.ownerOpen = !h.ownerOpen; cx.notify(); })
          .child(ownerLabel))
        .child(div().text_size(12.5).text_color(t.dim).child("/"))
        .child(div().text_size(12.5).font_semibold().text_color(t.foreground).child(String(f.name.value() ?? "") || "…"))
        .when(o?.host !== "azure", (el) => el.child(h_flex().id("hub-private").h(24).px(8).items_center().rounded(UI.radius).cursor_pointer()
          .border_1().border_color(t.input).bg(t.surface).text_size(UI.text.small).text_color(t.muted).hover((st) => st.bg(t.hover))
          .on_click((_e, cx) => { pick.private = pick.private === false; cx.notify(); })
          .child(pick.private === false ? `🌐 ${tr("bond-board.hub.public")}` : `🔒 ${tr("bond-board.hub.private")}`)))
        .child(div().flex_1())
        .child(link("hub-pick-change", tr("bond-board.create.change"), () => { h.pick = null; h.ownerOpen = false; })));
      if (h.ownerOpen) {
        const options = ownerOptions(h.targets, f.ownerQuery.value());
        const group = (host) => options.filter((x) => x.host === host);
        const optRow = (x) => h_flex().id(`hub-owner-${slug(x.key)}`).h(26).px(8).gap(8).items_center().rounded(UI.radius).cursor_pointer()
          .bg(o?.key === x.key ? t.selected : t.background).hover((st) => st.bg(t.hover))
          .on_click((_e, cx) => this.hubPickOwner(cx, x))
          .child(div().w(16).flex_none().text_size(12).child(x.kind === "user" ? "👤" : x.kind === "project" ? "📁" : "🏢"))
          .child(div().flex_1().text_size(12.5).text_color(t.foreground).child(x.kind === "typed" ? tr("bond-board.hub.owner.use_org", { name: x.label }) : x.kind === "user" ? tr("bond-board.hub.owner.you", { name: x.label }) : x.label))
          .when(o?.key === x.key, (el) => el.child(div().text_size(UI.text.small).text_color(t.accent).child("✓")));
        const az = group("azure");
        one.push(v_flex().gap(2).p(6).rounded(UI.radius).border_1().border_color(t.border).bg(t.surface)
          .child(input(f.ownerQuery))
          .when(group("github").length > 0, (el) => el.child(hint("GitHub")).children(group("github").map(optRow)))
          .when(az.length > 0, (el) => el.child(hint(`Azure DevOps · ${String(h.targets?.azure?.org_url ?? "").replace("https://dev.azure.com/", "")}`)).children(az.map(optRow)))
          .when(options.length === 0, (el) => el.child(hint(tr("bond-board.hub.owner.no_match"))))
          .when(!h.targets?.github, (el) => el.child(hint(tr("bond-board.hub.owner.no_github")))));
      }
      if (o?.kind === "typed" && pick.ownerCheck?.state === "checking") one.push(hint(tr("bond-board.hub.owner.checking", { name: o.owner })));
    } else {
      const status = pick.empty === undefined ? [tr("bond-board.hub.empty.checking"), t.dim]
        : pick.empty === true ? [`${tr("bond-board.hub.empty.yes")} ✓`, t.accent]
        : pick.empty === false ? [tr("bond-board.hub.empty.no"), t.blocked]
        : [tr("bond-board.hub.empty.unknown"), t.dim];
      one.push(h_flex().gap(8).items_center()
        .child(h_flex().flex_1().min_w(0).h(30).px(8).gap(10).items_center().rounded(UI.radius).border_1().border_color(t.accent).bg(t.selected)
          .child(this.hostBadge(pick.host))
          .child(div().flex_1().min_w(0).truncate().text_size(12.5).child(pick.label))
          .child(div().flex_none().text_size(UI.text.small).text_color(status[1]).child(status[0])))
        .child(link("hub-pick-change", tr("bond-board.create.change"), () => { h.pick = null; f.hubQuery.set_value(""); })));
    }
    const nameLabel = catalog ? tr("bond-board.hub.name.catalog") : tr("bond-board.hub.name.hub");
    if (pick) {
      one.push(h.nameEdit
        ? h_flex().gap(8).items_center().child(div().text_size(UI.text.small).text_color(t.dim).child(nameLabel)).child(input(f.name, 260))
          .child(link("hub-name-ok", tr("bond-board.hub.name.done"), () => { h.nameEdit = false; }))
        : h_flex().gap(8).items_center()
          .child(div().text_size(UI.text.small).text_color(t.dim).child(nameLabel))
          .child(div().text_size(12.5).font_semibold().text_color(t.foreground).child(String(f.name.value() ?? "") || "—"))
          .child(link("hub-name-edit", `✎ ${tr("bond-board.hub.name.edit")}`, () => { h.nameEdit = true; })));
    }

    // ---- 2. Flujo de ramas ---------------------------------------------------------------
    const two = [
      h_flex().id("hub-base").w(360).p(2).gap(2).rounded(UI.radius).bg(t.raised).border_1().border_color(t.border)
        .child(seg("hub-base-main", "trunk based: main", h.hubBase === "main", () => { h.hubBase = "main"; this.hubPickBases(); }))
        .child(seg("hub-base-develop", "gitflow: develop", h.hubBase === "develop", () => { h.hubBase = "develop"; this.hubPickBases(); })),
      hint(tr("bond-board.hub.base.note")),
    ];

    // ---- 3. Repos ------------------------------------------------------------------------
    const q = String(f.query.value() ?? "").trim();
    const ql = q.toLowerCase();
    const picked = new Set(h.repos.map((r) => r.url.toLowerCase()));
    const suggestions = (h.suggest ?? []).filter((r) => !picked.has(r.url.toLowerCase()))
      .filter((r) => !ql || `${r.label} ${r.url}`.toLowerCase().includes(ql)).slice(0, 5);
    const pasted = isHubRepoUrl(q) && !picked.has(ql) && !suggestions.some((r) => r.url.toLowerCase() === ql);
    const rowIssues = (r) => [
      ...(r.branchError ? [tr("bond-board.hub.repo.branch_error", { error: r.branchError })] : []),
      ...(r.noDevelop && r.base !== "develop" ? [tr("bond-board.hub.repo.no_develop")] : []),
      ...(r.otherHubs ?? []).filter((o) => r.branches !== null && o.base !== r.base).map((o) => tr("bond-board.hub.repo.other_hub", { hub: o.hub, base: o.base })),
    ];
    const baseCombo = (r) => h_flex().id(`hub-base-${slug(r.url)}`).flex_none().h(24).px(8).gap(6).items_center().rounded(UI.radius)
      .border_1().border_color(r.open ? t.accent : t.input).bg(t.background).cursor_pointer().hover((st) => st.bg(t.hover))
      .text_size(UI.text.small).font_family("JetBrains Mono")
      .on_click((_e, cx) => { r.open = !r.open; cx.notify(); })
      .child(div().text_color(t.dim).child("base"))
      .child(div().text_color(t.foreground).child(r.branches === null ? "…" : r.base))
      .child(div().text_color(t.dim).child(r.open ? "▴" : "▾"));
    const branchList = (r) => h_flex().flex_wrap().gap(4)
      .children((r.branches ?? []).slice(0, 40).map((b) => h_flex().id(`hub-br-${slug(r.url)}-${slug(b)}`).h(22).px(8).items_center().rounded(UI.radius)
        .border_1().border_color(b === r.base ? t.accent : t.input).bg(b === r.base ? t.selected : t.surface)
        .text_size(UI.text.tiny).font_family("JetBrains Mono").text_color(b === r.base ? t.foreground : t.muted).cursor_pointer().hover((st) => st.bg(t.hover))
        .on_click((_e, cx) => { r.base = b; r.baseTouched = true; r.open = false; cx.notify(); })
        .child(b === r.defaultBranch ? tr("bond-board.hub.repo.default_branch", { branch: b }) : b)))
      .when((r.branches ?? []).length > 40, (el) => el.child(hint(tr("bond-board.hub.repo.more_branches", { count: r.branches.length - 40 }))));
    const repoRow = (r) => {
      const issues = rowIssues(r);
      return v_flex().id(`hub-repo-${slug(r.url)}`).gap(4).p(8).rounded(UI.radius).border_1().border_color(t.border).bg(t.surface)
        .child(h_flex().gap(10).items_center().min_w(0)
          .child(this.hostBadge(r.host))
          .child(div().flex_1().min_w(0).truncate().text_size(12.5).font_semibold().child(r.label))
          .when(issues.length > 0, (el) => el.child(div().id(`hub-warn-${slug(r.url)}`).flex_none().text_size(12).text_color(t.dim).tooltip(issues.join(" · ")).child("⚠")))
          .child(baseCombo(r))
          .child(div().id(`hub-repo-x-${slug(r.url)}`).flex_none().px(4).text_size(13).text_color(t.dim).cursor_pointer()
            .hover((st) => st.text_color(t.blocked)).tooltip(tr("bond-board.hub.repo.remove"))
            .on_click((_e, cx) => { h.repos = h.repos.filter((x) => x !== r); cx.notify(); }).child("✕")))
        .when(r.open, (el) => el.child(branchList(r)))
        .child(input(r.description));
    };
    const three = [
      input(f.query),
      v_flex().gap(1)
        .when(pasted, (c) => c.child(repoRowLook("hub-sug-pasted", { url: q, label: q }, "", (cx) => { this.hubAddRepo(cx, { url: q, label: q }); cx.notify(); })))
        .children(suggestions.map((r) => repoRowLook(`hub-sug-${slug(r.url)}`, r, r.base ?? "", (cx) => { this.hubAddRepo(cx, r); cx.notify(); }))),
      ...h.repos.map(repoRow),
      hint(tr("bond-board.hub.repos.note")),
    ];

    // ---- Qué va a pasar ------------------------------------------------------------------
    const summary = v_flex().id("hub-plan").gap(4).p(10).rounded(UI.radius).border_1().border_color(t.border).bg(t.surface)
      .child(div().text_size(UI.text.small).font_semibold().text_color(t.muted).child(tr("bond-board.hub.plan.title")))
      .children(plan.lines.map((l, i) => div().id(`hub-plan-${i}`).text_size(UI.text.small).text_color(t.foreground).child(`• ${l}`)))
      .when(h.repos.length > 0, (el) => el.child(link("hub-align", h.align ? tr("bond-board.hub.plan.no_align") : tr("bond-board.hub.plan.align"), () => { h.align = !h.align; })))
      .children(plan.warnings.map((w, i) => div().id(`hub-plan-w-${i}`).text_size(UI.text.small).text_color(t.muted).child(`⚠ ${w}`)))
      .children(plan.blockers.map((b, i) => div().id(`hub-plan-b-${i}`).text_size(UI.text.small).text_color(t.blocked).child(`✗ ${b}`)));

    // ---- Progreso ------------------------------------------------------------------------
    const mark = { done: "✓", doing: "…", todo: "○", failed: "✗" };
    const progress = job ? v_flex().id("hub-progress").gap(6).p(10).rounded(UI.radius).border_1()
      .border_color(job.failed ? t.blocked : job.done ? t.accent : t.border).bg(t.surface)
      .child(h_flex().gap(14).flex_wrap().children(steps.map((st) => h_flex().id(`hub-step-${st.key}`).gap(5).items_center()
        .text_size(UI.text.small).text_color(st.state === "failed" ? t.blocked : st.state === "todo" ? t.dim : t.foreground)
        .child(mark[st.state]).child(st.label))))
      .child(div().text_size(12.5).font_semibold().text_color(job.failed ? t.blocked : t.foreground).child(job.title))
      .when(Boolean(job.detail), (el) => el.child(div().text_size(UI.text.small).text_color(job.failed ? t.blocked : t.muted).child(job.detail)))
      .when(job.prs.length > 0, (el) => el.child(v_flex().gap(2)
        .child(div().text_size(UI.text.small).text_color(t.muted).child(tr("bond-board.hub.job.prs")))
        .children(job.prs.map((pr, i) => div().id(`hub-pr-${i}`).text_size(UI.text.small).font_family("JetBrains Mono").text_color(t.accent).child(pr.reused ? tr("bond-board.hub.job.pr_reused", { repo: pr.repo, url: pr.url }) : `${pr.repo}: ${pr.url}`)))))
      .when(job.prProblems.length > 0, (el) => el.child(v_flex().gap(2)
        .child(div().text_size(UI.text.small).text_color(t.muted).child(tr("bond-board.hub.job.no_prs")))
        .children(job.prProblems.map((x, i) => div().id(`hub-prp-${i}`).text_size(UI.text.small).text_color(t.muted).child(x)))))
      : null;

    const blocked = plan.blockers.length > 0;
    const createButton = h_flex().id("hub-create").h(UI.button).px(12).items_center().rounded(UI.radius).border_1()
      .border_color(t.solid).bg(t.solid).text_color(t.solid_foreground).text_size(UI.text.small).font_family("JetBrains Mono").font_medium()
      .when(blocked, (el) => el.opacity(0.45))
      .when(!blocked, (el) => el.cursor_pointer().hover((st) => st.opacity(0.85)).on_click((_e, cx) => this.hubSubmit(cx)))
      .child(job?.failed ? tr("bond-board.api_down.retry") : catalog ? tr("bond-board.hub.create_catalog") : tr("bond-board.hub.create_hub"));
    const buttons = job?.done
      ? [this.button("hub-close", tr("bond-board.dialog.close"), "primary", close)]
      : [this.button("hub-cancel", job?.running ? tr("bond-board.hub.close_background") : tr("bond-board.dialog.cancel"), "plain", close), ...(busy ? [] : [createButton])];

    const form = catalog
      ? v_flex().gap(14).child(block(1, tr("bond-board.hub.block.catalog_repo"), one)).child(summary)
      : v_flex().gap(14)
        .child(block(1, tr("bond-board.hub.block.hub_repo"), one))
        .child(block(2, tr("bond-board.hub.block.branches"), two))
        .child(block(3, h.repos.length ? tr("bond-board.hub.block.repos_count", { count: h.repos.length }) : tr("bond-board.hub.block.repos"), three))
        .child(summary);

    return v_flex().id("bond-hub-new").track_focus(this.handle)
      .on_key_down((ev, cx) => { if (ev.key === "escape") { close(); cx.stop_propagation(); } })
      .size_full().p(18).gap(10).bg(t.popover).text_color(t.foreground).font_family(UI.fontSans)
      .child(h_flex().w_full().items_center()
        .child(div().flex_1().text_size(16).font_semibold().child(catalog ? tr("bond-board.hub.title.catalog") : tr("bond-board.hub.title.hub")))
        .child(div().flex_none().text_size(UI.text.small).text_color(t.dim).child("Esc")))
      .child(div().text_size(UI.text.small).text_color(t.muted)
        .child(catalog
          ? tr("bond-board.hub.intro.catalog")
          : tr("bond-board.hub.intro.hub")))
      .child(div().id("hub-new-scroll").flex_1().min_h(0).overflow_y_scrollbar().child(locked ? form.opacity(0.6) : form))
      .when(Boolean(progress), (el) => el.child(progress))
      .when(Boolean(h.error), (el) => el.child(div().text_size(UI.text.small).text_color(t.blocked).child(h.error)))
      .child(h_flex().w_full().gap(8).justify_end().children(buttons));
  },
};
