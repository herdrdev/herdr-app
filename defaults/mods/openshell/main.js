// NVIDIA OpenShell sandboxes as machines: make one from a role, open its
// agent in a space, stop, start, connect again and delete it; edit the roles
// (image, agent, providers, folders, network) its policy comes from. Herdr
// reaches each sandbox like any machine (`hc machine add --via` over
// OpenShell's ssh entry), so spaces, tabs, files and agent status work as
// usual and the policy applies to everything started there. Opened as a
// dialog (`mod.open openshell`): the palette, and Add machine's OpenShell row.

import { View, div, svg } from "gpui-kit";
import { v_flex, h_flex, InputState, Input, TextareaState, Textarea, TextView } from "gpui-base";
import { exec, hc, appHome, readTextFile, writeTextFile, knownAgents, run, notify, shared, setShared, machines, spaces, theme, props, closeOverlay, checking } from "herdr";
import { PRESETS, ACCESS, LABEL, WORKDIR, lines, words, parseEnv, nameProblem, roleProblems, policyYaml, createArgs, sshHost, connectScript, via, parseSandboxes, actions, withNetwork } from "./openshell.js";

const ROLES = "openshell.roles"; // the roles, edited here
const MADE = "openshell.sandboxes"; // sandbox name -> the role it was made with
const DOCS = "https://docs.nvidia.com/openshell/latest/";
const I = (name) => `mods/workspace-chrome/${name}.svg`;
const roles = () => (Array.isArray(shared(ROLES)) && shared(ROLES).length ? shared(ROLES) : PRESETS);
const made = () => shared(MADE) ?? {};
const forget = (name) => {
  const rest = { ...made() };
  delete rest[name];
  setShared(MADE, rest);
};
// OpenShell's errors come boxed ("Error: × …" over several "│" lines): one plain line.
const why = (r) => (r?.stderr || r?.stdout || "").replace(/[×│╭╰─]/g, " ").replace(/^\s*(Error|`herdr\.exec`):/, "").replace(/\s+/g, " ").trim().slice(0, 400) || "it didn't answer";
const slug = (name, taken) => {
  const base = name.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-+|-+$/g, "").slice(0, 28) || "role";
  let id = base;
  for (let n = 2; taken.includes(id); n++) id = `${base}-${n}`;
  return id;
};

async function save(path, text) {
  await writeTextFile(path, text, await readTextFile(path).catch(() => null));
}

export default class OpenShell extends View {
  init(_props, cx) {
    this.tab = "sandboxes";
    this.status = null; // { ok, version, text, missing }
    this.sandboxes = null;
    this.machines = [];
    this.busy = {}; // sandbox -> what it is doing
    this.errors = {}; // sandbox -> what went wrong
    this.confirm = null; // the sandbox whose Delete was pressed once
    this.creating = null;
    this.createError = null;
    this.roleId = roles()[0].id;
    this.nameInput = InputState.new({ placeholder: "my-sandbox" });
    this.nameInput.on("change", (_e, cx) => { this.createError = null; cx.notify(); });
    this.nameInput.on("submit", (_e, cx) => this.create(cx));
    this.handle = cx.focus_handle();
    this.editRole(roles()[0], cx);
    if (checking()) return;
    this.nameInput.focus();
    cx.spawn(async (cx) => { await this.refresh(); cx.notify(); });
    cx.timer.every(4000, (cx) => {
      if (this.refreshing) return;
      this.refreshing = true;
      cx.spawn(async (cx) => {
        try { await this.refresh(); cx.notify(); } finally { this.refreshing = false; }
      });
    });
  }

