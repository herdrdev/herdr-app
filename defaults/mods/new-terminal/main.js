// New terminal (or new space) in a place you pick. Opens over the window
// (popup, at: "top"): type to fuzzy-match a space by its name, machine,
// branch or folder, ↑/↓ (or ctrl+p / ctrl+n) to choose, Esc to leave.
// - Enter: a new tab in that space.
// While you type, existing tabs whose name matches show too; Enter goes to one.
// - Cmd+Enter (Ctrl+Enter off macOS): a new space in that space's folder on
//   its machine.
// The last rows (this computer, each connected machine) make a new space at
// that machine's home.
// The fuzzy match takes each word you type on its own, so "api prod" finds
// the space "api" on the machine "prod-box".

import { View, div, svg } from "gpui-kit";
import { v_flex, h_flex, InputState, Input } from "gpui-base";
import { spaces, panes, run, hc, theme, props, closeOverlay, shared, setShared, window } from "herdr";

const MARK = { ansi6: "#22a99a", ansi3: "#e3814f", ansi4: "#5b8def", ansi5: "#8b7cf6", ansi2: "#3fae6a", ansi1: "#d9649a" };

// Space colors, kept by space id in shared "space.colors" (same rule as the
// spaces and picker mods, so a space has one color everywhere).
const PROJECT_COLORS = ["ansi6", "ansi3", "ansi4", "ansi5", "ansi2", "ansi1"];
function spaceColors() {
  const ids = new Set(spaces().map((p) => p.id));
  const kept = Object.fromEntries(Object.entries(shared("space.colors") ?? {}).filter(([id]) => ids.has(id)));
  let changed = Object.keys(kept).length !== Object.keys(shared("space.colors") ?? {}).length;
  for (const p of spaces()) {
    if (kept[p.id] || p.name === "~") continue;
    const uses = (c) => Object.values(kept).filter((v) => v === c).length;
    kept[p.id] = PROJECT_COLORS.reduce((best, c) => (uses(c) < uses(best) ? c : best));
    changed = true;
  }
  if (changed) setShared("space.colors", kept);
  return kept;
}
function spaceColor(t, p) {
  if (p.name === "~") return t.dim;
  const c = spaceColors()[p.id] ?? PROJECT_COLORS[0];
  return c.startsWith("#") ? c : (MARK[c] ?? t[c]);
}

