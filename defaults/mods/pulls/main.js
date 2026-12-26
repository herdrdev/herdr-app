// The Pulls panel: the open pull requests of the focused pane's repository, or — with the
// All GitHub chip — your own and the ones waiting for your review across every repository,
// including ones with no checkout here. Everything comes from `gh`, run on the pane's machine.
//
// To change it: duplicate the folder (`mod.clone`) and point the layout's `pulls` block at the
// copy, or edit this file and run `herdr-app check` on it. The knobs are in SETTINGS below;
// SCOPES and FILTERS decide what can be listed; row(), expand() and actions() decide what a
// pull request looks like; load() decides when GitHub is asked.
import { View, div, svg } from "gpui-kit";
import { v_flex, h_flex, Scrollbar, TextView } from "gpui-base";
import { spaces, panes, focused, exec, theme, props, window, checking } from "herdr";

// The numbers worth changing, in one place.
const SETTINGS = {
  limit: 60,        // pull requests asked for, per list
  pollMs: 120000,   // a quiet check while the window has focus
  staleMs: 90000,   // a cached list older than this is refreshed when you come back to it
  cache: 24,        // how many views (scope + filter + repository) are remembered
  merge: ["squash", "merge", "rebase"], // offered in this order; the first is the primary button
};

const FIELDS = "number,title,author,isDraft,headRefName,baseRefName,reviewDecision,mergeStateStatus,statusCheckRollup,updatedAt,url,additions,deletions,changedFiles";
const DETAIL = `${FIELDS},body,state,reviews`;
// `gh search` knows no checks, review decision or diffstat: those come with the open pull request.
const SEARCH_FIELDS = "number,title,author,repository,isDraft,updatedAt,url";
const SCOPES = [
  { id: "repo", label: "This repo" },
  { id: "github", label: "All GitHub" },
];
const FILTERS = {
  repo: [
    { id: "open", label: "Open", args: [] },
    { id: "mine", label: "Mine", args: ["--author", "@me"] },
    { id: "review", label: "Review", args: ["--search", "review-requested:@me"] },
  ],
  github: [
    { id: "mine", label: "Mine", args: ["--author", "@me"] },
    { id: "review", label: "Review", args: ["--review-requested", "@me"] },
  ],
};
const FAILED = ["FAILURE", "ERROR", "TIMED_OUT", "CANCELLED", "ACTION_REQUIRED", "STARTUP_FAILURE"];
const PENDING = ["", "PENDING", "QUEUED", "IN_PROGRESS", "EXPECTED", "WAITING", "REQUESTED"];
const MERGE_STATE = {
  CLEAN: ["ready", "done"],
  BLOCKED: ["blocked", "blocked"],
  BEHIND: ["behind", "working"],
  DIRTY: ["conflicts", "ansi1"],
  UNSTABLE: ["checks failing", "working"],
  HAS_HOOKS: ["hooks", "muted"],
};
const MERGE_LABEL = { squash: "Squash", merge: "Merge commit", rebase: "Rebase" };
const MERGE_FLAG = { squash: "--squash", merge: "--merge", rebase: "--rebase" };
const REVIEW_STATE = {
  APPROVED: ["approved", "done"],
  CHANGES_REQUESTED: ["changes requested", "ansi1"],
  REVIEW_REQUIRED: ["review needed", "muted"],
};

// The focused pane's folder and where it lives, as the Files and Changes panels read them.
function location() {
  const space = spaces().find((s) => s.active), f = focused();
  const pane = f?.pane ? panes().find((p) => p.pane === f.pane) : null;
  const on = f?.pane === null ? (f.terminal?.includes("/") ? f.terminal.split("/")[0] : null) : space?.machine ?? null;
  return { cwd: pane?.cwd || f?.cwd || space?.folder, on };
}