  async refresh() {
    const st = await exec("openshell", ["status"], { timeout: 15000 }).catch((e) => ({ code: null, stdout: "", stderr: e.message ?? String(e) }));
    if (st.code === null && !/took longer/.test(st.stderr)) {
      this.status = { ok: false, missing: true };
      this.sandboxes = [];
      return;
    }
    const ok = st.code === 0 && /Status:\s*Connected/.test(st.stdout);
    this.status = { ok, version: /Version:\s*(\S+)/.exec(st.stdout)?.[1] ?? null, text: ok ? "" : why(st) };
    const ls = ok ? await exec("openshell", ["sandbox", "list", "-o", "json", "--selector", `${LABEL}=true`], { timeout: 15000 }).catch(() => null) : null;
    this.sandboxes = parseSandboxes(ls?.stdout ?? "") ?? [];
    const m = await hc(["machine", "ls", "--json"]).catch(() => null);
    try {
      this.machines = m?.code === 0 ? JSON.parse(m.stdout).machines ?? [] : [];
    } catch {
      this.machines = [];
    }
  }

  machine(name) {
    return this.machines.find((m) => m.name === name) ?? null;
  }

  // Herdr's side of a sandbox: OpenShell's ssh entry and the script that connects
  // through it in files, and a machine using them.
  async connect(name) {
    const dir = `${appHome()}/openshell/${name}`;
    const cfg = await exec("openshell", ["sandbox", "ssh-config", name], { timeout: 30000 });
    const host = cfg.code === 0 ? sshHost(cfg.stdout) : null;
    if (!host) throw new Error(`OpenShell gave no ssh entry for ${name}: ${why(cfg)}`);
    await exec("mkdir", ["-p", dir]);
    await save(`${dir}/ssh_config`, cfg.stdout);
    await save(`${dir}/connect`, connectScript(`${dir}/ssh_config`, host));
    if (this.machine(name)) await hc(["machine", "rm", name]);
    const r = await hc(["machine", "add", "--name", name, "--install", "--via", via(`${dir}/connect`), "--json"]);
    if (r.code !== 0) {
      let message = why(r);
      try { message = JSON.parse(r.stdout || r.stderr).error?.message ?? message; } catch {}
      throw new Error(`Herdr couldn't reach ${name}: ${message}`);
    }
  }

  // Phases change on OpenShell's side after create and start return.
  async ready(name, cx, seconds = 180) {
    for (let i = 0; i < seconds / 2; i++) {
      await this.refresh();
      const phase = this.sandboxes.find((s) => s.name === name)?.phase;
      if (phase === "Ready") return;
      if (phase === "Error" || phase === "Completed") throw new Error(`${name} stopped while starting (${phase}). \`openshell logs ${name}\` says why.`);
      await new Promise((done) => cx.timer.after(2000, () => done()));
    }
    throw new Error(`${name} isn't ready after ${seconds} s. \`openshell sandbox get ${name}\` shows where it is.`);
  }

  create(cx) {
    if (this.creating) return;
    const name = this.nameInput.value().trim();
    const role = roles().find((r) => r.id === this.roleId) ?? roles()[0];
    const problem = roleProblems(role)[0];
    this.createError = nameProblem(name, this.sandboxes ?? [], this.machines) ?? (problem ? `Role ${role.name}: ${problem}` : null);
    if (this.createError || !this.status?.ok) return cx.notify();
    this.creating = "Writing the policy";
    cx.notify();
    cx.spawn(async (cx) => {
      const step = (text) => { this.creating = text; cx.notify(); };
      try {
        const dir = `${appHome()}/openshell/${name}`;
        await exec("mkdir", ["-p", dir]);
        await save(`${dir}/policy.yaml`, policyYaml(role, name));
        step(`Creating ${name} from ${role.image} (a new image takes a while to download)`);
        // Kept first: closing the dialog ends this task, and OpenShell still makes the sandbox.
        setShared(MADE, { ...made(), [name]: role });
        const r = await exec("openshell", createArgs(name, role, `${dir}/policy.yaml`), { timeout: 600000 });
        if (r.code !== 0) {
          forget(name);
          throw new Error(`OpenShell didn't create ${name}: ${why(r)}`);
        }
        step(`Waiting for ${name}`);
        await this.ready(name, cx);
        step(`Connecting Herdr to ${name}`);
        await this.connect(name);
        await this.refresh();
        this.nameInput.set_value("");
        step(`Opening ${name}`);
        await this.open(name, cx);
        step(null);
      } catch (e) {
        this.createError = e.message ?? String(e);
        this.creating = null;
        await this.refresh().catch(() => null);
        cx.notify();
      }
    });
  }

