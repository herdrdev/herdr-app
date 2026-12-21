import { div, svg } from "gpui-kit";
import { v_flex, h_flex, InputState, Input, Popup } from "gpui-base";
import { MONO } from "../ui.js";
import { hc, exec, run, updates, settings, shared, shells, openOverlay, window } from "herdr";

async function herdCommand(args) {
  const r = await hc(["--json", ...args]);
  let value;
  try { value = JSON.parse(r.stdout || r.stderr); } catch {}
  if (r.code === 0 && value) return value;
  throw Object.assign(new Error(value?.error?.message ?? (r.stderr || r.stdout || "Herdr core didn't answer.").trim()),
    { kind: value?.error?.kind });
}

function accessLabel(member) {
  return member.outbound === "everyone" && !member.expires_at ? "Full access" : "Limited access";
}

function herdAddAction(status) {
  if (!status || status.error || status.equivocated || ["removed", "equivocated"].includes(status.sync_state)) return null;
  if (status.joined === false) return "setup";
  if (status.joined && status.admin && status.sync_state === "connected" && !["cut", "expired"].includes(status.relay_state)) return "invite";
  return null;
}

export const herdEnabled = () => Boolean(shared("herd.enabled"));

export const herdPage = {
  initHerd() {
    this.machineList = null;
    this.machineBusy = {};
    this.machineResults = {};
    this.wslDistros = [];
    this.renameInput = InputState.new();
    this.renameInput.on("focus", (_e, cx) => { this.renameFocused = true; cx.notify(); });
    this.renameInput.on("blur", (_e, cx) => { this.renameFocused = false; cx.notify(); });
    this.renameInput.on("change", (_e, cx) => {
      if (this.machineEdit?.action === "rename") this.machineEdit.name = this.renameInput.value();
      cx.notify();
    });
    this.renameInput.on("submit", (_e, cx) => {
      const edit = this.machineEdit;
      if (edit?.action === "rename") this.machineAction(edit.machine, "rename", cx, edit.name);
    });
  },

  enterHerd(cx) {
    cx.spawn(async (cx) => {
      await Promise.all([this.loadMachines(), window()?.platform === "windows" && this.loadWsl()]);
      cx.notify();
    });
    this.machinePoll = cx.timer.every(3000, (cx) => {
      if (this.section !== "machines" || !window()?.visible || this.herdBusy || Object.keys(this.machineBusy).length) return;
      cx.spawn(async (cx) => {
        await this.loadMachines();
        cx.notify();
      });
    });
  },

  leaveHerd() {
    this.machinePoll?.cancel();
    this.machinePoll = null;
    this.copyReset?.cancel();
    this.copyReset = null;
    this.copied = null;
  },

  cancelHerdEdit() {
    if (!this.machineEdit && !this.herdConfirm) return false;
    this.machineEdit = null;
    this.herdConfirm = null;
    return true;
  },

  copyHerdText(text, cx) {
    cx.write_to_clipboard(text);
    this.copyReset?.cancel();
    this.copied = text;
    this.copyReset = cx.timer.after(1800, (cx) => {
      this.copied = null;
      cx.notify();
    });
    cx.notify();
  },

  openMachineAdd(tab, herdSsh) {
    const { width } = globalThis.window.viewport_size();
    const zoom = settings().zoom;
    this.closeWindow();
    openOverlay({
      mod: "machine-add", kind: "dialog", modal: true,
      width: Math.min(920, Math.max(1, width / zoom - 24)),
      props: { from: "settings", tab, herdSsh },
    });
  },

  loadMachines() {
    if (!this.machineLoad) {
      this.machineLoad = this.readMachines().finally(() => { this.machineLoad = null; });
    }
    return this.machineLoad;
  },

  async readMachines() {
    const herd = herdEnabled() ? herdCommand(["network", "status"]).catch(error => ({ error })) : Promise.resolve(null);
    try {
      const r = await hc(["machine", "ls", "--json"]);
      if (r.code !== 0) throw new Error(r.stderr || r.stdout || "Couldn't read machines.");
      const list = JSON.parse(r.stdout).machines;
      if (!Array.isArray(list)) throw new Error("Couldn't read machines.");
      this.machineList = list;
      this.machineError = null;
    } catch (e) {
      this.machineError = String(e);
    } finally {
      this.herd = await herd;
    }
  },

  async refreshMachines() {
    await this.machineLoad;
    await this.loadMachines();
  },

  async loadWsl() {
    try {
      const w = await exec("wsl.exe", ["--list", "--quiet"]);
      if (w.code !== 0) throw new Error(w.stderr || w.stdout || `wsl.exe exited with ${w.code}`);
      this.wslListError = null;
      this.wslDistros = w.stdout
        .split(/\r?\n/)
        .map((s) => s.replace(/\0/g, "").trim())
        .filter((s, i, all) => s && !["docker-desktop", "docker-desktop-data"].includes(s.toLowerCase()) && all.findIndex((d) => d.toLowerCase() === s.toLowerCase()) === i);
    } catch (e) { this.wslListError = `Couldn't list WSL distros: ${String(e)}`; }
  },

  machineAction(machine, action, cx, name) {
    if (this.machineBusy[machine]) return;
    if (action === "rename" && (!name?.trim() || name.trim() === machine)) return;
    this.machineBusy[machine] = action;
    delete this.machineResults[machine];
    this.machineEdit = null;
    this.handle.focus();
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        const args = ["machine", action, machine];
        if (action === "rename") args.push(name.trim());
        const r = await hc(args);
        let payload = null;
        try { payload = JSON.parse(r.stdout || r.stderr); } catch {}
        if (r.code !== 0) throw new Error(payload?.error?.message || (r.stderr || r.stdout || "It didn't work.").trim());
        const message = action === "update"
          ? `Updated ${machine}${payload?.version ? ` to hc ${payload.version}` : ""}; its terminals kept running.`
          : action === "rename" ? `Renamed ${machine} to ${name.trim()}.` : `Removed ${machine}; its terminals keep running there.`;
        if (action === "update") this.machineResults[machine] = { message, ok: true };
        else this.machineNotice = message;
      } catch (e) {
        this.machineResults[machine] = { message: String(e), ok: false };
      } finally {
        await this.refreshMachines();
        delete this.machineBusy[machine];
        cx.notify();
      }
    });
  },

  olderCore(remote, local) {
    const parse = (v) => /^(\d+)\.(\d+)\.(\d+)(?:-([^+]+))?(?:\+.*)?$/.exec(v ?? "");
    const a = parse(remote), b = parse(local);
    if (!a || !b) return false;
    for (let i = 1; i <= 3; i++) {
      if (+a[i] !== +b[i]) return +a[i] < +b[i];
    }
    if (!a[4] || !b[4]) return Boolean(a[4] && !b[4]);
    const x = a[4].split("."), y = b[4].split(".");
    for (let i = 0; i < Math.max(x.length, y.length); i++) {
      if (x[i] === y[i]) continue;
      if (x[i] === undefined || y[i] === undefined) return x[i] === undefined;
      const xn = /^\d+$/.test(x[i]), yn = /^\d+$/.test(y[i]);
      return xn && yn ? +x[i] < +y[i] : xn !== yn ? xn : x[i] < y[i];
    }
    return false;
  },

  machineRow(t, m, localVersion) {
    const busy = this.machineBusy[m.name];
    const edit = this.machineEdit?.machine === m.name ? this.machineEdit : null;
    const state = String(m.state ?? "unknown").replace(/[_-]/g, " ");
    const color = ["connected", "online"].includes(m.state) ? t.ansi2 : ["connecting", "reconnecting"].includes(m.state) ? t.working : t.blocked;
    const result = this.machineResults[m.name];
    const members = herdEnabled() ? this.herd?.members ?? [] : [];
    const shadow = m.shadows_network && members.find(member => member.name === m.shadows_network);
    const controls = h_flex().max_w_full().flex_wrap().gap(6).items_center();
    if (busy) controls.child(svg("mods/workspace-chrome/spinner.svg").size(12).text_color(t.working).spin(900)).child(div().text_size(12).text_color(t.muted).child(busy === "update" ? "Updating…" : busy === "rename" ? "Renaming…" : "Removing…"));
    else {
      if (shadow) {
        if (!this.herdBusy) controls.child(this.button(t, `st-switch-${m.name}`, "Switch to herd", (_e, cx) => {
          this.herdAction(["machine", "rm", "--ssh", m.name], cx, "ssh:" + m.name);
        }));
      } else if (herdEnabled() && this.herd?.admin && !members.some(member => member.name === m.name)) {
        controls.child(this.button(t, `st-add-herd-${m.name}`, "Add to herd", () => this.openMachineAdd("invite", {
          name: m.name, target: m.target, existing: true,
        })));
      }
      if (this.olderCore(m.version, localVersion)) controls.child(this.button(t, `st-m-update-${m.name}`, "Update", (_e, cx) => this.machineAction(m.name, "update", cx)));
      for (const [action, label] of [["rename", "Rename"], ["rm", "Remove"]]) {
        if (action === "rm" && (shadow || edit?.action === "rm")) continue;
        controls.child(this.button(t, `st-m-${action}-${m.name}`, label, (_e, cx) => {
          this.machineEdit = { machine: m.name, action, name: m.name };
          if (action === "rename") {
            this.renameInput.set_value(m.name);
            this.renameInput.set_selected_range({ start: 0, end: encodeURIComponent(m.name).replace(/%[0-9A-F]{2}/g, "_").length });
            this.renameFocused = true;
            this.renameInput.focus();
          }
          cx.notify();
        }, action === "rm" ? "danger" : "secondary"));
      }
    }
    const row = v_flex().w_full().min_h(54).px(16).py(12).gap(8)
      .child(h_flex().gap(12).items_center().flex_wrap()
        .child(this.iconBox(t, "server"))
        .child(v_flex().flex_grow(1).flex_basis(130).min_w(0).gap(3)
          .child(h_flex().gap(6).items_center()
            .child(div().text_size(13.5).font_medium().text_color(t.foreground).child(m.name))
            .child(this.pill(t, "SSH")))
          .child(div().text_size(12).line_height("17px").text_color(t.muted).child(`${m.target ?? ""}${shadow ? " · Also in your herd" : ""} · ${state} · ${m.version ? `hc ${m.version}` : "hc version unknown"}`)))
        .when(m.keeps_running_after_logout === false, el => el.child(div().id(`st-m-logout-${m.name}`)
          .text_color(t.danger).cursor_pointer().tooltip("Agents stop when you disconnect. Click for the fix.")
          .on_click(() => this.openMachineAdd("ssh")).child("⚠")))
        .child(controls.flex_none())
        .child(div().w(7).h(7).flex_none().rounded(4).bg(color)));
    if (m.state === "needs_login") {
      const command = `hc machine login ${m.name}`;
      row.child(v_flex().gap(5)
        .child(div().text_size(12.5).text_color(t.danger).child("needs a login: run"))
        .child(h_flex().gap(8).items_center()
          .child(div().flex_1().min_w(0).text_size(12.5).font_family(MONO).text_color(t.foreground).child(command))
          .child(this.button(t, `st-m-login-copy-${m.name}`, this.copied === command ? "Copied" : "Copy", (_e, cx) => {
            this.copyHerdText(command, cx);
          }))));
    }
    if (busy === "update") row.child(div().text_size(12.5).text_color(t.dim).child("Copying this computer's herdr-core. Its terminals keep running."));
    if (edit && !busy) {
      const cancelEdit = (_e, cx) => { this.machineEdit = null; this.handle.focus(); cx.notify(); };
      if (edit.action === "rm") row.child(this.confirmStrip(t, `st-m-rm-${m.name}-strip`,
        `Remove ${m.name}? Its terminals keep running there.`, cancelEdit,
        (_e, cx) => this.machineAction(m.name, "rm", cx)));
      else row.child(v_flex().gap(6)
        .child(div().text_size(12).text_color(t.dim).child("New name (addresses using the old name stop working)"))
        .child(h_flex().gap(6).items_center()
          .child(div().flex_1().min_w(0).on_mouse_down("left", (_e, cx) => cx.stop_propagation())
            .child(Input.new(this.renameInput).w_full().h(32).px(10).rounded(7).border_1()
              .border_color(this.renameFocused ? t.accent : t.input).bg(t.rail).text_size(13).text_color(t.foreground)))
          .child(this.button(t, `st-m-cancel-${m.name}`, "Cancel", cancelEdit)).child(this.button(t, `st-m-save-${m.name}`, "Save", (_e, cx) => this.machineAction(m.name, "rename", cx, edit.name)))));
    }
    if (result) row.child(div().text_size(12.5).text_color(result.ok ? t.ansi2 : t.danger).child(result.message));
    const error = this.herdErrors?.["ssh:" + m.name];
    if (error) row.child(this.notice(t, error));
    return row;
  },

  selectWsl(value, cx) {
    const now = this.person.wsl ?? null;
    this.picking = null;
    this.handle.focus();
    if (now === value) {
      cx.notify();
      return;
    }
    // Saved at once: the next start applies it, and Setup installs hc or offers a retry there.
    this.change((p) => {
      if (value === null) delete p.wsl;
      else p.wsl = value;
    }, cx, "wsl");
  },

  wslButton(t) {
    const now = this.person.wsl ?? null;
    const distros = [...this.wslDistros];
    if (now && !distros.includes(now)) distros.unshift(now);
    const choices = [[null, "Windows", "windows"], ...distros.map((d) => [d, `${d} (WSL)`, d])];
    return this.dropdown(t, "wsl", now ? `${now} (WSL)` : "Windows", choices, now, (value, cx) => this.selectWsl(value, cx));
  },

  selectShell(value, cx) {
    const now = this.person.shell ?? null;
    this.picking = null;
    this.handle.focus();
    if (now === value) {
      cx.notify();
      return;
    }
    // New tabs and spaces read it at once; terminals already running keep their shell.
    this.change((p) => {
      if (value === null) delete p.shell;
      else p.shell = value;
    }, cx, "shell");
  },

  // Windows, terminals on this computer: the shell new tabs and spaces start.
  shellRows(t) {
    const list = shells().list;
    if (list.length < 2) return [];
    const now = this.person.shell ?? null;
    const choices = [[null, "Automatic", "auto"], ...list.map((s) => [s.id, s.name, s.id])];
    if (now && !list.some((s) => s.id === now)) choices.push([now, `${now} (not found)`, now]);
    const label = choices.find(([value]) => value === now)[1];
    const control = this.dropdown(t, "shell", label, choices, now, (value, cx) => this.selectShell(value, cx));
    return [this.row(t, "New terminals",
      "The shell new tabs and spaces start here. Automatic: PowerShell 7 when installed. Splits keep the shell they split.",
      control, "shell").id("st-shell")];
  },

  // A small select: choices are [value, label, id], the current one checked.
  dropdown(t, key, label, choices, now, select) {
    const open = this.picking === key;
    const trigger = h_flex()
      .id(`st-${key}-button`)
      .min_w(140)
      .px(12)
      .py(5)
      .gap(8)
      .items_center()
      .justify_between()
      .rounded(7)
      .border_1()
      .border_color(open ? t.accent : t.border)
      .bg(t.control)
      .cursor_pointer()
      .hover((s) => s.bg(t.controlHover))
      .child(div().text_size(13).text_color(t.foreground).child(label))
      .child(svg("mods/workspace-chrome/chevron-down.svg").size(12).text_color(t.muted));
    trigger.on_click((_e, cx) => {
      this.picking = open ? null : key;
      if (open) this.handle.focus();
      cx.notify();
    });
    return Popup.new(`st-${key}-popover`, trigger)
      .when(open, (el) => el.content(v_flex()
        .id(`st-${key}-list`)
        .on_mouse_down_out((_e, cx) => { this.picking = null; cx.notify(); })
        .min_w(140)
        .mt(4)
        .p(4)
        .rounded(8)
        .border_1()
        .border_color(t.border)
        .bg(t.card)
        .shadow_md()
        .children(
          choices.map(([value, text, id]) => {
            const on = now === value;
            return h_flex()
              .id(`st-${key}-${id}`)
              .px(10)
              .py(6)
              .gap(12)
              .items_center()
              .justify_between()
              .rounded(6)
              .cursor_pointer()
              .hover((s) => s.bg(t.rowHover))
              .on_click((_e, cx) => select(value, cx))
              .child(div().text_size(13).text_color(on ? t.foreground : t.muted).child(text))
              .when(on, (el) => el.child(svg("mods/workspace-chrome/check.svg").size(12).text_color(t.accent)));
          }),
        )));
  },

  machineHeaderAction(t) {
    if (!herdEnabled()) return this.primaryButton(t, "st-m-add", "+ Add a machine", () => this.openMachineAdd("ssh"));
    const action = herdAddAction(this.herd);
    if (action === "setup") return this.primaryButton(t, "st-herd-setup", "Set up", () => this.openMachineAdd());
    return this.primaryButton(t, "st-herd-invite", "+ Add a machine", () => this.openMachineAdd(action === "invite" ? undefined : "ssh"));
  },

  herdStatus(t) {
    const status = this.herd;
    let title = "Reading herd status…";
    let subtitle = "";
    let color = t.dim;
    let cloud = false;
    let paused = false;
    if (status?.error) {
      const unsupported = ["usage", "unknown_method", "method_not_found"].includes(status.error.kind);
      title = unsupported ? "Update herdr-core" : "Herd status unavailable";
      subtitle = unsupported ? "Install the latest herdr-core to use Your herd." : status.error.message;
    } else if (status?.sync_state === "removed") {
      title = "Removed";
      subtitle = "This computer was removed from the herd and needs a new invite to rejoin.";
      color = t.blocked;
    } else if (status?.equivocated || status?.sync_state === "equivocated") {
      title = "Quarantined";
      subtitle = "Network conflict detected";
      color = t.blocked;
    } else if (status?.joined) {
      if (status.relay_state === "cut" || status.relay_state === "expired") {
        paused = true;
        title = "Relay access paused";
        color = t.working;
        cloud = true;
        subtitle = "Check your account to restore relay access.";
      } else if (status.sync_state === "kx_mismatch") {
        title = "Update needed";
        color = t.working;
        subtitle = "Update herdr-core to sync.";
      } else if (status.sync_state === "connected") {
        title = "Connected";
        color = t.ansi2;
        cloud = status.mode === "hosted";
        const relay = status.relays?.[0]?.replace(/^https?:\/\//, "").replace(/\/$/, "");
        subtitle = cloud ? "Herdr Cloud" : ["Self-hosted", relay].filter(Boolean).join(" · ");
      } else {
        title = "Offline";
        subtitle = "Reconnecting to herd…";
      }
    } else if (status?.joined === false) {
      title = "Set up your herd";
      subtitle = "Connect another computer or your phone.";
    }

    const subRow = h_flex().gap(6).items_center().flex_wrap()
      .when(Boolean(subtitle), el => el.child(div().text_size(12).text_color(t.muted).child(subtitle)))
      .when(cloud, el => el
        .when(Boolean(subtitle), r => r.child(div().text_size(12).text_color(t.dim).child("·")))
        .child(div().id("st-herd-cloud").text_size(12).text_color(t.accent).cursor_pointer()
          .hover(s => s.opacity(0.8)).on_click((_e, cx) => cx.open_url("https://cloud.herdr.dev"))
          .child("cloud.herdr.dev ↗")));
    return v_flex().gap(5).rounded(11).border_1().border_color(paused ? t.working + "60" : t.subtleBorder)
      .bg(t.card)
      .child(h_flex().w_full().px(16).py(14).gap(12).items_center().justify_between()
        .child(h_flex().gap(10).items_center().flex_1().min_w(0)
          .child(div().size(8).flex_none().rounded_full().bg(color))
          .child(v_flex().gap(3).flex_1().min_w(0)
            .child(div().text_size(13.5).font_semibold().text_color(t.foreground).child(title))
            .child(subRow))))
      .when(status?.joined && !status.admin, el => el.child(div().px(16).pb(12).text_size(12).text_color(t.muted).child("Limited access · only herd admins can invite devices and manage access.")));
  },

  herdAction(args, cx, key) {
    if (this.herdBusy) return;
    const errors = this.herdErrors ??= {};
    delete errors[key];
    this.herdBusy = true;
    cx.notify();
    cx.spawn(async cx => {
      try {
        await herdCommand(args);
        await this.refreshMachines();
        if (args[1] === "rm" && !args.includes("--ssh") && this.stack?.at(-1)?.key === args[2]) this.popPage(cx);
      } catch (error) {
        errors[key] = error.message;
      } finally {
        this.herdBusy = false;
        cx.notify();
      }
    });
  },

  memberRow(t, member, machines, device = false) {
    const machine = machines.find(m => m.key === member.key || m.shadows_network === member.name);
    const online = ["connected", "online"].includes(machine?.state) || Boolean(device && member.core_id);
    const limited = member.outbound !== "everyone" || Boolean(member.expires_at);
    const status = member.blocked ? "Blocked" : online ? "Online" : "Offline";
    return h_flex().id("st-device-" + member.key).w_full().min_h(44).px(14).py(9).gap(10).items_center()
      .cursor_pointer().hover(s => s.bg(t.rowHover))
      .on_click((_e, cx) => {
        this.pushDevice(member, cx);
      })
      .child(this.iconBox(t, device ? "smartphone" : "server"))
      .child(v_flex().flex_1().min_w(0).gap(2)
        .child(h_flex().gap(6).items_center()
          .child(div().min_w(0).truncate().text_size(13).font_medium().text_color(t.foreground).child(member.name))
          .when(limited, el => el.child(this.pill(t, "Limited", "warn"))))
        .child(h_flex().gap(6).items_center().flex_wrap().text_size(11.5).text_color(t.muted)
          .child(device ? accessLabel(member) : "Your herd")
          .when(Boolean(machine?.version), el => el.child(div().font_family(MONO).child("· hc " + machine.version)))))
      .child(h_flex().flex_none().items_center().gap(8)
        .child(div().size(7).rounded_full().bg(member.blocked ? t.blocked : online ? t.ansi2 : t.dim))
        .child(div().text_size(11.5).text_color(t.dim).child(status))
        .child(svg("mods/workspace-chrome/chevron-right.svg").size(14).text_color(t.dim)));
  },

  deviceDetail(t, member) {
    const machines = (this.herd.members ?? []).filter(m => !m.blocked && m.inbound !== "nobody");
    const all = member.outbound === "everyone";
    const limited = !all || Boolean(member.expires_at);
    const scope = new Set((member.outbound ?? "").split(","));
    const selected = machine => all || scope.has(machine.name) || scope.has(machine.key);
    const canChange = this.herd.admin && !this.herdBusy;
    const lastAdmin = member.admin && this.herd.members.filter(m => m.admin && !m.expires_at).length <= 1;
    const key = member.fingerprint ?? member.key;
    const adminKey = "admin:" + member.key;
    const scopeKey = "scope:" + member.key;
    const expiryKey = "expiry:" + member.key;
    const access = (key, args, cx) => this.herdAction(["machine", "access", member.key, ...args], cx, key);
    const error = key => this.herdErrors?.[key];
    const admin = this.toggle(t, "st-device-admin", member.admin, canChange && !lastAdmin && !limited
      ? (_e, cx) => access(adminKey, ["--admin", member.admin ? "off" : "on"], cx) : undefined);
    const accessRows = [
      this.row(t, limited ? "Limited access" : "Full access",
        limited ? "Access can be limited by machine or expiry." : "Every machine, no end", div()),
      this.row(t, "Manage the herd", lastAdmin ? "At least one admin is required." : limited ? "Admins need full access with no expiry." : "", admin),
    ];
    if (error(adminKey)) accessRows.push(div().px(16).py(8).child(this.notice(t, error(adminKey))));
    if (machines.length) {
      const editable = this.herd.admin && !member.admin;
      accessRows.push(v_flex().gap(6).px(16).py(12)
        .child(div().text_size(12).font_medium().text_color(t.muted).child("Can reach these machines"))
        .when(!editable, el => el.child(div().text_size(12).text_color(t.dim)
          .child(machines.filter(selected).map(machine => machine.name).join(", ") || "None")))
        .when(editable, el => el.child(v_flex().children(machines.map(machine => {
          const on = selected(machine);
          return h_flex().id("st-device-scope-" + machine.key).gap(9).items_center()
            .px(8).py(5).rounded(6).text_size(12.5).text_color(t.foreground)
            .when(canChange, row => row.cursor_pointer().hover(s => s.bg(t.rowHover)).on_click((_e, cx) => {
              const keys = machines.filter(other => other.key === machine.key ? !on : selected(other)).map(other => other.key);
              const outbound = keys.length === machines.length ? "everyone" : keys.join(",") || "off";
              access(scopeKey, ["--outbound", outbound], cx);
            }))
            .child(div().size(16).flex_none().rounded(4).flex().justify_center().items_center()
              .bg(on ? t.accent : t.control).border_1().border_color(on ? t.accent : t.border)
              .when(on, box => box.child(svg("mods/workspace-chrome/check.svg").size(11).text_color(t.accent_foreground))))
            .child(machine.name);
        }))))
        .when(Boolean(error(scopeKey)), el => el.child(this.notice(t, error(scopeKey)))));
    }
    if (member.expires_at) {
      const days = Math.max(0, Math.ceil((member.expires_at - Date.now() / 1000) / 86400));
      const expiry = this.herd.admin ? h_flex().gap(6).flex_wrap()
        .child(this.button(t, "st-device-extend", "Extend +7d", canChange ? (_e, cx) => {
          const seconds = Math.max(0, Math.ceil(member.expires_at - Date.now() / 1000)) + 604800;
          access(expiryKey, ["--extend", seconds + "s"], cx);
        } : undefined))
        .child(this.button(t, "st-device-no-expiry", "Remove expiry", canChange
          ? (_e, cx) => access(expiryKey, ["--no-expiry"], cx) : undefined)) : div();
      accessRows.push(this.row(t, days ? "Access ends in " + days + (days === 1 ? " day" : " days") : "Access expired", "", expiry));
      if (error(expiryKey)) accessRows.push(div().px(16).py(8).child(this.notice(t, error(expiryKey))));
    }
    return v_flex().gap(20)
      .child(this.group(t, "Access", accessRows))
      .child(this.group(t, "Key", [this.row(t, "Fingerprint", null, h_flex().gap(8).flex_wrap().items_center()
        .child(div().text_size(12).max_w_full().min_w(0).font_family(MONO).text_color(t.muted).child(key))
        .child(this.button(t, "st-device-copy", this.copied === key ? "Copied" : "Copy",
          (_e, cx) => this.copyHerdText(key, cx))))]))
      .when(this.herd.admin, el => el.child(this.herdDanger(t, "Remove from herd",
        "Remove " + member.name + "? This device will need a new invite to rejoin.",
        ["machine", "rm", member.key])));
  },

  herdDanger(t, title, about, args) {
    const key = "danger:" + args.join(":");
    const confirming = this.herdConfirm === key;
    const error = this.herdErrors?.[key];
    const controls = confirming
      ? this.confirmStrip(t, "st-herd-confirm", null,
          (_e, cx) => { this.herdConfirm = null; cx.notify(); },
          (_e, cx) => {
            if (this.herdConfirm !== key) return;
            this.herdConfirm = null;
            this.herdAction(args, cx, key);
          })
      : this.button(t, "st-herd-danger", title, this.herdBusy
          ? undefined : (_e, cx) => { this.herdConfirm = key; cx.notify(); }, "danger");
    return this.card(t, [
      this.row(t, title, about, controls),
      ...(error ? [div().px(14).py(8).child(this.notice(t, error))] : []),
    ]);
  },

  machines(t) {
    const version = updates().core.version;
    const activeWsl = settings()?.wsl ?? null;
    const selectedWsl = this.person.wsl ?? null;
    const hasWsl = window()?.platform === "windows" && (this.wslDistros.length > 0 || Boolean(selectedWsl) || Boolean(activeWsl));
    const connected = Boolean(version);
    const pendingRestart = hasWsl && selectedWsl !== activeWsl;
    const localAbout = `${activeWsl ? `WSL (${activeWsl}) · ` : ""}${connected || !hasWsl ? "Connected · " : ""}${version ? `hc ${version}` : "hc version unknown"}${pendingRestart ? ` · Restart to switch to ${selectedWsl ?? "Windows"}` : ""}`;
    const restartBtn = this.button(t, "st-wsl-restart", "Restart", () => run("app.restart"));
    const statusDot = div().w(7).h(7).rounded(4).bg(t.ansi2);
    const localControl = hasWsl
      ? h_flex()
          .gap(8)
          .items_center()
          .child(this.wslButton(t))
          .when(pendingRestart, (el) => el.child(restartBtn))
          .when(connected, (el) => el.child(statusDot))
      : statusDot;
    const allMachines = this.machineList ?? [];
    const remote = allMachines.filter(m => !m.temporary && (herdEnabled() || !m.network));
    if (!herdEnabled()) {
      const plainRows = [
        this.row(t, "This computer", localAbout, localControl).id("st-local-machine"),
        ...((hasWsl && this.wslListError) || this.settingsErrors?.wsl ? [this.row(t, "WSL", this.wslListError, div(), "wsl")] : []),
        ...this.shellRows(t),
        ...remote.map(m => this.machineRow(t, m, version)),
      ];
      const needsFooter = !this.machineList || remote.length === 0 || this.machineError || this.machineNotice;
      const plainFooter = v_flex().w_full().min_h(52).px(16).py(12).gap(8).justify_center()
        .when(this.machineList === null && !this.machineError, (el) => el.child(h_flex().gap(8).items_center().child(svg("mods/workspace-chrome/spinner.svg").size(12).text_color(t.working).spin(900)).child(div().text_size(12).text_color(t.muted).child("Reading machines…"))))
        .when(this.machineList && remote.length === 0, (el) => el.child(div().text_size(12).text_color(t.muted).child("No other machines yet.")))
        .when(Boolean(this.machineError), (el) => el.child(div().text_size(12).text_color(t.danger).child(this.machineError)))
        .when(Boolean(this.machineNotice), (el) => el.child(div().text_size(12).text_color(t.ansi2).child(this.machineNotice)));
      return this.group(t, "Machines", needsFooter ? [...plainRows, plainFooter] : plainRows);
    }
    const members = this.herd?.members ?? [];
    const hidden = new Set(allMachines.filter(m => m.temporary).map(m => m.key));
    const ssh = remote.filter(m => !m.network);
    const localRow = h_flex().id("st-local-machine").w_full().min_h(44).px(14).py(9).gap(10).items_center()
      .child(this.iconBox(t, "monitor"))
      .child(v_flex().flex_1().min_w(0).gap(2)
        .child(h_flex().gap(6).items_center()
          .child(div().text_size(13).font_medium().text_color(t.foreground).child(this.herd?.own_name ?? "This computer"))
          .when(Boolean(this.herd?.own_name), el => el.child(this.pill(t, "This computer"))))
        .child(h_flex().gap(6).items_center().flex_wrap().text_size(11.5).text_color(t.muted)
          .when(Boolean(activeWsl), el => el.child("WSL (" + activeWsl + ") ·"))
          .when(connected || !hasWsl, el => el.child("Connected ·"))
          .child(div().font_family(MONO).child(version ? "hc " + version : "hc version unknown"))
          .when(pendingRestart, el => el.child("· Restart to switch to " + (selectedWsl ?? "Windows")))))
      .child(div().flex_none().child(localControl));
    const rows = [
      localRow,
      ...((hasWsl && this.wslListError) || this.settingsErrors?.wsl ? [this.row(t, "WSL", this.wslListError, div(), "wsl")] : []),
      ...this.shellRows(t),
      ...remote.filter(m => m.network && !members.some(member => member.key === m.key)).map(m => this.row(t, m.name, "Your herd", div())),
      ...members.filter(m => !m.is_self && m.inbound !== "nobody" && !m.blocked && !hidden.has(m.key)
        && !ssh.some(s => s.shadows_network === m.name)).map(m => this.memberRow(t, m, remote)),
      ...ssh.map(m => this.machineRow(t, m, version)),
    ];
    const showFooter = (this.machineList === null && !this.machineError)
      || (this.machineList && remote.length === 0)
      || Boolean(this.machineError)
      || Boolean(this.machineNotice);
    const footer = showFooter ? [v_flex().w_full().min_h(44).px(16).py(10).gap(6).justify_center()
      .when(this.machineList === null && !this.machineError, (el) => el.child(h_flex().gap(8).items_center().child(svg("mods/workspace-chrome/spinner.svg").size(12).text_color(t.working).spin(900)).child(div().text_size(12).text_color(t.muted).child("Reading machines…"))))
      .when(this.machineList && remote.length === 0, (el) => el.child(div().text_size(12).text_color(t.muted).child("No other machines yet.")))
      .when(Boolean(this.machineError), (el) => el.child(div().text_size(12).text_color(t.danger).child(this.machineError)))
      .when(Boolean(this.machineNotice), (el) => el.child(div().text_size(12).text_color(t.ansi2).child(this.machineNotice)))] : [];
    const devices = members.filter(m => !m.is_self && m.inbound === "nobody");
    return v_flex().gap(20).child(this.herdStatus(t))
      .child(this.group(t, "Machines", [...rows, ...footer], null, "Shown in your sidebar"))
      .when(devices.length > 0, el => el.child(this.group(t, "Other devices",
        devices.map(m => this.memberRow(t, m, allMachines, true)), null, "Not shown in sidebar")))
      .when(this.herd?.joined, el => el.child(this.herdDanger(t, "Leave this herd",
        "This computer will lose access to your herd and need a new invite to rejoin.", ["network", "leave"])));
  },
};
