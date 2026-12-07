// Notes: one markdown page per .md file in <appHome>/notes/. A slim list on the left (pinned pages
// first), the page on the right: a big title that is the file name, then the text, formatted until
// you click it and plain markdown while you write. Pins live in shared state "notes.pinned".
import { View, div, svg } from "gpui-kit";
import { h_flex, v_flex, Input, InputState, Textarea, TextareaState, TextView } from "gpui-base";
import { theme, window, appHome, checking, exec, readTextFile, writeTextFile, shared, setShared } from "herdr";

// "My idea!" -> "My-idea.md"; no slashes or leading dots, so a name can't leave the folder.
export function noteFile(input) {
  const base = input.trim().replace(/\.md$/i, "").replace(/[^\p{L}\p{N} _.-]+/gu, "-").replace(/^[.\s-]+|[\s-]+$/g, "");
  return base ? `${base}.md` : null;
}

// "Untitled.md", then "Untitled 2.md", ...: the first name no page has. Case is ignored, as macOS does.
export function freshName(names) {
  const taken = new Set(names.map((n) => n.toLowerCase()));
  for (let i = 1; ; i++) {
    const name = i === 1 ? "Untitled.md" : `Untitled ${i}.md`;
    if (!taken.has(name.toLowerCase())) return name;
  }
}

const stem = (name) => name.replace(/\.md$/, "");
const PINS = "notes.pinned";
const pins = () => { const p = shared(PINS); return Array.isArray(p) ? p : []; };

export default class Notes extends View {
  init(_props, cx) {
    this.dir = `${appHome()}/notes`;
    this.names = []; this.name = null; this.saved = ""; this.text = ""; this.writing = null; this.error = null;
    this.query = ""; this.editing = false; this.listShown = true; this.renaming = false;
    this.busy = Promise.resolve(); // open, create and rename run one at a time, in order
    this.h = cx.focus_handle();

    // The textarea is always laid out, under the formatted view, so it can take focus at once.
    this.editor = TextareaState.new({ placeholder: "Write markdown here..." });
    this.editor.on("change", (_e, cx) => { this.text = this.editor.value(); this.save(cx); });
    this.editor.on("focus", (_e, cx) => { this.editing = true; cx.notify(); });
    this.editor.on("blur", (_e, cx) => { this.editing = false; cx.notify(); });

    // The title is the file name: Enter or leaving it renames the file.
    this.title = InputState.new({ placeholder: "Untitled" });
    this.title.on("submit", (_e, cx) => this.edit(cx));
    this.title.on("blur", (_e, cx) => this.queue(cx, () => this.applyTitle()));

    this.search = InputState.new({ placeholder: "Search" });
    this.search.on("change", (_e, cx) => { this.query = this.search.value(); cx.notify(); });
    this.search.on("submit", (_e, cx) => { const first = this.visible().all[0]; if (first) this.open(first, cx); });

    cx.spawn(async (cx) => {
      try {
        if (!checking()) await exec("mkdir", ["-p", this.dir]);
        await this.refresh();
        const first = pins().find((n) => this.names.includes(n)) ?? this.names[0];
        if (first) await this.load(first);
      } catch (e) { this.error = String(e.message ?? e); }
      this.ready = true; cx.notify();
    });
  }

  async refresh() {
    const r = await exec("ls", ["-t", this.dir]); // newest first
    this.names = r.stdout.split("\n").filter((n) => n.endsWith(".md"));
  }

  async load(name) {
    const text = (await readTextFile(`${this.dir}/${name}`)) ?? "";
    this.name = name; this.saved = text; this.text = text; this.editing = false;
    this.editor.set_value(text);
    this.title.set_value(stem(name));
  }

  // Runs fn after the operations queued before it and after any save in flight, then saves what was typed meanwhile.
  queue(cx, fn) {
    const prev = this.busy;
    const done = (async () => {
      await prev;
      try { await this.writing; this.error = null; await fn(); } catch (e) { this.error = String(e.message ?? e); }
    })();
    this.busy = done;
    cx.spawn(async (cx) => { await done; this.save(cx); cx.notify(); });
  }

  // Saves the latest text; keystrokes during a write are picked up by the loop, so writes never overlap.
  save(cx) {
    // Nothing to write: the async body below would clear `writing` before it is assigned, leaving it stuck.
    if (!this.name || this.writing || this.renaming || this.text === this.saved) { cx.notify(); return; }
    this.writing = (async () => {
      try {
        while (this.text !== this.saved) {
          const text = this.text;
          await writeTextFile(`${this.dir}/${this.name}`, text, this.saved);
          this.saved = text;
        }
        this.error = null;
      } catch (e) { this.error = `Not saved: ${e.message ?? e}. The file changed on disk; reopen the page.`; this.saved = this.text; }
      finally { this.writing = null; cx.notify(); }
    })();
    cx.notify();
  }