// Where to look for the repository: the focused pane first, then the other panes of its space
// (the ones Git already reports a branch for first), then the space's own folder. A shell left
// in a parent folder should not blank a panel whose repository sits in the pane next door.
function candidates() {
  const space = spaces().find((s) => s.active), f = focused();
  const { cwd, on } = location();
  const here = new Set((space?.tabs ?? []).map((tab) => tab.id));
  const out = [];
  const add = (folder, machine, own) => {
    if (!folder || out.some((c) => c.cwd === folder && c.on === machine)) return;
    out.push({ cwd: folder, on: machine, own });
  };
  add(cwd, on, true);
  const near = panes().filter((p) => p.cwd && here.has(p.tab));
  near.sort((a, b) => Number(Boolean(b.branch)) - Number(Boolean(a.branch)));
  for (const pane of near) add(pane.cwd, space?.machine ?? null, false);
  add(space?.folder, space?.machine ?? null, false);
  return out.slice(0, 6);
}

// What each view pulled, kept across pane, tab and layout switches: a tab switch should cost
// nothing, and a minute-old answer is good enough to show while it refreshes. Module scope, so
// it outlives a reload of this mod; closed copies keep their entries.
const cache = globalThis[Symbol.for("herdr.pulls.cache.v1")] ??= new Map();
function remember(key, entry) {
  cache.delete(key);
  cache.set(key, entry);
  while (cache.size > SETTINGS.cache) cache.delete(cache.keys().next().value);
}

