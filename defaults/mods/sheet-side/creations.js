// New worktrees made behind the person's back: the New worktree dialog queues
// them in shared "worktree.creating" and closes, and the sidebar (which stays
// alive) runs git, shows a row for each and opens the space. A job is
// { id, state: "queued" | "running", at, beat, on, repo, common, branch, path,
//   top, add, tab?, argv?, note?, from }.

import { div, svg } from "gpui-kit";
import { h_flex } from "gpui-base";
import { spaces, run, exec, shared, setShared, notify } from "herdr";

const KEY = "worktree.creating";
// The dialog withdraws an untaken job within a couple of seconds; one still
// queued after this long lost its dialog.
const OFFER = 10000;
// A running job says it's alive this often; silent this long, nobody runs it.
const BEAT = 3000;
const LOST = 15000;
// How long a new space may take to show before its notice goes without a link.
const APPEAR = 5000;

const jobs = () => shared(KEY) ?? [];
const drop = (id) => setShared(KEY, jobs().filter((j) => j.id !== id));
const set = (id, patch) => setShared(KEY, jobs().map((j) => (j.id === id ? { ...j, ...patch } : j)));
const flat = (path) => (path ?? "").replace(/\\/g, "/").replace(/\/+$/, "");
// The space and tab on screen.
export const here = () => {
  const s = spaces().find((s) => s.active);
  return `${s?.id ?? ""} ${s?.tabs?.find((t) => t.active)?.id ?? ""}`;
};

export class Creations {
  constructor() {
    this.mine = new Set(); // ids this copy runs
    this.opening = []; // spaces made out of sight, waiting to show: { job, before, until }
  }

  list() {
    return jobs().filter((j) => j.state === "running");
  }

  tick(cx) {
    const now = Date.now();
    for (const job of jobs()) {
      if (job.state === "queued") {
        // Too old: its dialog is gone, and running it now would be a surprise.
        if (now - job.at >= OFFER) drop(job.id);
        else {
          this.mine.add(job.id);
          set(job.id, { state: "running", beat: now });
          cx.spawn(() => this.make(job));
        }
      } else if (this.mine.has(job.id)) {
        if (now - job.beat >= BEAT) set(job.id, { beat: now });
      } else if (now - job.beat >= LOST) {
        // Herdr quit, or the sidebar was replaced. Nothing is deleted.
        drop(job.id);
        notify({ level: "warning", title: `Creating ${job.branch} was interrupted`, body: `Check ${job.path}: Open worktree lists it if git finished.` });
      }
    }
    this.opening = this.opening.filter((o) => {
      const s = spaces().find((s) => !o.before.has(s.id) && (s.machine ?? null) === o.job.on && flat(s.folder) === flat(o.job.path));
      if (!s && now < o.until) return true;
      notify({ level: "success", title: `${o.job.branch} is ready`, body: s ? "Click to open it." : "Its space is in the sidebar.", ...(s ? { action: { name: "space.select", args: { id: s.id } } } : {}) });
      return false;
    });
  }

  async make(job) {
    let error;
    try {
      const r = await exec("git", job.add, { cwd: job.top, on: job.on, timeout: 600_000 });
      if (r.code !== 0) error = (r.stderr || r.stdout || "").trim() || "git worktree add failed.";
    } catch (e) { error = String(e); }
    this.mine.delete(job.id);
    drop(job.id);
    if (error) return notify({ level: "error", title: `Couldn't create ${job.branch}`, body: error });
    if (job.note) notify(job.note);
    // Switch only if the person is still where they submitted it.
    const stayed = here() === job.from;
    const before = new Set(spaces().map((s) => s.id));
    // Leave spaces unnamed so they follow the checkout folder and nest under the repo.
    run("space.new", { folder: job.path, machine: job.on ?? "", tab: job.tab, argv: job.argv, ...(stayed ? {} : { focus: false }) });
    if (!stayed) this.opening.push({ job, before, until: Date.now() + APPEAR });
  }

  // A machine's rows, each repo's creations after its last checkout (else last):
  // { row } or { job }.
  among(rows, machine) {
    const waiting = this.list().filter((j) => j.on === machine);
    const out = [];
    rows.forEach((row, i) => {
      out.push({ row });
      const repo = row.g?.repo;
      if (!repo || rows.slice(i + 1).some((r) => r.g?.repo === repo)) return;
      for (const job of waiting) if (JSON.stringify([job.on, job.common]) === repo) out.push({ job });
    });
    for (const job of waiting) if (!out.some((o) => o.job === job)) out.push({ job });
    return out;
  }

  draw(job, t, collapsed) {
    const spin = svg("mods/workspace-chrome/spinner.svg").size(13).flex_none().text_color(t.dim).spin(900);
    const label = `Creating ${job.branch}…`;
    if (collapsed) return h_flex().flex_none().justify_center().child(h_flex().id(`creating-${job.id}`).w(32).h(26).justify_center().items_center().tooltip(label).child(spin));
    return h_flex().id(`creating-${job.id}`).h(28).flex_none().px(8).pl(30).gap(9).items_center().text_color(t.dim).tooltip(`${label} ${job.path}`)
      .child(spin)
      .child(div().flex_1().min_w(0).truncate().child(job.branch))
      .child(div().flex_none().text_size(11.5).child("creating…"));
  }
}
