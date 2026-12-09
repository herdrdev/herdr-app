// Personal: the ticket panel on the right of the page. A fresh instance for each ticket opened (see
// the view contract at the top of main.js). Title, description and due show the saved value until
// clicked, then edit it as text; Enter or leaving saves. The rest are chips: one click, one change.
import { div } from "gpui-kit";
import { h_flex, v_flex, Input, InputState, Textarea, TextareaState, TextView } from "gpui-base";
import { appHome, exec, run, spaces, window } from "herdr";
import { STATUSES, STATUS_NAMES, PRIORITIES, addDays, findTicket, findSprint, activeSprint, planningSprint } from "./store.js";
import { tint, labelColor, statusColor, priorityColor, pill, sectionLabel, errorLine, shortDate, ago, progressBar } from "./ui.js";

const POINTS = [null, 1, 2, 3, 5, 8, 13];
const stop = (_e, cx) => cx.stop_propagation();

function openUrl(url) {
  const p = window()?.platform;
  const [cmd, args] = p === "macos" ? ["open", [url]] : p === "windows" ? ["cmd", ["/c", "start", "", url]] : ["xdg-open", [url]];
  exec(cmd, args).catch(() => null);
}

/** What a pasted link is: a web address (a GitHub pull request: "pr"), a folder (a worktree), else a space's name. */
export function linkKind(ref) {
  if (/^https?:\/\/\S+\/pull\/\d+/.test(ref) || /^[\w.-]+\/[\w.-]+#\d+$/.test(ref)) return "pr";
  if (/^https?:\/\//.test(ref)) return "url";
  if (/^[~/]/.test(ref)) return "worktree";
  return "space";
}

/** The web address of a url or pr link, or null. "owner/repo#12" is a GitHub pull request. */
function linkUrl(l) {
  if (/^https?:\/\//.test(l.ref)) return l.ref;
  const m = l.kind === "pr" ? l.ref.match(/^([\w.-]+\/[\w.-]+)#(\d+)$/) : null;
  return m ? `https://github.com/${m[1]}/pull/${m[2]}` : null;
}

/** What clicking a link does, or null when it can't be opened (it then shows as plain text). */
function linkAction(l) {
  const url = linkUrl(l);
  if (url) return () => openUrl(url);
  const list = spaces();
  const space = l.kind === "worktree"
    ? list.find((s) => s.folder === l.ref || s.folder === l.ref.replace(/\/+$/, ""))
    : l.kind === "space" ? list.find((s) => s.id === l.ref || s.name === l.ref) : null;
  const show = () => run("layout.select", { stack: "screens", child: "workspace" });
  if (space) return () => { run("space.select", { id: space.id }); show(); };
  if (l.kind === "worktree" && l.ref) return () => { run("space.new", { folder: l.ref }); show(); };
  return null;
}

// A text that edits in place: the saved value shows until clicked; Enter (one line) or leaving saves.
class Field {
  constructor(placeholder, multiline, onSave) {
    this.state = multiline ? TextareaState.new({ placeholder }) : InputState.new({ placeholder });
    this.editing = false;
    this.state.on("focus", (_e, cx) => { this.editing = true; cx.notify(); });
    this.state.on("blur", (_e, cx) => this.done(cx));
    if (!multiline) this.state.on("submit", (_e, cx) => { this.done(cx); this.state.blur(); });
    this.onSave = onSave;
  }

  edit(value) {
    this.state.set_value(value ?? "");
    this.editing = true;
    this.state.focus();
  }

  done(cx) {
    if (!this.editing || this.released) return;
    this.editing = false;
    this.onSave(this.state.value());
    cx.notify();
  }

  // Saves a pending edit, then frees the state. editing is false before release, so a late blur
  // can't save again (and done() checks released besides).
  release() {
    if (this.released) return;
    if (this.editing) { this.editing = false; this.onSave(this.state.value()); }
    this.released = true;
    this.state.release();
  }
}

export default class Ticket {
  init(ctx, cx) {
    this.key = ctx.ticketKey;
    this.isNew = ctx.isNew;
    this.actions = ctx.actions;
    this.confirmDelete = false;
    this.error = null;
    const a = this.actions, key = this.key;

    this.title = new Field("Untitled", false, (v) => {
      const tk = this.ticket();
      if (tk && v.trim() !== tk.title) a.updateTicket(key, { title: v.trim() });
    });
    this.desc = new Field("Write markdown here...", true, (v) => {
      const tk = this.ticket();
      if (tk && v !== tk.description) a.updateTicket(key, { description: v });
    });
    this.due = new Field("YYYY-MM-DD", false, (v) => this.setDue(v.trim()));

    this.check = InputState.new({ placeholder: "Add an item, Enter" });
    this.check.on("submit", (_e, cx) => {
      const v = this.check.value();
      if (v.trim()) { a.addCheck(key, v); this.check.set_value(""); }
      cx.notify();
    });
    this.link = InputState.new({ placeholder: "Add a link: URL, owner/repo#12, folder or space name" });
    this.link.on("submit", (_e, cx) => {
      const ref = this.link.value().trim();
      if (ref) { a.addLink(key, { kind: linkKind(ref), ref, title: "" }); this.link.set_value(""); }
      cx.notify();
    });
    this.comment = InputState.new({ placeholder: "Add a comment, Enter" });
    this.comment.on("submit", (_e, cx) => {
      const v = this.comment.value();
      if (v.trim()) { a.addComment(key, v); this.comment.set_value(""); }
      cx.notify();
    });

    // A new ticket starts with the keyboard in its title.
    if (ctx.isNew) cx.timer.after(50, (cx) => { if (this.disposed) return; this.title.edit(""); cx.notify(); });
  }

  // main.js calls this when it closes or replaces the panel. Pending title/description/due edits
  // are saved first; then a "+ New ticket" left untitled and untouched is deleted.
  dispose(ctx) {
    if (this.disposed) return;
    this.disposed = true;
    if (ctx) this.data = ctx.data;
    for (const f of [this.title, this.desc, this.due]) f.release();
    for (const s of [this.check, this.link, this.comment]) s.release();
    const tk = this.isNew ? this.ticket() : null;
    if (tk && !tk.title && !tk.description && !tk.checklist.length && !tk.links.length && !tk.activity.some((e) => e.comment)
      && !tk.due && tk.points == null && !tk.label && tk.status === "todo") this.actions.deleteTicket(tk.key);
  }

  ticket() {
    return this.data ? findTicket(this.data, this.key) : null;
  }

  setDue(v) {
    const tk = this.ticket();
    if (!tk) return;
    if (v && !/^\d{4}-\d{2}-\d{2}$/.test(v)) { this.error = "Due date: use YYYY-MM-DD."; return; }
    this.error = null;
    const due = v || null;
    if (due !== tk.due) this.actions.updateTicket(this.key, { due });
  }

  // Backlog, icebox, the planning sprint or the active one.
  moveTo(tk, where) {
    const a = this.actions;
    if (where === "icebox") {
      if (tk.sprint) a.setSprint(tk.key, null);
      if (!tk.icebox) a.updateTicket(tk.key, { icebox: true });
    } else if (where === null) {
      if (tk.sprint) a.setSprint(tk.key, null);
      else if (tk.icebox) a.updateTicket(tk.key, { icebox: false });
    } else a.setSprint(tk.key, where);
  }

  render(ctx, _cx) {
    const { t, data, actions: a } = ctx;
    this.data = data;
    const tk = this.ticket();
    const close = div().id("pt-close").size(24).flex_none().flex().items_center().justify_center().rounded(6)
      .text_color(t.muted).cursor_pointer().hover((s) => s.bg(t.hover).text_color(t.foreground)).tooltip("Close (Esc)")
      .on_mouse_down("left", stop).on_click(() => a.closeTicket()).child("×");
    if (!tk) {
      return v_flex().size_full()
        .child(h_flex().h(40).flex_none().px(12).items_center().child(div().flex_1()).child(close))
        .child(div().flex_1().flex().items_center().justify_center().text_color(t.muted).child(`${this.key ?? "This ticket"} is gone.`));
    }

    const chip = (id, label, on, onClick, color = t.accent) => div().id(id).h(22).px(8).flex().flex_none().items_center().rounded(5)
      .text_size(11.5).border(1).border_color(on ? color : t.border).bg(on ? tint(color, "26") : t.background)
      .text_color(on ? t.foreground : t.muted)
      .when(Boolean(onClick), (el) => el.cursor_pointer().hover((s) => s.bg(t.hover).text_color(t.foreground))
        .on_mouse_down("left", stop).on_click(onClick))
      .child(label);
    const fieldRow = (label, body) => h_flex().gap(8).items_start().min_w(0)
      .child(div().w(64).flex_none().pt(3).text_size(11.5).text_color(t.muted).child(label))
      .child(h_flex().flex_1().min_w(0).flex_wrap().gap(4).children(body));
    const small = (id, label, tip, onClick) => div().id(id).flex_none().px(6).h(20).flex().items_center().rounded(4)
      .text_size(11).text_color(t.muted).cursor_pointer().hover((s) => s.bg(t.hover).text_color(t.foreground))
      .tooltip(tip).on_mouse_down("left", stop).on_click(onClick).child(label);
    // The saved text, until clicked; then the editor that's always laid out under it.
    const inPlace = (id, field, value, editor, shown, height = null) => div().id(id).relative().w_full()
      .when(height != null, (el) => el.h(height))
      .child(div().id(`${id}-editor`).w_full().when(height != null, (el) => el.h_full()).cursor_text().on_mouse_down("left", stop).child(editor))
      .when(!field.editing, (el) => el.child(div().id(`${id}-shown`).absolute().inset_0().bg(t.background).cursor_text()
        .when(height != null, (el) => el.overflow_y_scroll())
        .on_mouse_down("left", stop).on_click((_e, cx) => { field.edit(value); cx.notify(); })
        .child(shown)));

    // ---- fields
    const plan = planningSprint(data), active = activeSprint(data), own = tk.sprint ? findSprint(data, tk.sprint) : null;
    const where = [["backlog", "Backlog", !tk.sprint && !tk.icebox, null], ["icebox", "Icebox", !tk.sprint && tk.icebox, "icebox"]];
    if (active) where.push([active.id, active.name, tk.sprint === active.id, active.id]);
    if (plan) where.push([plan.id, `${plan.name} (planning)`, tk.sprint === plan.id, plan.id]);
    const sprintChips = where.map(([id, label, on, to]) => chip(`pt-sp-${id}`, label, on, on ? null : () => this.moveTo(tk, to)));
    if (own && own.state === "done") sprintChips.push(chip(`pt-sp-${own.id}`, `${own.name} (done)`, true, null));
    else if (tk.sprint && !own) sprintChips.push(chip("pt-sp-missing", `${tk.sprint} (missing)`, true, null, t.ansi1));
    const labels = data.config.labels.map((l) => l.name);
    if (tk.label && !labels.includes(tk.label)) labels.push(tk.label);

    const fields = v_flex().gap(8)
      .child(fieldRow("Status", STATUSES.map((s) => chip(`pt-st-${s}`, STATUS_NAMES[s], tk.status === s,
        tk.status === s ? null : () => a.setStatus(tk.key, s), statusColor(t, s)))))
      .child(fieldRow("Sprint", sprintChips))
      .child(fieldRow("Priority", PRIORITIES.map((p) => chip(`pt-pr-${p}`, p, tk.priority === p,
        tk.priority === p ? null : () => a.updateTicket(tk.key, { priority: p }), priorityColor(t, p)))))
      .child(fieldRow("Points", POINTS.map((n) => chip(`pt-pts-${n ?? "none"}`, n == null ? "–" : String(n), tk.points === n,
        tk.points === n ? null : () => a.updateTicket(tk.key, { points: n })))))
      .child(fieldRow("Label", [chip("pt-lb-none", "none", !tk.label, tk.label ? () => a.updateTicket(tk.key, { label: null }) : null),
        ...labels.map((name, i) => chip(`pt-lb-${i}`, name, tk.label === name,
          tk.label === name ? null : () => a.updateTicket(tk.key, { label: name }), labelColor(t, name)))]))
      .child(fieldRow("Due", [
        div().w(110).h(22).child(inPlace("pt-due", this.due, tk.due ?? "",
          Input.new(this.due.state).h(22).text_size(11.5).text_color(t.foreground),
          div().h(22).flex().items_center().px(2).text_size(11.5)
            .text_color(tk.due && tk.due < ctx.today && tk.status !== "done" ? t.ansi1 : tk.due ? t.foreground : t.muted)
            .child(tk.due ? `${shortDate(tk.due)} (${tk.due})` : "none"))),
        small("pt-due-today", "Today", "Due today", () => this.setDue(ctx.today)),
        small("pt-due-week", "+7d", "Due in a week", () => this.setDue(addDays(ctx.today, 7))),
        ...(tk.due ? [small("pt-due-clear", "Clear", "No due date", () => this.setDue(""))] : []),
      ]));

    // ---- description
    const description = inPlace("pt-desc", this.desc, tk.description,
      Textarea.new(this.desc.state).size_full().text_size(13).text_color(t.foreground),
      tk.description ? TextView.markdown("pt-desc-md", tk.description) : div().text_color(t.muted).child("No description. Click to write."),
      200);

    // ---- checklist
    const doneChecks = tk.checklist.filter((c) => c.done).length;
    const checklist = v_flex().gap(2)
      .when(tk.checklist.length > 0, (el) => el.child(div().pb(4).child(progressBar(t, [{ value: doneChecks, color: t.ansi2 }], tk.checklist.length, 4))))
      .children(tk.checklist.map((c, i) => h_flex().id(`pt-ck-${i}`).gap(8).min_h(24).px(4).items_center().rounded(5).hover((s) => s.bg(t.hover))
        .child(div().id(`pt-ck-box-${i}`).size(14).flex_none().flex().items_center().justify_center().rounded(3).border(1)
          .border_color(c.done ? t.ansi2 : t.border).bg(c.done ? t.ansi2 : t.background)
          .text_size(10).text_color(t.background).cursor_pointer()
          .on_mouse_down("left", stop).on_click(() => a.toggleCheck(tk.key, i)).child(c.done ? "✓" : ""))
        .child(div().flex_1().min_w(0).text_size(12.5).text_color(c.done ? t.muted : t.foreground).when(c.done, (el) => el.line_through()).child(c.text))
        .child(small(`pt-ck-rm-${i}`, "×", "Remove", () => a.removeCheck(tk.key, i)))))
      .child(inputBox(t, "pt-ck-add", this.check));

    // ---- links
    const links = v_flex().gap(4)
      .children(tk.links.map((l, i) => {
        const act = linkAction(l);
        return h_flex().id(`pt-ln-${i}`).gap(8).min_w(0).px(8).py(5).rounded(6).border(1).border_color(t.border).items_center()
          .when(Boolean(act), (el) => el.cursor_pointer().hover((s) => s.bg(t.hover)).on_click(act).tooltip(`Open ${l.ref}`))
          .child(div().w(52).flex_none().text_size(10).font_semibold().text_color(t.muted).child(l.kind.toUpperCase()))
          .child(v_flex().flex_1().min_w(0)
            .child(div().text_size(12.5).truncate().text_color(act ? t.foreground : t.muted).child(l.title || l.ref))
            .when(Boolean(l.title) && l.title !== l.ref, (el) => el.child(div().text_size(11).truncate().text_color(t.muted).child(l.ref))))
          .child(small(`pt-ln-rm-${i}`, "×", "Remove link", () => a.removeLink(tk.key, i)));
      }))
      .child(inputBox(t, "pt-ln-add", this.link));

    // ---- activity, newest first
    const activity = v_flex().gap(6)
      .child(inputBox(t, "pt-cm-add", this.comment))
      .children([...tk.activity].reverse().map((e, i) => h_flex().id(`pt-act-${i}`).gap(8).items_start().min_w(0)
        .child(div().w(38).flex_none().pt(1).text_size(10.5).font_medium().text_color(e.by === "agent" ? t.ansi5 ?? t.accent : t.accent).child(e.by))
        .child(div().flex_1().min_w(0).text_size(12).text_color(e.comment ? t.foreground : t.muted)
          .when(Boolean(e.comment), (el) => el.px(8).py(4).rounded(6).bg(t.hover))
          .child(e.what))
        .child(div().flex_none().pt(1).text_size(10.5).text_color(t.dim ?? t.muted).tooltip(e.at).child(ago(e.at)))));

    const header = h_flex().h(40).flex_none().px(12).gap(8).items_center().border_b(1).border_color(t.border)
      .child(div().text_size(12).font_semibold().text_color(t.muted).child(tk.key))
      .child(pill(t, STATUS_NAMES[tk.status], statusColor(t, tk.status)))
      .when(ctx.isNew && this.key === ctx.ticketKey, (el) => el.child(pill(t, "new", t.accent)))
      .child(div().flex_1())
      .child(this.confirmDelete
        ? h_flex().gap(4).items_center()
          .child(div().text_size(11).text_color(t.ansi1).child("Delete?"))
          .child(small("pt-del-yes", "Yes", "Delete this ticket and its file", () => { a.deleteTicket(tk.key); a.closeTicket(); }))
          .child(small("pt-del-no", "No", "Keep it", () => { this.confirmDelete = false; a.notify(); }))
        : small("pt-del", "Delete", "Delete this ticket", () => { this.confirmDelete = true; a.notify(); }))
      .child(close);

    const body = v_flex().id("pt-body").flex_1().min_h(0).overflow_y_scrollbar().px(16).py(14).gap(14)
      .child(inPlace("pt-title", this.title, tk.title,
        Input.new(this.title.state).h(34).text_size(18).font_semibold().text_color(t.foreground),
        div().h(34).flex().items_center().text_size(18).font_semibold().truncate()
          .text_color(tk.title ? t.foreground : t.muted).child(tk.title || "Untitled")))
      .when(Boolean(this.error), (el) => el.child(errorLine(t, this.error)))
      .child(fields)
      .child(v_flex().child(sectionLabel(t, "Description")).child(description))
      .child(v_flex().child(sectionLabel(t, tk.checklist.length ? `Checklist ${doneChecks}/${tk.checklist.length}` : "Checklist")).child(checklist))
      .child(v_flex().child(sectionLabel(t, "Links")).child(links))
      .child(v_flex().child(sectionLabel(t, "Activity")).child(activity))
      .child(div().pt(6).text_size(10.5).text_color(t.dim ?? t.muted).truncate().tooltip("The ticket's file; agents may edit it too")
        .child(`${appHome()}/personal/tickets/${tk.key}.json`));

    return v_flex().id("pt").size_full().min_h(0).child(header).child(body);
  }
}

function inputBox(t, id, state) {
  return h_flex().id(id).h(28).px(8).mt(4).items_center().rounded(6).border(1).border_color(t.border).cursor_text()
    .on_mouse_down("left", stop)
    .child(Input.new(state).flex_1().min_w(0).h_full().text_size(12).text_color(t.foreground));
}