const key = () => JSON.stringify(location());
const firstLine = (s) => String(s ?? "").trim().split("\n")[0];
const describe = (e) => firstLine(e?.message ?? e) || "gh failed";
const missingGh = (e) => /cannot start gh|program not found|No such file/i.test(String(e?.message ?? e));
const plural = (n, word) => `${n} ${word}${n === 1 ? "" : "s"}`;
const repoOf = (url) => String(url ?? "").trim().match(/[:/]([^/:]+\/[^/:]+?)(?:\.git)?\/*$/)?.[1] ?? "";
const rowRepo = (pr) => pr?.repository?.nameWithOwner ?? null;
// Two repositories can hold the same number: every row, open one and pending merge is keyed by both.
const rowKey = (pr) => `${rowRepo(pr) ?? ""}#${pr.number}`;

// gh speaks in Git's words; say what the person can act on.
function friendly(message) {
  if (/not a git repository/i.test(message)) return "Not a git repository";
  if (/no git remotes|does not appear to be a git repository/i.test(message)) return "No GitHub repository in this folder";
  if (/gh auth login|not logged in|authentication/i.test(message)) return "Run gh auth login on this machine";
  return message;
}

// gh reports checks two ways: CheckRun (conclusion) and StatusContext (state).
function checksOf(list) {
  const items = (list ?? []).map((c) => ({
    name: c.name ?? c.context ?? "check",
    state: String(c.conclusion ?? c.state ?? "").toUpperCase(),
  }));
  const failed = items.filter((i) => FAILED.includes(i.state));
  const running = items.filter((i) => PENDING.includes(i.state));
  return { items, failed, running, ok: items.length > 0 && !failed.length && !running.length };
}

function ago(iso) {
  const then = Date.parse(iso ?? "");
  if (!Number.isFinite(then)) return "";
  const minutes = Math.max(0, Math.round((Date.now() - then) / 60000));
  if (minutes < 60) return `${minutes}m`;
  if (minutes < 1440) return `${Math.round(minutes / 60)}h`;
  return `${Math.round(minutes / 1440)}d`;
}

export default class Pulls extends View {
  init(_props, cx) {
    this.scope = localStorage.getItem("scope") === "github" ? "github" : "repo";
    const saved = localStorage.getItem("filter");
    this.filter = FILTERS[this.scope].some((f) => f.id === saved) ? saved : FILTERS[this.scope][0].id;
    this.context = null;
    this.prs = null;
    this.repo = "";
    this.root = null;
    this.cwd = null;
    this.machine = null;
    this.borrowed = false;
    this.error = null;
    this.note = null;
    this.open = null;
    this.detail = null;
    this.detailFor = null;
    this.detailError = null;
    this.confirm = null;
    this.loading = false;
    this.spinning = false;
    this.wasActive = null;
    this.merging = null;
    this.at = 0;
    this.token = 0;
    this.dtoken = 0;
    this.entryKey = null;
    // Pull requests change on a person's schedule, not a screen's: a slow tick is plenty.
    cx.timer.every(SETTINGS.pollMs, (cx) => this.tick(cx));
    this.load(cx, true);
  }

  currentFilter() {
    return FILTERS[this.scope].find((f) => f.id === this.filter) ?? FILTERS[this.scope][0];
  }

  tick(cx) {
    if (window()?.active !== false) this.load(cx);
  }

  load(cx, force = false) {
    if (checking()) return;
    const now = Date.now(), next = key(), moved = next !== this.context, { cwd, on } = location();
    if (moved) {
      this.context = next;
      this.repo = ""; this.root = null; this.borrowed = false;
      this.error = null; this.note = null; this.entryKey = null;
      this.open = null; this.detail = null; this.detailFor = null; this.detailError = null;
      this.confirm = null; this.loading = false; this.merging = null; this.at = 0;
    }
    if (this.merging) return;
    if (!force && !moved && now - this.at < 2000) return;
    if (!force && !moved && window()?.active === false) return;
    this.at = now;
    const scope = this.scope, filter = this.currentFilter(), token = (this.token += 1), spots = candidates();
    this.machine = on;
    if (scope === "repo" && !cwd) {
      this.prs = []; this.error = "No folder"; this.loading = false;
      return;
    }
    cx.spawn(async (cx) => {
      const fresh = () => this.token === token && this.scope === scope && this.filter === filter.id;
      let place = cwd, entryKey = `github|${filter.id}`, repo = "";
      try {
        if (scope === "repo") {
          // gh wants a repository: ask Git where these folders' root is first (local and cheap),
          // so a plain folder says so instead of paying for a network round trip to hear it.
          let found = null, reason = null;
          for (const spot of spots) {
            try {
              const top = await exec("git", ["rev-parse", "--show-toplevel"], { cwd: spot.cwd, on: spot.on });
              if (!fresh()) return;
              if (top.code === 0) { found = { ...spot, root: top.stdout.trim() || spot.cwd }; break; }
              reason = reason ?? friendly(firstLine(top.stderr));
            } catch (e) {
              if (!fresh()) return;
              reason = reason ?? friendly(describe(e));
            }
          }
          if (!found) throw new Error(reason ?? "Not a git repository");
          place = found.root;
          this.root = found.root;
          this.borrowed = !found.own;
          entryKey = `repo|${filter.id}|${on ?? ""}|${place}`;
          repo = cache.get(entryKey)?.repo || this.repo || await this.remote(place, on);
        }
        this.cwd = place;
        this.entryKey = entryKey;

        // Everything pulled for this view before comes back at once; only an old one asks GitHub.
        const entry = cache.get(entryKey);
        if (entry) {
          if (!fresh()) return;
          this.adopt(entry);
          if (!force && Date.now() - entry.at < SETTINGS.staleMs) return;
        } else {
          this.prs = null;
          this.loading = true;
        }
        if (force) this.spinning = true;

        const args = scope === "repo"
          ? ["pr", "list", "--state", "open", "--limit", String(SETTINGS.limit), "--json", FIELDS, ...filter.args]
          : ["search", "prs", "--state", "open", "--limit", String(SETTINGS.limit), "--json", SEARCH_FIELDS, ...filter.args];
        const list = await exec("gh", args, { cwd: place ?? undefined, on, timeout: 60000 });
        if (!fresh()) return;
        if (list.code !== 0) throw new Error(firstLine(list.stderr) || "gh failed");
        const prs = JSON.parse(list.stdout || "[]");
        if (scope === "repo" && !repo) repo = await this.remote(place, on);
        if (!fresh()) return;
        const pulled = {
          prs: Array.isArray(prs) ? prs : [], repo, root: scope === "repo" ? place : null,
          cwd: place, machine: on, at: Date.now(), details: entry?.details ?? new Map(),
        };
        remember(entryKey, pulled);
        this.adopt(pulled);
      } catch (e) {
        if (!fresh()) return;
        // A stale copy on screen beats an error: say it could not refresh instead of blanking.
        if (cache.has(entryKey) && this.prs?.length) {
          this.note = { text: `Could not refresh: ${missingGh(e) ? "gh is not installed on this machine" : friendly(describe(e))}`, bad: true };
        } else {
          this.prs = [];
          this.error = missingGh(e) ? "gh is not installed on this machine" : friendly(describe(e));
        }
      } finally {
        if (fresh()) {
          this.loading = false;
          this.spinning = false;
          cx.notify();
        }
      }
    });
  }

  // Show what this view already knows, without pretending the screen is loading.
  adopt(entry) {
    this.prs = entry.prs;
    this.error = null;
    this.loading = false;
    if (entry.repo) this.repo = entry.repo;
    if (entry.cwd) this.cwd = entry.cwd;
    if (entry.machine !== undefined) this.machine = entry.machine;
    if (entry.root) this.root = entry.root;
    this.entryKey = entry.entryKey ?? this.entryKey;
  }

  async remote(cwd, on) {
    try {
      const r = await exec("git", ["config", "--get", "remote.origin.url"], { cwd, on });
      return r.code === 0 ? repoOf(r.stdout) : "";
    } catch {
      return "";
    }
  }

  // `--repo` names the repository of a pull request found by search, which needs no checkout here.
  gh(args, repo, cx) {
    return exec("gh", [...args, ...(repo ? ["--repo", repo] : [])], { cwd: this.cwd ?? undefined, on: this.machine, timeout: 60000 });
  }

  pick(pr, cx) {
    const at = rowKey(pr);
    this.confirm = null;
    this.note = null;
    if (this.open === at) {
      this.open = null; this.detail = null; this.detailFor = null; this.detailError = null;
      cx.notify();
      return;
    }
    this.open = at;
    this.detail = null;
    this.detailFor = at;
    this.detailError = null;
    const known = cache.get(this.entryKey)?.details?.get(at);
    if (known) {
      this.detail = known;
      cx.notify();
      return;
    }
    const token = (this.dtoken += 1), repo = rowRepo(pr);
    cx.spawn(async (cx) => {
      try {
        const r = await this.gh(["pr", "view", String(pr.number), "--json", DETAIL], repo);
        if (this.dtoken !== token) return;
        if (r.code !== 0) throw new Error(firstLine(r.stderr) || "gh pr view failed");
        this.detail = JSON.parse(r.stdout);
        const entry = cache.get(this.entryKey);
        if (entry) (entry.details ??= new Map()).set(at, this.detail);
      } catch (e) {
        if (this.dtoken === token && this.open === at) this.detailError = missingGh(e) ? "gh is not installed on this machine" : friendly(describe(e));
      }
      if (this.dtoken === token) cx.notify();
    });
    cx.notify();
  }

  // Merging lands on someone's default branch: it asks which method first and says so.
  merge(pr, method, cx) {
    if (this.merging) return;
    const flag = MERGE_FLAG[method] ?? MERGE_FLAG.squash;
    const at = rowKey(pr), token = (this.dtoken += 1), repo = rowRepo(pr);
    this.merging = at;
    this.confirm = null;
    this.note = null;
    cx.spawn(async (cx) => {
      try {
        const r = await exec("gh", ["pr", "merge", String(pr.number), flag, ...(repo ? ["--repo", repo] : [])],
          { cwd: this.cwd ?? undefined, on: this.machine, timeout: 180000 });
        if (r.code !== 0) throw new Error(firstLine(r.stderr) || firstLine(r.stdout) || "gh pr merge failed");
        this.note = { text: `Merged ${repo ? `${repo}#` : "#"}${pr.number}`, bad: false };
        if (this.dtoken === token) { this.open = null; this.detail = null; this.detailFor = null; this.confirm = null; }
      } catch (e) {
        this.note = { text: `Merge failed: ${friendly(describe(e))}`, bad: true };
      } finally {
        this.merging = null;
        cache.delete(this.entryKey);
        this.load(cx, true);
        cx.notify();
      }
    });
    cx.notify();
  }

  render(cx) {
    if (key() !== this.context) this.load(cx);
    // Returning to the window is when news matters: check then instead of guessing on a timer.
    const active = window()?.active !== false;
    if (active && this.wasActive === false && this.prs) this.load(cx);
    this.wasActive = active;
    const t = theme(), bare = props()?.bare === true, prs = this.prs ?? [];
    return v_flex().id("pulls-root").size_full().min_h(0).text_size(12)
      .when(!bare, (el) => el.rounded(10).bg(t.background).border_1().border_color(t.border))
      .child(this.header(t, bare, prs))
      .child(this.scopes(t, cx))
      .child(this.filters(t, cx))
      .child(div().flex_1().min_h(0).relative()
        .child(v_flex().id("pulls-list").absolute().inset_0().overflow_y_scroll().p(6).gap(2)
          .when(!prs.length, (el) => el.child(this.empty(t, cx)))
          .children(prs.flatMap((pr) => (this.open === rowKey(pr) ? [this.row(pr, t), this.expand(pr, t, cx)] : [this.row(pr, t)]))))
        .child(Scrollbar.vertical("pulls-list").absolute().inset_0()))
      .when(Boolean(this.note), (el) => el.child(div().px(12).py(6).text_size(11).text_color(this.note.bad ? t.ansi1 : t.done).child(this.note.text)));
  }

  header(t, bare, prs) {
    const repo = this.scope === "repo" ? this.repo : "";
    return h_flex().h(bare ? 32 : 42).flex_none().px(14).gap(8).items_center()
      .when(bare, (el) => el.text_size(12.5))
      .when(!bare, (el) => el.border_b(1).border_color(t.border))
      .child((bare ? div().font_medium() : div().font_semibold()).child("Pull requests"))
      .when(Boolean(repo), (el) => el.child(h_flex().gap(5).min_w(0).items_center()
        .child(div().px(5).py(1).rounded(4).border_1().border_color(t.border).text_size(10).text_color(t.muted).truncate()
          .tooltip(this.borrowed ? "This pane is not in a repository: another pane in this space is" : "The focused pane's repository")
          .child(repo))
        .when(Boolean(this.borrowed), (el) => el.child(div().flex_none().text_size(10).text_color(t.dim).child("other pane")))))
      .child(div().flex_1())
      .when(prs.length > 0, (el) => el.child(div().text_size(11).text_color(t.dim).child(String(prs.length))))
      .child(h_flex().id("pulls-reload").size(24).flex_none().items_center().justify_center().rounded(6)
        .text_color(t.muted).hover((s) => s.bg(t.hover).text_color(t.foreground))
        .accessibility_label("Reload pull requests").tooltip("Reload")
        .on_click((_e, cx) => { this.at = 0; this.load(cx, true); cx.notify(); })
        .child(this.spinning ? svg("mods/workspace-chrome/spinner.svg").size(13).spin(900) : svg("mods/pulls/reload.svg").size(13).text_color(t.muted)));
  }

  scopes(t, cx) {
    return h_flex().flex_none().px(10).pt(8).gap(4).children(SCOPES.map((s) => {
      const on = this.scope === s.id;
      return h_flex().id(`pulls-scope-${s.id}`).h(24).px(9).flex_none().items_center().rounded(7).text_size(11.5).cursor_pointer()
        .bg(on ? t.solid : t.raised).text_color(on ? t.solid_foreground : t.muted)
        .when(on, (el) => el.font_medium())
        .hover((s2) => (on ? s2 : s2.bg(t.hover).text_color(t.foreground)))
        .accessibility_label(`${s.label}, scope`).tooltip(s.id === "repo" ? "The focused pane's repository" : "Every repository, checked out or not")
        .on_click((_e, cx) => {
          if (this.scope === s.id) return;
          this.scope = s.id;
          localStorage.setItem("scope", s.id);
          if (!FILTERS[s.id].some((f) => f.id === this.filter)) this.filter = FILTERS[s.id][0].id;
          this.prs = null; this.open = null; this.detail = null; this.error = null; this.note = null;
          this.at = 0;
          this.load(cx, true);
          cx.notify();
        })
        .child(s.label);
    }));
  }

  filters(t, cx) {
    const scope = this.scope;
    return h_flex().flex_none().px(10).pt(6).pb(6).gap(4).children(FILTERS[scope].map((f) => {
      const on = this.filter === f.id;
      return h_flex().id(`pulls-filter-${f.id}`).h(24).px(9).flex_none().items_center().rounded(7).text_size(11.5).cursor_pointer()
        .when(on, (el) => el.bg(t.selected)).text_color(on ? t.foreground : t.muted)
        .hover((s) => s.bg(on ? t.selected : t.hover))
        .on_click((_e, cx) => {
          if (this.filter === f.id) return;
          this.filter = f.id;
          localStorage.setItem("filter", f.id);
          this.prs = null; this.open = null; this.detail = null; this.error = null; this.note = null;
          this.at = 0;
          this.load(cx, true);
          cx.notify();
        })
        .child(f.label);
    }));
  }

  empty(t, cx) {
    const scope = this.scope, generic = scope === "repo";
    const message = this.error
      ? this.error === "Not a git repository" && !this.borrowed
        ? "Not a git repository — try All GitHub, or open a pane in the repository"
        : this.error
      : this.prs === null ? "Reading pull requests…"
        : this.filter === "review" ? "Nothing waiting for your review"
          : this.filter === "mine" ? "You have no open pull requests"
            : generic ? "No open pull requests" : "Nothing to show";
    return v_flex().p(10).gap(8)
      .child(div().text_color(this.error ? t.ansi1 : t.dim).child(message))
      .when(Boolean(this.error), (el) => el.child(h_flex().gap(6)
        .child(h_flex().id("pulls-retry").h(24).px(9).flex_none().items_center().rounded(7)
          .bg(t.raised).text_size(11.5).text_color(t.foreground).cursor_pointer().hover((s) => s.opacity(0.88))
          .on_click((_e, cx) => { this.at = 0; this.load(cx, true); cx.notify(); })
          .child("Retry"))
        .when(scope === "repo", (el) => el.child(h_flex().id("pulls-all").h(24).px(9).flex_none().items_center().rounded(7)
          .bg(t.raised).text_size(11.5).text_color(t.foreground).cursor_pointer().hover((s) => s.opacity(0.88))
          .on_click((_e, cx) => {
            this.scope = "github";
            localStorage.setItem("scope", "github");
            if (!FILTERS.github.some((f) => f.id === this.filter)) this.filter = FILTERS.github[0].id;
            this.prs = null; this.error = null; this.at = 0;
            this.load(cx, true);
            cx.notify();
          })
          .child("All GitHub")))));
  }

  badge(t, text, color = "muted") {
    const c = t[color] ?? t.muted;
    return div().flex_none().px(5).py(1).rounded(4).border_1().border_color(c).text_size(9.5).text_color(c).child(text);
  }

  row(pr, t) {
    const selected = this.open === rowKey(pr);
    const repo = rowRepo(pr);
    const check = checksOf(pr.statusCheckRollup);
    const merge = MERGE_STATE[pr.mergeStateStatus];
    const review = REVIEW_STATE[pr.reviewDecision];
    const tint = check.failed.length ? t.ansi1 : check.running.length ? t.working : check.ok ? t.done : t.dim;
    return h_flex().id(`pull-${rowKey(pr)}`).flex_none().px(8).py(6).gap(8).items_start().rounded(7).cursor_pointer()
      .when(selected, (el) => el.bg(t.selected))
      .hover((s) => s.bg(selected ? t.selected : t.hover))
      .on_click((_e, cx) => this.pick(pr, cx))
      .child(div().w(6).h(6).mt(6).flex_none().rounded(3).when(check.items.length > 0, (el) => el.bg(tint)))
      .child(v_flex().flex_1().min_w(0).gap(3)
        .child(h_flex().gap(6).min_w(0).items_center()
          .child(div().flex_none().text_size(11).text_color(t.dim).child(`#${pr.number}`))
          .child(div().flex_1().min_w(0).truncate().text_size(12.5).text_color(t.foreground).child(pr.title ?? ""))
          .when(Boolean(pr.isDraft), (el) => el.child(this.badge(t, "draft")))
          .when(Boolean(review), (el) => el.child(this.badge(t, review[0], review[1]))))
        .child(h_flex().gap(5).min_w(0).items_center().text_size(10.5)
          .when(Boolean(repo), (el) => el.child(div().max_w(160).flex_none().truncate().text_color(t.muted).child(repo)))
          .when(Boolean(repo), (el) => el.child(div().flex_none().text_color(t.dim).child("·")))
          .child(div().max_w(96).flex_none().truncate().text_color(t.muted).child(pr.author?.login ?? "?"))
          .child(div().flex_none().text_color(t.dim).child("·"))
          .child(div().flex_1().min_w(0).truncate().text_color(t.muted)
            .child(repo ? `${ago(pr.updatedAt)} ago` : `${pr.headRefName ?? ""} → ${pr.baseRefName ?? ""}`))
          .when(Boolean(merge), (el) => el.child(div().flex_none().text_color(t[merge[1]]).child(merge[0])))));
  }

  expand(pr, t, cx) {
    const at = rowKey(pr), repo = rowRepo(pr);
    const detail = this.detailFor === at ? this.detail : null;
    const check = checksOf(detail?.statusCheckRollup ?? pr.statusCheckRollup);
    const busy = this.merging === at;
    return v_flex().id(`pull-detail-${at}`).flex_none().mb(6).p(10).gap(8).rounded(8).bg(t.raised)
      .border_1().border_color(t.border).text_size(11)
      .child(div().min_w(0).text_size(12).font_medium().text_color(t.foreground).child(detail?.title ?? pr.title ?? ""))
      .child(h_flex().gap(5).min_w(0).text_size(10.5).text_color(t.muted)
        .child(div().min_w(0).truncate().child(repo
          ? `${repo}#${pr.number} · ${pr.author?.login ?? "?"} · ${pr.isDraft ? "draft · " : ""}updated ${ago(pr.updatedAt)} ago`
          : `${pr.author?.login ?? "?"} · ${pr.headRefName ?? ""} → ${pr.baseRefName ?? ""}`))
        .child(div().flex_1())
        .when(Boolean(pr.additions) || Boolean(pr.deletions), (el) => el.child(div().flex_none().text_color(t.ansi2).child(`+${pr.additions ?? 0}`)))
        .when(Boolean(pr.additions) || Boolean(pr.deletions), (el) => el.child(div().flex_none().text_color(t.ansi1).child(`−${pr.deletions ?? 0}`)))
        .when(!repo && Boolean(ago(pr.updatedAt)), (el) => el.child(div().flex_none().text_color(t.dim).child(`${ago(pr.updatedAt)} ago`))))
      .child(this.checkLines(check, t))
      .when(Boolean(this.detailError), (el) => el.child(div().text_color(t.ansi1).child(this.detailError)))
      .when(!detail && !this.detailError, (el) => el.child(div().text_color(t.dim).child("Reading the pull request…")))
      .when(Boolean(detail?.body?.trim()), (el) => el.child(div().max_h(220).relative().overflow_y_scroll()
        .child(TextView.markdown(`pull-body-${at}`, detail.body).selectable(true))))
      .child(this.actions(pr, t, busy));
  }

  checkLines(check, t) {
    if (!check.items.length) {
      return div().text_size(10.5).text_color(t.dim).child(this.scope === "github" ? "Checks load with the pull request" : "No checks on this pull request");
    }
    const shown = check.items.slice(0, 6);
    const color = (state) => FAILED.includes(state) ? t.ansi1 : PENDING.includes(state) ? t.working : t.done;
    const headline = check.failed.length ? plural(check.failed.length, "check") + " failing"
      : check.running.length ? plural(check.running.length, "check") + " running"
        : `All ${check.items.length} checks passed`;
    return v_flex().gap(3).text_size(10.5)
      .child(div().text_color(check.failed.length ? t.ansi1 : check.running.length ? t.working : t.done).child(headline))
      .children(shown.map((c) => h_flex().gap(6).min_w(0).items_center()
        .child(div().w(5).h(5).flex_none().rounded(3).bg(color(c.state)))
        .child(div().flex_1().min_w(0).truncate().text_color(t.muted).child(c.name))))
      .when(check.items.length > shown.length, (el) => el.child(div().text_color(t.dim).child(`and ${check.items.length - shown.length} more`)));
  }

  // Right-clicking "Open in browser" copies the URL instead: it is the part worth pasting into a
  // message, a terminal or another browser. The footer says so, and stops saying it shortly.
  copyUrl(pr, cx) {
    if (!pr.url) return;
    cx.stop_propagation();
    cx.write_to_clipboard(pr.url);
    const note = { text: `Copied ${pr.url}`, bad: false };
    this.note = note;
    cx.notify();
    cx.timer.after(4000, (cx) => {
      if (this.note !== note) return;
      this.note = null;
      cx.notify();
    });
  }

  actions(pr, t, busy) {
    const at = rowKey(pr), repo = rowRepo(pr);
    // `right` and `hint` are for the one button that does something on a right-click.
    const button = (id, label, bg, fg, on, right, hint) => h_flex().id(id).h(26).px(10).flex_none().items_center().rounded(7)
      .bg(bg).text_size(11).text_color(fg).cursor_pointer().hover((s) => s.opacity(0.88))
      .when(Boolean(hint), (el) => el.tooltip(hint))
      .on_click(on)
      .when(Boolean(right), (el) => el.on_mouse_down("right", right))
      .child(label);
    if (busy) return h_flex().gap(6).child(div().text_size(11).text_color(t.muted).child(`Merging ${repo ? `${repo}#` : "#"}${pr.number}…`));
    if (this.confirm === at) {
      return v_flex().gap(8)
        .child(div().text_size(11).text_color(t.muted)
          .child(`Merge ${repo ? `${repo}#` : "#"}${pr.number} into ${pr.baseRefName ?? "its base branch"}? This cannot be undone.`))
        .child(h_flex().gap(6).flex_wrap()
          .children(SETTINGS.merge.map((method, i) => button(`merge-${method}`, MERGE_LABEL[method] ?? method,
            i === 0 ? t.solid : t.border, i === 0 ? t.solid_foreground : t.foreground,
            (_e, cx) => this.merge(pr, method, cx))))
          .child(button("merge-cancel", "Cancel", t.border, t.muted, (_e, cx) => { this.confirm = null; cx.notify(); })));
    }
    return h_flex().gap(6)
      .child(button("pull-open", "Open in browser", t.border, t.foreground,
        (_e, cx) => { if (pr.url) cx.open_url(pr.url); },
        (_e, cx) => this.copyUrl(pr, cx), "Right-click to copy the URL"))
      .child(button("pull-merge", "Merge…", t.border, t.foreground, (_e, cx) => { this.confirm = at; this.note = null; cx.notify(); }));
  }
}