// Keep the whole leading emoji in the avatar (same rule in spaces and picker).
const EMOJI = /^(?:[#*0-9]️?⃣|\p{Regional_Indicator}{2}|(?:\p{Emoji_Presentation}|(?=[\u{1F000}-\u{1FFFF}])\p{Extended_Pictographic}|\p{Extended_Pictographic}(?=️)|\p{Emoji_Modifier_Base}(?=\p{Emoji_Modifier}))️?[\p{Emoji_Modifier}\u{E0020}-\u{E007F}]*(?:‍\p{Extended_Pictographic}️?\p{Emoji_Modifier}?)*)(?![\p{Grapheme_Extend}\p{Emoji_Modifier}‍])/u;
function spaceAvatar(name) {
  return EMOJI.exec(name)?.[0] ?? ([...name][0]?.toUpperCase() ?? "?");
}

// A home folder reads as ~, as the shell shows it.
function shortFolder(folder) {
  if (!folder) return "~";
  return folder.replace(/^(?:\/Users|\/home)\/[^/]+(?=\/|$)/, "~").replace(/^\/root(?=\/|$)/, "~");
}

const BOUNDARY = /[\s\-_./~@:]/;

// Every character of `q` in order in `s`, case-insensitive. Runs of
// consecutive characters and characters at word starts score higher, gaps and
// a late start lower. Returns { score, hits } (hits: UTF-16 indexes in s) or null.
function fuzzy(q, s) {
  if (!q) return { score: 0, hits: [] };
  const lq = q.toLowerCase();
  const ls = s.toLowerCase();
  if (lq.length > ls.length) return null;
  let best = null;
  for (let start = ls.indexOf(lq[0]); start >= 0; start = ls.indexOf(lq[0], start + 1)) {
    const hits = [start];
    let j = start + 1;
    for (let i = 1; i < lq.length; i++) {
      j = ls.indexOf(lq[i], j);
      if (j < 0) break;
      hits.push(j++);
    }
    // A later start can't match what this one didn't.
    if (hits.length < lq.length) break;
    // As fzf does: a character continuing a run keeps the bonus of the run's
    // first character, so a whole word beats letters scattered over word starts.
    let score = 0;
    let bonus = 0;
    hits.forEach((h, k) => {
      const wordStart = h === 0 || BOUNDARY.test(s[h - 1]) || (s[h] !== ls[h] && s[h - 1] === ls[h - 1]);
      if (k && h === hits[k - 1] + 1) bonus = Math.max(bonus, wordStart ? 8 : 5);
      else {
        bonus = wordStart ? 8 : 0;
        if (k) score -= 3 + Math.min(4, h - hits[k - 1] - 2);
      }
      score += 1 + bonus;
    });
    if (hits[0] === 0) score += 4;
    score -= hits[0] * 0.1;
    if (!best || score > best.score) best = { score, hits };
  }
  return best;
}

// Where a query word may match, and how much a match there counts.
const FIELDS = [
  ["name", 1.5],
  ["machine", 1],
  ["branch", 1],
  ["folder", 0.8],
];
// A tab row: its label first, then where it is.
const TAB_FIELDS = [
  ["tab", 1.5],
  ["program", 1],
  ["name", 1],
  ["machine", 1],
];

function fields(s) {
  return { name: s.name, machine: s.machine ?? "this computer", branch: s.branch ?? "", folder: shortFolder(s.folder) };
}

// Same as the tabs and agents mods: drops a status glyph, keeps a leading bracket or quote.
const clean = (s) => (s ?? "").replace(/^[^\p{L}\p{N}\p{Ps}\p{Pi}]+/u, "").replace(/^\[ [!.] \] /, "").trim();

// The tab bar's label (same rule as the tabs mod): a tab Herdr named follows
// its agent's live title; a name the person gave stays.
function tabLabel(tab, lead) {
  const prog = lead?.program?.name;
  const base = tab.named ? tab.name : prog ?? "Terminal";
  if (!lead?.program?.agent) return base;
  const live = clean(lead.title);
  const path = /^[~/]|^[A-Za-z]:\\/.test((lead.title ?? "").replace(/^[^\p{L}\p{N}~/]+/u, ""));
  const telling = live && live !== lead.terminal && live !== prog && !path && !live.includes("@") && live.toLowerCase() !== lead.program.key;
  return (tab.name === prog || !tab.named) && telling ? live : base;
}

// Each whitespace-separated word must match one field; the row scores the
// sum of its words' best matches. Returns { score, hits: {field: Set} } or null.
function matchSpace(query, s) {
  return match(query, fields(s), FIELDS);
}

function match(query, text, table) {
  const words = query.trim().split(/\s+/).filter(Boolean);
  const hits = {};
  let score = 0;
  for (const w of words) {
    let best = null;
    for (const [key, weight] of table) {
      const m = text[key] ? fuzzy(w, text[key]) : null;
      if (m && (!best || m.score * weight > best.score)) best = { key, score: m.score * weight, hits: m.hits };
    }
    if (!best) return null;
    score += best.score;
    const set = (hits[best.key] ??= new Set());
    best.hits.forEach((h) => set.add(h));
  }
  return { score, hits };
}

const ROW = 40;
const VISIBLE = 8;

// A machine's home, as a new-space row. Shaped like a space so the same
// match and row apply.
function home(machine) {
  return { id: `home:${machine ?? ""}`, name: "home", folder: "", machine, branch: null, tabs: [] };
}

export default class NewTerminal extends View {
  init(_props, cx) {
    this.filter = "";
    this.machines = [];
    this.input = InputState.new({ placeholder: "Space, machine, branch or folder…" });
    this.input.on("change", (_e, cx) => {
      this.filter = this.input.value();
      this.at = 0;
      this.top = 0;
      cx.notify();
    });
    this.input.on("submit", (e, cx) => this.go(this.rows()[this.at], !!e?.secondary));
    this.input.focus();
    cx.timer.after(600, () => this.input.focus());
    this.at = null;
    this.top = 0;
    this.wheel = 0;
    this.handle = cx.focus_handle();
    cx.spawn(async (cx) => {
      try {
        const r = await hc(["machine", "ls", "--json"]);
        if (r.code === 0) this.machines = (JSON.parse(r.stdout).machines ?? []).filter((m) => m.state === "connected" && !m.temporary).map((m) => m.name);
      } catch {}
      cx.notify();
    });
  }

  close() {
    closeOverlay(props().overlay);
  }

  // Spaces in their order, then each machine's home, with no filter; best
  // match first with one, existing tabs among them when a word matches the
  // tab itself.
  rows() {
    const all = spaces().map((s) => ({ kind: "space", s }));
    for (const m of [null, ...this.machines]) all.push({ kind: "home", s: home(m) });
    if (!this.filter.trim()) return all.map((r) => ({ ...r, hits: {} }));
    const found = all.map((r, i) => ({ ...r, i, m: matchSpace(this.filter, r.s) })).filter((r) => r.m);
    const ps = panes();
    let i = all.length;
    for (const s of spaces()) {
      for (const tab of s.tabs) {
        const lead = ps.find((p) => p.tab === tab.id && p.program?.agent) ?? ps.find((p) => p.tab === tab.id);
        const label = tabLabel(tab, lead);
        const text = { tab: label, program: lead?.program?.name ?? "", name: s.name, machine: s.machine ?? "this computer" };
        const m = match(this.filter, text, TAB_FIELDS);
        if (m?.hits.tab) found.push({ kind: "tab", s, tab, label, text, agent: !!lead?.program?.agent, i: i++, m });
      }
    }
    return found
      .sort((a, b) => b.m.score - a.m.score || a.i - b.i)
      .map((r) => ({ kind: r.kind, s: r.s, tab: r.tab, label: r.label, text: r.text, agent: r.agent, hits: r.m.hits }));
  }

  // newSpace: Cmd+Enter, a new space where the row's space is.
  go(r, newSpace = false) {
    if (!r) return;
    this.close();
    if (r.kind === "tab") run("tab.select", { id: r.tab.id });
    else if (r.kind === "home") run("space.new", { machine: r.s.machine ?? "" });
    else if (newSpace) run("space.new", { machine: r.s.machine ?? "", folder: r.s.folder });
    else run("tab.new", { space: r.s.id });
  }

  // Text with the matched characters in the accent color.
  marked(t, text, hits, color) {
    if (!hits?.size) return div().text_color(color).child(text);
    const parts = [];
    let i = 0;
    for (const ch of text) {
      const hit = hits.has(i);
      const last = parts[parts.length - 1];
      if (last && last.hit === hit) last.text += ch;
      else parts.push({ hit, text: ch });
      i += ch.length;
    }
    return h_flex().children(parts.map((p) => div().text_color(p.hit ? t.accent : color).when(p.hit, (d) => d.font_semibold()).child(p.text)));
  }

  // An existing tab: its label, then its space (and machine); Enter goes there.
  tabRow(t, r, on, remote) {
    return h_flex()
      .id(`nt-tab-${r.tab.id}`)
      .mx(4)
      .px(10)
      .h(ROW)
      .flex_none()
      .rounded(7)
      .gap(10)
      .items_center()
      .cursor_pointer()
      .when(on, (el) => el.bg(t.hover))
      .hover((st) => st.bg(t.hover))
      .on_click(() => this.go(r))
      .child(h_flex().size(22).flex_none().items_center().justify_center().text_size(13).text_color(t.dim).child("↪"))
      .child(
        v_flex()
          .flex_1()
          .min_w(0)
          .overflow_hidden()
          .child(h_flex().gap(8).items_center().child(this.marked(t, r.label, r.hits.tab, t.foreground)).when(!!r.agent && !!r.text.program && r.text.program !== r.label, (el) => el.child(h_flex().text_size(11).child(this.marked(t, r.text.program, r.hits.program, t.dim)))))
          .child(h_flex().gap(4).text_size(11).child(div().text_color(t.dim).child("tab in")).child(this.marked(t, r.s.name, r.hits.name, t.dim))),
      )
      .when(remote || !!r.hits.machine, (el) => el.child(h_flex().flex_none().text_size(11).child(this.marked(t, r.text.machine, r.hits.machine, t.muted))))
      .child(div().flex_none().w(64).text_size(11).text_color(t.dim).text_right().child("go to tab"));
  }

  render() {
    const t = theme();
    const rows = this.rows();
    const remote = spaces().some((s) => s.machine);
    // Opens on the shown space.
    if (this.at === null) this.at = this.filter.trim() ? 0 : Math.max(0, rows.findIndex((r) => r.kind === "space" && r.s.active));
    this.at = Math.max(0, Math.min(this.at, rows.length - 1));
    if (this.at < this.top) this.top = this.at;
    if (this.at >= this.top + VISIBLE) this.top = this.at - VISIBLE + 1;
    this.top = Math.max(0, Math.min(this.top, Math.max(0, rows.length - VISIBLE)));
    const shown = rows.slice(this.top, this.top + VISIBLE);

    const row = (r, i) => {
      const on = i === this.at;
      const s = r.s;
      if (r.kind === "tab") return this.tabRow(t, r, on, remote);
      const f = fields(s);
      return h_flex()
        .id(`nt-${s.id}`)
        .mx(4)
        .px(10)
        .h(ROW)
        .flex_none()
        .rounded(7)
        .gap(10)
        .items_center()
        .cursor_pointer()
        .when(on, (el) => el.bg(t.hover))
        .hover((st) => st.bg(t.hover))
        .on_click(() => this.go(r))
        .child(
          r.kind === "home"
            ? h_flex().size(22).flex_none().rounded(6).border_1().border_color(t.border).items_center().justify_center().text_size(13).text_color(t.dim).child("+")
            : h_flex().size(22).flex_none().rounded(6).bg(spaceColor(t, s)).items_center().justify_center().text_size(11.5).font_bold().text_color("#ffffff").child(spaceAvatar(s.name)),
        )
        .child(
          v_flex()
            .flex_1()
            .min_w(0)
            .overflow_hidden()
            .child(
              h_flex().gap(8).items_center()
                .child(this.marked(t, f.name, r.hits.name, t.foreground))
                .when(!!s.branch, (el) => el.child(h_flex().text_size(11).child(this.marked(t, f.branch, r.hits.branch, t.dim)))),
            )
            .child(h_flex().text_size(11).overflow_hidden().child(this.marked(t, f.folder, r.hits.folder, t.dim))),
        )
        .when(remote || r.kind === "home" || !!r.hits.machine, (el) => el.child(h_flex().flex_none().text_size(11).child(this.marked(t, f.machine, r.hits.machine, t.muted))))
        .child(div().flex_none().w(64).text_size(11).text_color(t.dim).text_right().child(r.kind === "home" ? "new space" : `${s.tabs.length} tab${s.tabs.length === 1 ? "" : "s"}`));
    };

    return v_flex()
      .id("new-terminal")
      .track_focus(this.handle)
      .w_full()
      .min_h(0)
      .p(18)
      .gap(10)
      .bg(t.popover)
      .text_size(13)
      .on_key_down((e, cx) => {
        const k = e.key;
        const n = rows.length;
        if (k === "escape") return this.close();
        if (n && (k === "down" || (k === "n" && e.modifiers.control))) this.at = (this.at + 1) % n;
        else if (n && (k === "up" || (k === "p" && e.modifiers.control))) this.at = (this.at + n - 1) % n;
        else return;
        cx.stop_propagation();
        cx.notify();
      })
      .child(
        h_flex().items_center()
          .child(div().flex_1().text_size(15).font_semibold().text_color(t.foreground).child("New terminal in…"))
          .child(div().id("nt-esc").px(6).py(2).rounded(5).text_size(11).text_color(t.dim).cursor_pointer().hover((s) => s.bg(t.hover).text_color(t.foreground)).on_click(() => this.close()).child("Esc")),
      )
      .child(
        h_flex().h(36).flex_none().px(10).gap(8).items_center().rounded(9).border_1().border_color(t.accent).bg(t.background)
          .child(svg("mods/workspace-chrome/search.svg").size(15).text_color(t.dim))
          .child(Input.new(this.input).flex_1().h_full().text_size(12.8).text_color(t.foreground)),
      )
      .child(
        v_flex()
          .id("nt-list")
          .flex_none()
          .h(Math.max(1, shown.length) * ROW)
          .mb(6)
          .overflow_hidden()
          .on_scroll_wheel((e, cx) => {
            this.wheel -= e.delta.y;
            const step = Math.trunc(this.wheel / ROW);
            if (!step) return;
            this.wheel -= step * ROW;
            this.top = Math.max(0, Math.min(this.top + step, Math.max(0, rows.length - VISIBLE)));
            this.at = Math.max(this.top, Math.min(this.at, this.top + VISIBLE - 1));
            cx.notify();
          })
          .when(!rows.length, (el) => el.child(div().id("nt-none").px(14).h(ROW).flex().items_center().text_color(t.dim).child("No space matches")))
          .children(shown.map((r, k) => row(r, this.top + k))),
      )
      .child(div().text_size(11).text_color(t.dim).child(`↑↓ choose · Enter new terminal there (or go to a tab) · ${(window()?.platform ?? "macos") === "macos" ? "⌘" : "Ctrl+"}Enter new space there · Esc closes`));
  }
}