  // Renames the open page's file to its title, if the title changed. A clash or a failed move puts
  // the old title back and shows why; it never overwrites another page.
  async applyTitle() {
    const from = this.name;
    if (!from) return;
    const to = noteFile(this.title.value());
    if (!to || to === from) { this.title.set_value(stem(from)); return; }
    await this.refresh();
    if (this.names.some((n) => n !== from && n.toLowerCase() === to.toLowerCase())) {
      this.title.set_value(stem(from));
      this.error = `A page named "${stem(to)}" already exists.`;
      return;
    }
    this.renaming = true; // hold new saves: they'd write to the old path
    try {
      await this.writing;
      const src = `${this.dir}/${from}`, dst = `${this.dir}/${to}`;
      // -n: never overwrite a page made since the check above. A case-only rename is the same
      // file on macOS, which -n would skip, and no other page can have that name.
      const caseOnly = from.toLowerCase() === to.toLowerCase();
      const r = await exec("mv", caseOnly ? [src, dst] : ["-n", src, dst]);
      // Some mv -n exit 0 when they skip: the old file still there means it did.
      const skipped = r.code === 0 && !caseOnly && (await exec("test", ["-e", src])).code === 0;
      if (r.code !== 0 || skipped) {
        this.title.set_value(stem(from));
        this.error = skipped ? `A page named "${stem(to)}" already exists.` : `Not renamed: ${r.stderr.trim() || `mv exited ${r.code}`}`;
        return;
      }
      this.name = to;
      this.title.set_value(stem(to));
      const p = pins();
      if (p.includes(from)) setShared(PINS, p.map((n) => (n === from ? to : n)));
    } finally {
      this.renaming = false;
      await this.refresh();
    }
  }

  open(name, cx) {
    if (name === this.name) return;
    this.queue(cx, async () => {
      await this.applyTitle(); // a title typed but not yet left still renames the page it belongs to
      await this.load(name);
      this.h.focus(); // off the text and title, so the new page shows formatted
    });
  }

  create(cx) {
    this.queue(cx, async () => {
      await this.applyTitle();
      await this.refresh();
      const name = freshName(this.names);
      await writeTextFile(`${this.dir}/${name}`, "", null);
      await this.refresh();
      await this.load(name);
      this.search.set_value(""); this.query = ""; // so the new page shows in the list
      this.title.focus();
      this.title.set_selected_range({ start: 0, end: stem(name).length }); // typing replaces "Untitled"
    });
  }

  edit(cx) {
    if (!this.name) return;
    this.editing = true;
    this.editor.focus();
    cx.notify();
  }

  togglePin() {
    const p = pins();
    setShared(PINS, p.includes(this.name) ? p.filter((n) => n !== this.name) : [...p, this.name]);
  }

  // Pinned pages first, then the rest newest first, both narrowed by the search.
  visible() {
    const q = this.query.trim().toLowerCase();
    const match = (n) => !q || stem(n).toLowerCase().includes(q);
    const pinned = pins().filter((n) => this.names.includes(n));
    const p = pinned.filter(match), rest = this.names.filter((n) => !pinned.includes(n) && match(n));
    return { pinned: p, rest, all: [...p, ...rest] };
  }

  key(e, cx) {
    const m = e.modifiers;
    if (e.key === "escape") this.h.focus(); // leave the title or the text; the page shows formatted again
    else if (e.key === "\\" && (m.platform || m.control) && !m.alt && !m.shift) this.listShown = !this.listShown;
    else return;
    cx.stop_propagation();
    cx.notify();
  }