  // The app notices a machine a moment after hc added it, then loads its layout:
  // a space opened before that fails.
  async loaded(name, cx, seconds = 20) {
    for (let i = 0; i < seconds * 4; i++) {
      if (machines().some((m) => m.name === name && m.layout === "ready")) return;
      await new Promise((done) => cx.timer.after(250, () => done()));
    }
    throw new Error(`Herdr is still loading ${name}. Wait a moment, then press Open.`);
  }

  // A space on the sandbox with its role's agent, or a shell when the image lacks it.
  async open(name, cx) {
    await this.loaded(name, cx);
    const role = made()[name] ?? roles().find((r) => r.id === this.sandboxes?.find((s) => s.name === name)?.role);
    let argv;
    if (role?.agent) {
      const agents = await knownAgents({ on: name }).catch(() => []);
      const agent = agents.find((a) => a.key === role.agent && a.installed);
      if (agent) argv = agent.run;
      else notify({ title: `${role.agent} isn't installed in ${name}`, body: `The space starts a shell; the + menu lists the agents ${role.image} has.`, level: "warning" });
    }
    run("space.new", { name, machine: name, folder: WORKDIR, ...(argv ? { argv } : {}) });
    closeOverlay(props().overlay);
  }

  act(name, what, cx) {
    if (what === "delete" && this.confirm !== name) {
      this.confirm = name;
      return cx.notify();
    }
    this.confirm = null;
    const doing = { open: "Opening", connect: "Connecting", stop: "Stopping", start: "Starting", delete: "Deleting", network: "Applying network rules" }[what];
    this.busy[name] = doing;
    delete this.errors[name];
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        if (what === "open") await this.open(name, cx);
        if (what === "connect") await this.connect(name);
        if (what === "stop" || what === "start") {
          const r = await exec("openshell", ["sandbox", what, name], { timeout: 300000 });
          if (r.code !== 0) throw new Error(why(r));
        }
        if (what === "network") await this.applyNetwork(name);
        if (what === "delete") await this.remove(name);
      } catch (e) {
        this.errors[name] = e.message ?? String(e);
      }
      delete this.busy[name];
      await this.refresh().catch(() => null);
      cx.notify();
    });
  }

  // Network rules change on a running sandbox; folders and Landlock don't.
  async applyNetwork(name) {
    const was = made()[name];
    if (!was) throw new Error(`Herdr doesn't know which role made ${name}.`);
    const role = withNetwork(was, roles().find((r) => r.id === was.id));
    const problems = roleProblems(role);
    if (problems.length) throw new Error(problems[0]);
    const path = `${appHome()}/openshell/${name}/policy.yaml`;
    await exec("mkdir", ["-p", `${appHome()}/openshell/${name}`]);
    await save(path, policyYaml(role, name));
    const r = await exec("openshell", ["policy", "set", name, "--policy", path, "--wait", "--yes"], { timeout: 120000 });
    if (r.code !== 0) throw new Error(`OpenShell kept the old rules: ${why(r)}`);
    setShared(MADE, { ...made(), [name]: role });
  }

  // The sandbox and everything Herdr kept for it: its spaces, the machine, the files.
  // The machine goes before the sandbox: closing the dialog meanwhile would leave it
  // unreachable, with nothing here to remove it. If OpenShell refuses, Connect adds it again.
  async remove(name) {
    for (const s of spaces().filter((s) => s.machine === name)) run("space.close", { id: s.id, confirmed: true });
    if (this.machine(name)) await hc(["machine", "rm", name]);
    const r = await exec("openshell", ["sandbox", "delete", name], { timeout: 120000 });
    if (r.code !== 0 && !/not found/i.test(r.stderr + r.stdout)) throw new Error(why(r));
    await exec("rm", ["-rf", "--", `${appHome()}/openshell/${name}`]);
    forget(name);
  }

  // The role editor keeps one input state per field, made here, never in render.
  editRole(role, cx) {
    this.releaseForm();
    const changed = (_e, cx) => { this.saved = false; cx.notify(); };
    const input = (value, placeholder) => {
      const s = InputState.new({ value: value ?? "", placeholder });
      s.on("change", changed);
      return s;
    };
    const area = (value, placeholder, rows) => {
      const s = TextareaState.new({ value, placeholder, rows });
      s.on("change", changed);
      return s;
    };
    this.form = {
      id: role?.id ?? null,
      name: input(role?.name, "Role name"),
      image: input(role?.image, "registry/image:tag, with the agent installed"),
      agent: input(role?.agent, "claude, opencode, codex… (empty: a shell)"),
      providers: input((role?.providers ?? []).join(" "), "OpenShell providers, e.g. my-claude"),
      env: area((role?.env ?? []).map(([k, v]) => `${k}=${v}`).join("\n"), "KEY=value, one per line (no secrets)", 2),
      readOnly: area((role?.readOnly ?? []).join("\n"), "/opt/tools, one per line", 2),
      readWrite: area((role?.readWrite ?? []).join("\n"), "/data, one per line", 2),
      strict: role?.strict !== false,
      network: (role?.network ?? []).map((r) => this.rule(r, input)),
    };
    this.formErrors = [];
    this.saved = false;
    this.newInput = input;
    cx?.notify();
  }

  rule(r, input = this.newInput) {
    return {
      name: input(r.name, "name"), host: input(r.host, "api.example.com"), port: input(String(r.port ?? 443), "443"),
      binaries: input((r.binaries ?? []).join(" "), "/usr/bin/agent"), access: r.access ?? "read-only",
    };
  }

  releaseForm() {
    if (!this.form) return;
    const f = this.form;
    for (const s of [f.name, f.image, f.agent, f.providers, f.env, f.readOnly, f.readWrite, ...f.network.flatMap((r) => [r.name, r.host, r.port, r.binaries])]) s.release();
  }

  formRole() {
    const f = this.form;
    return {
      id: f.id ?? slug(f.name.value().trim(), roles().map((r) => r.id)),
      name: f.name.value().trim(), image: f.image.value().trim(), agent: f.agent.value().trim(),
      providers: words(f.providers.value()), env: parseEnv(f.env.value()),
      readOnly: lines(f.readOnly.value()), readWrite: lines(f.readWrite.value()), strict: f.strict,
      network: f.network.map((r) => ({
        name: r.name.value().trim(), host: r.host.value().trim(), port: Number(r.port.value().trim()),
        access: r.access, binaries: words(r.binaries.value()),
      })),
    };
  }

  saveRole(cx) {
    const role = this.formRole();
    this.formErrors = roleProblems(role);
    if (!this.formErrors.length) {
      const all = roles();
      setShared(ROLES, all.some((r) => r.id === role.id) ? all.map((r) => (r.id === role.id ? role : r)) : [...all, role]);
      this.form.id = role.id;
      this.saved = true;
    }
    cx.notify();
  }

  deleteRole(cx) {
    const rest = roles().filter((r) => r.id !== this.form.id);
    if (!rest.length) return;
    setShared(ROLES, rest);
    if (this.roleId === this.form.id) this.roleId = rest[0].id;
    this.editRole(rest[0], cx);
  }

  close() {
    closeOverlay(props().overlay);
  }

  render() {
    const t = theme();
    return v_flex()
      .id("openshell")
      .track_focus(this.handle)
      .on_key_down((e, cx) => { if (e.key === "escape") { this.close(); cx.stop_propagation(); } })
      .w_full().min_h(0).p(18).bg(t.popover).text_color(t.foreground)
      .child(h_flex().items_center()
        .child(div().flex_1().text_size(15).font_semibold().child("OpenShell sandboxes"))
        .child(div().id("os-esc").px(6).py(2).rounded(5).text_size(11).text_color(t.dim).cursor_pointer()
          .hover((s) => s.bg(t.hover).text_color(t.foreground)).on_click(() => this.close()).child("Esc")))
      .child(div().pt(6).text_size(12.8).line_height("19px").text_color(t.muted)
        .child("Agents in an NVIDIA OpenShell sandbox: Herdr opens it like any machine, and its policy decides which folders and hosts they reach."))
      .child(this.statusLine(t))
      .child(h_flex().pt(12).pb(10).gap(6)
        .child(this.chip(t, "os-tab-sandboxes", "Sandboxes", this.tab === "sandboxes", (cx) => { this.tab = "sandboxes"; cx.notify(); }))
        .child(this.chip(t, "os-tab-roles", "Roles", this.tab === "roles", (cx) => { this.tab = "roles"; cx.notify(); })))
      .child(v_flex().id("os-body").max_h(560).min_h(0).flex_shrink(1).overflow_y_scroll()
        .child(this.tab === "roles" ? this.roles(t) : this.sandboxView(t)));
  }

  statusLine(t) {
    const s = this.status;
    if (!s) return div().pt(8).text_size(12).text_color(t.dim).child(checking() ? "" : "Asking OpenShell…");
    if (s.missing) {
      return div().pt(10).text_size(12.5).text_color(t.blocked).child(TextView.markdown("os-missing",
        `The \`openshell\` command isn't installed here. Install NVIDIA OpenShell and start its gateway: [the OpenShell docs](${DOCS}).`).selectable(true));
    }
    if (!s.ok) return div().pt(10).text_size(12.5).text_color(t.blocked).child(`OpenShell's gateway doesn't answer: ${s.text || "run \`openshell status\`"}`);
    return h_flex().pt(8).gap(6).items_center().text_size(12).text_color(t.dim)
      .child(svg(I("circle-check")).size(12).text_color(t.ansi2)).child(`Gateway connected${s.version ? `, OpenShell ${s.version}` : ""}`);
  }

  chip(t, id, label, on, click) {
    return div().id(id).px(10).h(26).flex().items_center().rounded(7).text_size(12).font_medium().cursor_pointer()
      .border_1().border_color(on ? t.accent : t.input).bg(on ? t.selected : t.raised).text_color(on ? t.foreground : t.muted)
      .hover((s) => s.bg(t.hover)).on_click((_e, cx) => click(cx)).child(label);
  }

  button(t, id, label, click, { primary = false, danger = false, off = false } = {}) {
    return div().id(id).h(28).px(12).flex().items_center().rounded(7).text_size(12).font_medium()
      .bg(primary ? t.solid : t.raised).text_color(primary ? t.solid_foreground : danger ? t.blocked : t.foreground)
      .border_1().border_color(primary ? t.solid : t.input)
      .when(off, (el) => el.opacity(0.4)).when(!off, (el) => el.cursor_pointer().hover((s) => s.opacity(0.88)).on_click((_e, cx) => click(cx)))
      .child(label);
  }

  field(t, label, el) {
    return v_flex().gap(4).child(div().text_size(11.5).font_medium().text_color(t.dim).child(label)).child(el);
  }

  input(t, state) {
    return Input.new(state).h(30).px(10).items_center().rounded(7).border_1().border_color(t.input).bg(t.background).text_size(12.5).text_color(t.foreground);
  }

  area(t, state) {
    return Textarea.new(state).px(10).py(6).rounded(7).border_1().border_color(t.input).bg(t.background).text_size(12.5).text_color(t.foreground);
  }

  sandboxView(t) {
    const ok = Boolean(this.status?.ok);
    const list = this.sandboxes ?? [];
    return v_flex().gap(8)
      .child(v_flex().p(12).gap(8).rounded(10).border_1().border_color(t.border).bg(t.surface)
        .child(div().text_size(12.8).font_semibold().child("New sandbox"))
        .child(h_flex().gap(6).flex_wrap().children(roles().map((r) =>
          this.chip(t, `os-role-${r.id}`, r.name, r.id === this.roleId, (cx) => { this.roleId = r.id; this.createError = null; cx.notify(); }))))
        .child(h_flex().gap(8)
          .child(this.input(t, this.nameInput).flex_1())
          .child(this.button(t, "os-create", "Create", (cx) => this.create(cx), { primary: true, off: !ok || Boolean(this.creating) })))
        .when(Boolean(this.creating), (el) => el.child(h_flex().gap(6).items_center().text_size(12).text_color(t.muted)
          .child(svg(I("spinner")).size(12).text_color(t.working).spin(900)).child(this.creating ?? "")))
        .when(Boolean(this.createError), (el) => el.child(div().text_size(12).text_color(t.blocked)
          .child(TextView.markdown("os-create-error", this.createError ?? "").selectable(true)))))
      .child(div().pt(6).text_size(11.5).font_medium().text_color(t.dim)
        .child(!ok || this.sandboxes === null ? "" : list.length ? "Made by Herdr" : "No sandboxes made by Herdr yet"))
      .children(list.map((s) => this.row(t, s)));
  }

  row(t, s) {
    const m = this.machine(s.name);
    const state = m?.state ?? null;
    const busy = this.busy[s.name];
    const role = roles().find((r) => r.id === s.role)?.name ?? made()[s.name]?.name ?? s.role ?? "";
    const color = { Ready: t.ansi2, Stopped: t.dim, Error: t.blocked, Completed: t.blocked }[s.phase] ?? t.working;
    const labels = { open: "Open", connect: "Connect", network: "Apply network rules", stop: "Stop", start: "Start", delete: "Delete" };
    const buttons = actions(s.phase, state).filter((a) => a !== "network" || made()[s.name]);
    return v_flex().gap(6).p(10).rounded(10).border_1().border_color(t.border)
      .child(h_flex().gap(10).items_center()
        .child(svg(I("server")).size(15).text_color(t.muted))
        .child(v_flex().flex_1().min_w(0)
          .child(div().text_size(13).font_medium().truncate().child(s.name))
          .child(div().text_size(11.5).text_color(t.dim).truncate()
            .child([role, state ? `machine ${state}` : "not connected to Herdr"].filter(Boolean).join(" · "))))
        .child(div().text_size(11.5).font_medium().text_color(color).child(s.phase)))
      .child(busy
        ? h_flex().gap(6).items_center().text_size(12).text_color(t.muted).child(svg(I("spinner")).size(12).text_color(t.working).spin(900)).child(busy)
        : this.confirm === s.name
          ? h_flex().gap(8).items_center().flex_wrap()
            .child(div().text_size(12).text_color(t.blocked).child(`Delete ${s.name}, its files and its spaces? This can't be undone.`))
            .child(this.button(t, `os-delete-yes-${s.name}`, "Delete", (cx) => this.act(s.name, "delete", cx), { danger: true }))
            .child(this.button(t, `os-delete-no-${s.name}`, "Cancel", (cx) => { this.confirm = null; cx.notify(); }))
          : h_flex().gap(6).flex_wrap().children(buttons.map((a) =>
            this.button(t, `os-${a}-${s.name}`, labels[a], (cx) => this.act(s.name, a, cx), { primary: a === "open", danger: a === "delete" }))))
      .when(Boolean(this.errors[s.name]), (el) => el.child(div().text_size(12).text_color(t.blocked)
        .child(TextView.markdown(`os-error-${s.name}`, this.errors[s.name] ?? "").selectable(true))));
  }

  roles(t) {
    const f = this.form;
    const role = this.formRole();
    return v_flex().gap(10)
      .child(h_flex().gap(6).flex_wrap()
        .children(roles().map((r) => this.chip(t, `os-edit-${r.id}`, r.name, r.id === f.id, (cx) => this.editRole(r, cx))))
        .child(this.chip(t, "os-edit-new", "New role", f.id === null, (cx) => this.editRole(null, cx))))
      .child(div().text_size(12).line_height("18px").text_color(t.muted)
        .child("A role is what a sandbox is made from. Folders and Landlock apply to sandboxes made after a change; network rules also apply to running ones with Apply network rules. Credentials go in OpenShell providers, never here."))
      .child(h_flex().gap(8).child(this.field(t, "Name", this.input(t, f.name)).flex_1()).child(this.field(t, "Agent", this.input(t, f.agent)).flex_1()))
      .child(this.field(t, "Image", this.input(t, f.image)))
      .child(this.field(t, "Providers", this.input(t, f.providers)))
      .child(this.field(t, "Environment", this.area(t, f.env)))
      .child(h_flex().gap(8).child(this.field(t, "More read-only folders", this.area(t, f.readOnly)).flex_1())
        .child(this.field(t, "More writable folders", this.area(t, f.readWrite)).flex_1()))
      .child(div().text_size(11.5).text_color(t.dim)
        .child(`Always: read-only system folders, writable ${WORKDIR}, /tmp and terminals (/dev/pts).`))
      .child(h_flex().gap(8).items_center()
        .child(div().text_size(11.5).font_medium().text_color(t.dim).child("Landlock"))
        .child(this.chip(t, "os-strict", f.strict ? "Required: refuse to start without it" : "Best effort", f.strict, (cx) => { f.strict = !f.strict; cx.notify(); })))
      .child(div().pt(4).text_size(11.5).font_medium().text_color(t.dim).child("Network: everything not listed is denied"))
      .children(f.network.map((r, i) => h_flex().gap(6).items_center()
        .child(this.input(t, r.name).w(96))
        .child(this.input(t, r.host).flex_1())
        .child(this.input(t, r.port).w(64))
        .child(this.chip(t, `os-access-${i}`, r.access, false, (cx) => { r.access = ACCESS[(ACCESS.indexOf(r.access) + 1) % ACCESS.length]; cx.notify(); }))
        .child(this.input(t, r.binaries).flex_1())
        .child(div().id(`os-rule-x-${i}`).px(6).py(2).rounded(5).text_color(t.dim).cursor_pointer().hover((s) => s.bg(t.hover))
          .on_click((_e, cx) => { for (const s of [r.name, r.host, r.port, r.binaries]) s.release(); f.network.splice(i, 1); cx.notify(); })
          .child(svg(I("x")).size(12)))))
      .child(h_flex().child(this.button(t, "os-rule-add", "Add a host", (cx) => { f.network.push(this.rule({ access: "read-only" })); cx.notify(); })))
      .when(this.formErrors.length > 0, (el) => el.child(v_flex().gap(2).children(this.formErrors.map((e) => div().text_size(12).text_color(t.blocked).child(e)))))
      .child(h_flex().gap(8).items_center()
        .child(this.button(t, "os-role-save", "Save role", (cx) => this.saveRole(cx), { primary: true }))
        .when(f.id !== null && roles().length > 1, (el) => el.child(this.button(t, "os-role-delete", "Delete role", (cx) => this.deleteRole(cx), { danger: true })))
        .when(this.saved, (el) => el.child(div().text_size(12).text_color(t.ansi2).child("Saved"))))
      .child(div().pt(4).text_size(11.5).font_medium().text_color(t.dim).child("The policy OpenShell gets"))
      .child(div().p(10).rounded(8).bg(t.background).border_1().border_color(t.border).text_size(11.5)
        .child(TextView.markdown("os-policy", "```yaml\n" + policyYaml(role, "<name>") + "```").selectable(true)));
  }
}