  render() {
    const t = theme(), w = window(), mac = w?.platform === "macos", lights = mac && !w?.fullscreen;
    const stop = (_e, cx) => cx.stop_propagation();
    const status = this.error ?? (!this.name ? "" : this.writing || this.text !== this.saved ? "Saving..." : "Saved");
    const pinned = this.name != null && pins().includes(this.name);
    const { pinned: pinnedNames, rest } = this.visible();
    const iconButton = (id, icon, tip, onClick) => div().id(id).size(28).flex_none().flex().items_center().justify_center().rounded(6)
      .text_color(t.muted).cursor_pointer().hover((s) => s.bg(t.hover).text_color(t.foreground)).tooltip(tip)
      .on_mouse_down("left", stop).on_click(onClick).child(svg(`mods/workspace-chrome/${icon}.svg`).size(15));
    const section = (label) => div().px(8).pt(14).pb(4).text_size(11).text_color(t.muted).child(label);
    const row = (n, prefix, i) => div().id(`${prefix}-${i}`).px(8).py(5).rounded(6).truncate().text_size(13).cursor_pointer()
      .when(n === this.name, (el) => el.bg(t.selected)).hover((s) => s.bg(t.hover)).tooltip(stem(n))
      .on_mouse_down("left", stop).on_click((_e, cx) => this.open(n, cx)).child(stem(n));
    const hint = (text) => div().px(8).pt(10).text_size(11).text_color(t.muted).child(text);

    const list = v_flex().id("notes-list").w(220).flex_none().h_full().overflow_y_scrollbar()
      .bg(t.chrome).border_r(1).border_color(t.border).p(8).gap(1)
      .child(div().h(28).pl(lights ? 20 : 8).flex().items_center().font_semibold().child("Notes"))
      .child(h_flex().h(30).px(8).mt(6).gap(6).items_center().rounded(6).border(1).border_color(t.border).cursor_text()
        .on_mouse_down("left", stop)
        .child(svg("mods/workspace-chrome/search.svg").size(13).text_color(t.muted))
        .child(Input.new(this.search).flex_1().min_w(0).h_full().text_size(12).text_color(t.foreground)))
      .child(h_flex().id("notes-new").h(30).px(8).mt(4).gap(6).items_center().rounded(6).text_size(13).text_color(t.muted)
        .cursor_pointer().hover((s) => s.bg(t.hover).text_color(t.foreground))
        .on_mouse_down("left", stop).on_click((_e, cx) => this.create(cx))
        .child(svg("mods/workspace-chrome/plus.svg").size(13)).child("New page"))
      .when(pinnedNames.length > 0, (el) => el.child(section("Pinned")).children(pinnedNames.map((n, i) => row(n, "note-pin", i))))
      .when(pinnedNames.length > 0 && rest.length > 0, (el) => el.child(section("Pages")))
      .when(pinnedNames.length === 0 && rest.length > 0, (el) => el.child(div().h(8)))
      .children(rest.map((n, i) => row(n, "note", i)))
      .when(this.ready && this.names.length === 0, (el) => el.child(hint("No pages yet.")))
      .when(this.names.length > 0 && pinnedNames.length + rest.length === 0, (el) => el.child(hint("No page matches.")));

    const bar = h_flex().h(40).flex_none().pr(10).pl(!this.listShown && lights ? 20 : 10).gap(8).items_center()
      .child(iconButton("notes-toggle", "panel-left", `${this.listShown ? "Hide" : "Show"} pages (${mac ? "⌘\\" : "Ctrl+\\"})`,
        (_e, cx) => { this.listShown = !this.listShown; cx.notify(); }))
      .child(div().flex_1())
      .child(div().text_size(11).text_color(this.error ? t.ansi1 : t.muted).truncate().child(status))
      .when(this.name != null, (el) => el.child(iconButton("notes-pin", pinned ? "pin-off" : "pin", pinned ? "Unpin" : "Pin to the top",
        (_e, cx) => { this.togglePin(); cx.notify(); })));

    const preview = this.text
      ? TextView.markdown("notes-markdown", this.text)
      : div().text_color(t.muted).child("Empty page. Click to write.");
    const page = !this.name
      ? div().flex_1().flex().items_center().justify_center().text_color(t.muted)
        .child(this.ready ? "Pick a page, or make one with New page." : "Loading...")
      : v_flex().flex_1().min_h(0).w_full().max_w(720).mx_auto().px(32).pt(16).gap(4)
        .child(div().id("notes-title").h(48).flex_none().flex().items_center().cursor_text().on_mouse_down("left", stop)
          .child(Input.new(this.title).flex_1().h_full().text_size(30).font_bold().text_color(t.foreground)))
        .child(div().id("notes-body").relative().flex_1().min_h(0).mb(24).text_size(15)
          .child(div().id("notes-editor").size_full().pt(8).cursor_text().on_mouse_down("left", stop)
            .child(Textarea.new(this.editor).size_full().text_size(15).text_color(t.foreground)))
          // Formatted until clicked; clicking (or Enter in the title) moves the keyboard into the text.
          .when(!this.editing, (el) => el.child(div().id("notes-preview").absolute().inset_0().pt(8).bg(t.background)
            .overflow_y_scroll().cursor_text().on_mouse_down("left", stop).on_click((_e, cx) => this.edit(cx))
            .child(preview))));

    return h_flex().id("notes").track_focus(this.h).on_key_down((e, cx) => this.key(e, cx))
      .size_full().bg(t.background).text_color(t.foreground)
      .when(this.listShown, (el) => el.child(list))
      .child(v_flex().flex_1().min_w(0).h_full().child(bar).child(page));
  }
}
