// NVIDIA OpenShell sandboxes as machines: make one from a role and a network
// group, open its agent in a space, stop, start, connect again and delete it,
// and give a running one another network group. A role says what the agent can
// use inside the sandbox (image, agent, providers, environment, folders,
// Landlock); a network group says which hosts it can reach. Herdr reaches each
// sandbox like any machine (`hc machine add --via` over OpenShell's ssh entry),
// so spaces, tabs, files and agent status work as usual and the policy applies
// to everything started there. Opened as a dialog (`mod.open openshell`): the
// palette, and Add machine's OpenShell row.

import { View, div, svg } from "gpui-kit";
import { v_flex, h_flex, InputState, Input, TextareaState, Textarea, TextView } from "gpui-base";
import { exec, hc, appHome, readTextFile, writeTextFile, knownAgents, run, notify, shared, setShared, machines, spaces, theme, props, closeOverlay, checking } from "herdr";
import {
  PRESETS, ACCESS, LABEL, WORKDIR, NONE, APPLY_WAIT, lines, words, oneLine, parseEnv, slug, nameProblem, roleProblems, networkProblems, groupById, hosts,
  toYaml, policyYaml, networkYaml, createArgs, sshHost, connectScript, via, parseSandboxes, actions, parsePolicy, parseRevisions,
  withNetworkRules, providerRules, canonical, sameSettings, sameNetwork, applyArgs, parseSubmitted, isOurs, migrateNetworks, networkNote,
} from "./openshell.js";

const ROLES = "openshell.roles"; // the roles, edited here
const MADE = "openshell.sandboxes"; // sandbox name -> the role it was made with
const NETWORKS = "openshell.networks"; // the network groups, edited here
const ASSIGNED = "openshell.sandbox-networks"; // sandbox name -> the network group it has
const DOCS = "https://docs.nvidia.com/openshell/latest/";
const I = (name) => `mods/workspace-chrome/${name}.svg`;
const roles = () => (Array.isArray(shared(ROLES)) && shared(ROLES).length ? shared(ROLES) : PRESETS);
const made = () => shared(MADE) ?? {};
const networks = () => (Array.isArray(shared(NETWORKS)) ? shared(NETWORKS) : []);
const assigned = () => shared(ASSIGNED) ?? {};
const assign = (name, value) => {
  const all = { ...assigned() };
  if (value) all[name] = value;
  else delete all[name];
  setShared(ASSIGNED, all);
};
const forget = (name) => {
  const rest = { ...made() };
  delete rest[name];
  setShared(MADE, rest);
  assign(name, null);
};
// OpenShell's errors come boxed ("Error: × …" over several "│" lines): one plain line,
// and of a gateway refusal (`code: '…', message: "…"`) only its message.
const why = (r) => {
  const text = (r?.stderr || r?.stdout || "").replace(/[×│╭╰─]/g, " ").replace(/^\s*(Error|`herdr\.exec`):/, "").replace(/\s+/g, " ").trim();
  return (/\bmessage: "(.+)"\s*$/.exec(text)?.[1] ?? text).slice(0, 400) || "it didn't answer";
};
const failed = (e) => ({ code: null, stdout: "", stderr: e?.message ?? String(e) });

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
    this.notes = {}; // sandbox -> what its last network change did: { text, warn }
    this.confirm = null; // the sandbox whose Delete was pressed once
    this.creating = null;
    this.createError = null;
    this.roleId = roles()[0].id;
    this.networkId = NONE.id; // the group New sandbox uses
    this.picking = null; // the open network list: "create", or a sandbox's Apply network rules
    this.netPick = {}; // sandbox -> the group picked in its list
    this.nameInput = InputState.new({ placeholder: "my-sandbox" });
    this.nameInput.on("change", (_e, cx) => { this.createError = null; cx.notify(); });
    this.nameInput.on("submit", (_e, cx) => this.create(cx));
    this.handle = cx.focus_handle();
    if (!checking()) this.migrate();
    this.editRole(roles()[0], cx);
    this.editNetwork(networks()[0] ?? null, cx);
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

  // Once: the network rules roles used to carry become network groups, and
  // each sandbox Herdr made keeps the rules it has (see migrateNetworks). Herdr's
  // shared() is null for a key never set: any value there, even an empty list,
  // means it ran (or the person made rules), and nothing is replaced.
  migrate() {
    if (shared(NETWORKS) != null) return;
    const { groups, assigned: was } = migrateNetworks(Array.isArray(shared(ROLES)) ? shared(ROLES) : [], made());
    setShared(NETWORKS, groups);
    setShared(ASSIGNED, { ...was, ...assigned() });
  }

  async refresh() {
    const st = await exec("openshell", ["status"], { timeout: 15000 }).catch(failed);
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
    for (const s of this.sandboxes) {
      const a = assigned()[s.name];
      if (a?.pending && s.phase === "Ready" && !this.busy[s.name]) await this.settle(s.name, a);
    }
  }

  // The sandbox's own machine: a device in the person's herd can have the same name.
  machine(name) {
    return this.machines.find((m) => m.name === name && !m.network) ?? null;
  }

  // Takes only that machine out of Herdr. Without --ssh, hc also goes by the names of
  // herd devices, and takes one out of the herd. A core that doesn't know --ssh has no herd.
  async disconnect(name) {
    const r = await hc(["machine", "rm", "--ssh", name]);
    if (/unexpected argument '--ssh'/.test(r.stderr)) await hc(["machine", "rm", name]);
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
    // A herd device listed as name~key gets the name as soon as it's free: the sandbox couldn't have it back.
    const wanted = this.machines.some((m) => m.network && m.name.startsWith(`${name}~`));
    if (this.machine(name) && !wanted) await this.disconnect(name);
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
    const group = groupById(networks(), this.networkId) ?? NONE;
    const problem = roleProblems(role)[0];
    const netProblem = group === NONE ? null : networkProblems(group, networks())[0];
    this.createError = nameProblem(name, this.sandboxes ?? [], this.machines)
      ?? (problem ? `Role ${role.name}: ${problem}` : null)
      ?? (netProblem ? `Network ${group.name}: ${netProblem}` : null);
    if (this.createError || !this.status?.ok) return cx.notify();
    this.creating = "Writing the policy";
    this.picking = null;
    cx.notify();
    cx.spawn(async (cx) => {
      const step = (text) => { this.creating = text; cx.notify(); };
      try {
        const dir = `${appHome()}/openshell/${name}`;
        await exec("mkdir", ["-p", dir]);
        await save(`${dir}/policy.yaml`, policyYaml(role, name, group));
        step(`Creating ${name} from ${role.image} (a new image takes a while to download)`);
        // Kept first: closing the dialog ends this task, and OpenShell still makes the sandbox.
        setShared(MADE, { ...made(), [name]: role });
        assign(name, { id: group.id, name: group.name, rules: [...group.rules] });
        const r = await exec("openshell", createArgs(name, role, `${dir}/policy.yaml`), { timeout: 600000 });
        if (r.code !== 0) {
          forget(name);
          throw new Error(`OpenShell didn't create ${name}: ${why(r)}`);
        }
        step(`Waiting for ${name}`);
        await this.ready(name, cx);
        const version = this.sandboxes.find((s) => s.name === name)?.version;
        if (version && assigned()[name]) assign(name, { ...assigned()[name], version });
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
    // Apply network rules opens the sandbox's list of groups; its Apply applies one.
    if (what === "network") {
      this.picking = this.picking === name ? null : name;
      const now = assigned()[name]?.id;
      this.netPick[name] = groupById(networks(), now) ? now : NONE.id;
      delete this.notes[name];
      return cx.notify();
    }
    const group = groupById(networks(), this.netPick[name] ?? NONE.id);
    const doing = {
      open: "Opening", connect: "Connecting", stop: "Stopping", start: "Starting", delete: "Deleting",
      apply: `Applying ${group?.name ?? "the network rule"}: OpenShell loads it into the running sandbox (up to ${APPLY_WAIT} s)`,
    }[what];
    this.busy[name] = doing;
    delete this.errors[name];
    delete this.notes[name];
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        if (what === "open") await this.open(name, cx);
        if (what === "connect") await this.connect(name);
        if (what === "stop" || what === "start") {
          const r = await exec("openshell", ["sandbox", what, name], { timeout: 300000 });
          if (r.code !== 0) throw new Error(why(r));
        }
        if (what === "apply") {
          this.notes[name] = await this.applyNetwork(name, this.netPick[name] ?? NONE.id);
          this.picking = null;
        }
        if (what === "delete") await this.remove(name);
      } catch (e) {
        this.errors[name] = e.message ?? String(e);
      }
      delete this.busy[name];
      await this.refresh().catch(() => null);
      cx.notify();
    });
  }

  async policy(name, which) {
    const r = await exec("openshell", ["policy", "get", name, which, "-o", "json"], { timeout: 30000 }).catch(failed);
    const p = r.code === 0 ? parsePolicy(r.stdout) : null;
    if (!p) throw new Error(`OpenShell didn't give ${name}'s current policy, so nothing changed: ${why(r)}`);
    return p;
  }

  async revisions(name) {
    const r = await exec("openshell", ["policy", "list", name, "-o", "json"], { timeout: 15000 }).catch(() => null);
    return r?.code === 0 ? parseRevisions(r.stdout) : null;
  }

  // One revision with its own policy, status and hash; null when OpenShell doesn't answer.
  async revision(name, version) {
    const r = await exec("openshell", ["policy", "get", name, "--rev", String(version), "--base", "-o", "json"], { timeout: 15000 }).catch(() => null);
    return r?.code === 0 ? parsePolicy(r.stdout) : null;
  }

  // Why OpenShell refused a revision newer than `since`, if it did.
  async refusal(name, since) {
    const rev = (await this.revisions(name))?.find((r) => r.version > since && r.status === "failed");
    if (!rev) return null;
    let error = rev.error;
    const r = await exec("openshell", ["policy", "get", name, "--rev", String(rev.version), "-o", "json"], { timeout: 15000 }).catch(() => null);
    try {
      const d = JSON.parse(r?.stdout ?? "");
      error = d.load_error || d.error || d.status_message || error;
    } catch {}
    return { version: rev.version, error: error || `\`openshell policy get ${name} --rev ${rev.version}\` says why` };
  }

  // A running sandbox gets a network group: OpenShell's own copy of its policy
  // with only network_policies replaced, loaded with `policy set --wait`, then
  // checked. Its folders, Landlock and process settings, the rules its
  // providers add and the sandbox itself (which keeps running) stay as they are.
  async applyNetwork(name, groupId) {
    const group = groupById(networks(), groupId);
    if (!group) throw new Error("That network rule no longer exists: pick another.");
    const problem = group === NONE ? null : networkProblems(group, networks())[0];
    if (problem) throw new Error(`Network ${group.name}: ${problem} Fix it in Network rules; nothing changed.`);
    const box = this.sandboxes?.find((s) => s.name === name);
    if (box?.phase !== "Ready") throw new Error(`${name} isn't running: start it, then apply network rules.`);
    const base = await this.policy(name, "--base");
    const providers = providerRules((await this.policy(name, "--full")).policy, base.policy);
    const record = { id: group.id, name: group.name, rules: [...group.rules] };
    if (sameNetwork(base.policy.network_policies, group.rules)) {
      assign(name, { ...record, version: base.version });
      return { text: `${name} already has ${group.name}'s rules (policy v${base.version}): nothing to load.`, warn: false };
    }
    const dir = `${appHome()}/openshell/${name}`;
    const path = `${dir}/network-policy.yaml`;
    await exec("mkdir", ["-p", dir]);
    await save(path, `# Written by Herdr: ${name}'s policy v${base.version} from OpenShell, with the network rule ${oneLine(group.name)}.\n`
      + toYaml(withNetworkRules(base.policy, group.rules)));
    // Revisions after this one are ours: an older refused one is not.
    const since = Math.max(base.version ?? 0, (await this.revisions(name))?.[0]?.version ?? 0);
    const r = await exec("openshell", applyArgs(name, path), { timeout: (APPLY_WAIT + 30) * 1000 }).catch(failed);
    // The revision OpenShell made of it, as it says before waiting: only that one is ours.
    const sent = parseSubmitted(`${r.stdout ?? ""}\n${r.stderr ?? ""}`);
    const pending = { ...record, since, ...(sent ? { revision: sent.version, hash: sent.hash } : {}) };
    if (r.code === 124 || (r.code === null && /took longer/.test(r.stderr))) {
      assign(name, { ...(assigned()[name] ?? {}), pending });
      return { text: `OpenShell hasn't loaded ${group.name} on ${name} within ${APPLY_WAIT} s. It may still: Herdr checks again, and keeps the previous rule meanwhile.`, warn: true };
    }
    if (r.code !== 0) {
      const refused = await this.refusal(name, since);
      throw new Error(`OpenShell refused ${group.name}${refused ? ` (policy v${refused.version}): ${refused.error}` : `: ${why(r)}`}. ${name} keeps its previous rules.`);
    }
    // What OpenShell runs now, not what it said.
    const after = await this.policy(name, "--base");
    if (!sameNetwork(after.policy.network_policies, group.rules)) {
      throw new Error(`OpenShell answered, but ${name}'s policy (v${after.version}) doesn't have ${group.name}'s rules. \`openshell policy list ${name}\` shows its revisions.`);
    }
    // And that it runs the very revision Herdr sent (the version and hash OpenShell
    // printed; without them, a revision newer than the ones before), loaded.
    const rev = await this.revision(name, sent?.version ?? after.version);
    if (!rev) {
      assign(name, { ...(assigned()[name] ?? {}), pending });
      return { text: `OpenShell didn't show ${name}'s new policy revision: Herdr checks again, and keeps the previous rule meanwhile.`, warn: true };
    }
    if (!isOurs(rev, sent, group.rules) || rev.version !== after.version || rev.version <= since) {
      throw new Error(`OpenShell answered, but ${name}'s policy (v${after.version}) isn't the revision Herdr sent${sent ? ` (v${sent.version})` : ""}. \`openshell policy list ${name}\` shows its revisions.`);
    }
    if (rev.status !== "loaded") throw new Error(`${name}'s policy v${rev.version} is ${rev.status}, not loaded. \`openshell policy list ${name}\` shows why.`);
    assign(name, { ...record, version: after.version });
    const changed = [];
    if (!sameSettings(after.policy, base.policy)) changed.push("its other settings");
    if (canonical(providerRules((await this.policy(name, "--full")).policy, after.policy)) !== canonical(providers)) changed.push("its providers' rules");
    await this.refresh();
    const now = this.sandboxes.find((s) => s.name === name);
    if (!now || (box.id && now.id !== box.id)) changed.push("the sandbox itself");
    if (changed.length) {
      return { text: `${group.name} is loaded (policy v${after.version}), but ${changed.join(" and ")} changed too: \`openshell policy get ${name} --full\` shows the policy.`, warn: true };
    }
    return { text: `${group.name} is loaded on ${name} (policy v${after.version}). Folders, Landlock, providers' rules and the running sandbox are unchanged.`, warn: false };
  }

  // The revision a pending apply sent: { rev } once found, { wrong } when the
  // version OpenShell printed holds something else, { newer } when OpenShell runs
  // a newer revision and none since has these rules, null to ask again later.
  async pendingRevision(name, p) {
    if (p.revision) {
      const rev = await this.revision(name, p.revision);
      if (!rev) return null;
      return isOurs(rev, { version: p.revision, hash: p.hash ?? "" }, p.rules) ? { rev } : { wrong: p.revision };
    }
    // OpenShell printed no version (Herdr stopped waiting first): the newest
    // revision since with these rules.
    const list = await this.revisions(name);
    if (!list) return null;
    const since = list.filter((r) => r.version > (p.since ?? 0));
    for (const { version } of since) {
      const rev = await this.revision(name, version);
      if (!rev) return null;
      if (isOurs(rev, null, p.rules)) return { rev };
    }
    const active = since.find((r) => r.status === "loaded");
    return active ? { newer: active.version } : null;
  }

  // A revision `policy set --wait` stopped waiting for can still load later, fail,
  // or be replaced by a newer one first. Only the revision Herdr sent counts.
  async settle(name, a) {
    const found = await this.pendingRevision(name, a.pending);
    if (!found) return;
    const { since: _since, revision: _revision, hash: _hash, ...group } = a.pending;
    const { pending: _pending, ...was } = a;
    const keep = () => assign(name, was.id ? was : null);
    const rev = found.rev;
    if (rev?.status === "loaded") {
      assign(name, { ...group, version: rev.version });
      this.notes[name] = { text: `${group.name} is loaded on ${name} (policy v${rev.version}).`, warn: false };
    } else if (rev?.status === "failed") {
      keep();
      this.errors[name] = `OpenShell refused ${group.name} (policy v${rev.version})${rev.error ? `: ${rev.error}` : ""}. ${name} keeps its previous rules.`;
    } else if (rev?.status === "superseded" && rev.loaded) {
      // It ran, then a newer policy replaced it: the row says the policy changed outside Herdr.
      assign(name, { ...group, version: rev.version });
      this.notes[name] = { text: `${group.name} loaded on ${name} (policy v${rev.version}), but a newer policy has replaced it since.`, warn: true };
    } else if (rev?.status === "superseded" || found.newer) {
      keep();
      this.notes[name] = { text: `OpenShell replaced ${group.name}${rev ? ` (policy v${rev.version})` : ""} with a newer policy before loading it: ${name} runs that one.`, warn: true };
    } else if (found.wrong) {
      keep();
      this.errors[name] = `OpenShell's policy v${found.wrong} on ${name} isn't the ${group.name} Herdr sent. \`openshell policy list ${name}\` shows its revisions.`;
    }
  }

  // The sandbox and everything Herdr kept for it: its spaces, the machine, the files.
  // The machine goes before the sandbox: closing the dialog meanwhile would leave it
  // unreachable, with nothing here to remove it. If OpenShell refuses, Connect adds it again.
  async remove(name) {
    if (this.machine(name)) {
      for (const s of spaces().filter((s) => s.machine === name)) run("space.close", { id: s.id, confirmed: true });
      await this.disconnect(name);
    }
    const r = await exec("openshell", ["sandbox", "delete", name], { timeout: 120000 });
    if (r.code !== 0 && !/not found/i.test(r.stderr + r.stdout)) throw new Error(why(r));
    await exec("rm", ["-rf", "--", `${appHome()}/openshell/${name}`]);
    forget(name);
    delete this.netPick[name];
    if (this.picking === name) this.picking = null;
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
    };
    this.formErrors = [];
    this.saved = false;
    cx?.notify();
  }

  releaseForm() {
    if (!this.form) return;
    const f = this.form;
    for (const s of [f.name, f.image, f.agent, f.providers, f.env, f.readOnly, f.readWrite]) s.release();
  }

  formRole() {
    const f = this.form;
    return {
      id: f.id ?? slug(f.name.value().trim(), roles().map((r) => r.id), "role"),
      name: f.name.value().trim(), image: f.image.value().trim(), agent: f.agent.value().trim(),
      providers: words(f.providers.value()), env: parseEnv(f.env.value()),
      readOnly: lines(f.readOnly.value()), readWrite: lines(f.readWrite.value()), strict: f.strict,
    };
  }

  saveRole(cx) {
    const role = this.formRole();
    this.formErrors = roleProblems(role);
    if (!this.formErrors.length) {
      const all = roles();
      // The form has no network rules: a role's old `network` field, from before
      // network rules were their own, stays as it was (unused, never lost).
      const legacy = all.find((r) => r.id === role.id)?.network;
      const saved = legacy === undefined ? role : { ...role, network: legacy };
      setShared(ROLES, all.some((r) => r.id === role.id) ? all.map((r) => (r.id === role.id ? saved : r)) : [...all, saved]);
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

  // The network group editor, like the role editor: input states made here.
  editNetwork(group, cx) {
    this.releaseNetwork();
    const changed = (_e, cx) => { this.netSaved = false; this.netConfirm = false; cx.notify(); };
    this.netInput = (value, placeholder) => {
      const s = InputState.new({ value: value ?? "", placeholder });
      s.on("change", changed);
      return s;
    };
    this.net = {
      id: group?.id ?? null,
      name: this.netInput(group?.name, "Rule name, e.g. Model APIs"),
      rules: (group?.rules ?? []).map((r) => this.rule(r)),
    };
    this.netErrors = [];
    this.netSaved = false;
    this.netConfirm = false;
    cx?.notify();
  }

  rule(r) {
    const input = this.netInput;
    return {
      name: input(r.name, "name"), host: input(r.host, "api.example.com"), port: input(String(r.port ?? 443), "443"),
      binaries: input((r.binaries ?? []).join(" "), "/usr/bin/agent"), access: r.access ?? "read-only",
    };
  }

  releaseRule(r) {
    for (const s of [r.name, r.host, r.port, r.binaries]) s.release();
  }

  releaseNetwork() {
    if (!this.net) return;
    this.net.name.release();
    for (const r of this.net.rules) this.releaseRule(r);
  }

  formNetwork() {
    const f = this.net;
    return {
      id: f.id ?? slug(f.name.value().trim(), [NONE.id, ...networks().map((g) => g.id)], "network"),
      name: oneLine(f.name.value()),
      rules: f.rules.map((r) => ({
        name: r.name.value().trim(), host: r.host.value().trim(), port: Number(r.port.value().trim()),
        access: r.access, binaries: words(r.binaries.value()),
      })),
    };
  }

  // Saving a group changes no sandbox: each gets it with Apply network rules.
  saveNetwork(cx) {
    const group = this.formNetwork();
    this.netErrors = networkProblems(group, networks());
    if (!this.netErrors.length) {
      const all = networks();
      setShared(NETWORKS, all.some((g) => g.id === group.id) ? all.map((g) => (g.id === group.id ? group : g)) : [...all, group]);
      this.net.id = group.id;
      this.netSaved = true;
    }
    cx.notify();
  }

  // Sandboxes using a deleted group keep its rules until they get another.
  deleteNetwork(cx) {
    const id = this.net.id;
    if (this.users(id).length && !this.netConfirm) {
      this.netConfirm = true;
      return cx.notify();
    }
    setShared(NETWORKS, networks().filter((g) => g.id !== id));
    if (this.networkId === id) this.networkId = NONE.id;
    for (const k of Object.keys(this.netPick)) if (this.netPick[k] === id) this.netPick[k] = NONE.id;
    this.editNetwork(networks()[0] ?? null, cx);
  }

  users(id) {
    return Object.entries(assigned()).filter(([, a]) => id && (a?.id === id || a?.pending?.id === id)).map(([name]) => name).sort();
  }

  close() {
    closeOverlay(props().overlay);
  }

  render() {
    const t = theme();
    return v_flex()
      .id("openshell")
      .track_focus(this.handle)
      .on_key_down((e, cx) => {
        if (e.key !== "escape") return;
        if (this.picking) { this.picking = null; cx.notify(); } else this.close();
        cx.stop_propagation();
      })
      .w_full().min_h(0).p(18).bg(t.popover).text_color(t.foreground)
      .child(h_flex().items_center()
        .child(div().flex_1().text_size(15).font_semibold().child("OpenShell"))
        .child(div().id("os-esc").px(6).py(2).rounded(5).text_size(11).text_color(t.dim).cursor_pointer()
          .hover((s) => s.bg(t.hover).text_color(t.foreground)).on_click(() => this.close()).child("Esc")))
      .child(div().pt(6).text_size(12.8).line_height("19px").text_color(t.muted)
        .child("Agents in an NVIDIA OpenShell sandbox: Herdr opens it like any machine. Its role decides what the agent can use inside; its network rule decides which hosts it can reach."))
      .child(this.statusLine(t))
      .child(h_flex().pt(12).pb(10).gap(6)
        .child(this.chip(t, "os-tab-sandboxes", "Sandboxes", this.tab === "sandboxes", (cx) => { this.tab = "sandboxes"; cx.notify(); }))
        .child(this.chip(t, "os-tab-roles", "Roles", this.tab === "roles", (cx) => { this.tab = "roles"; cx.notify(); }))
        .child(this.chip(t, "os-tab-network", "Network rules", this.tab === "network", (cx) => { this.tab = "network"; cx.notify(); })))
      .child(v_flex().id("os-body").max_h(560).min_h(0).flex_shrink(1).overflow_y_scroll()
        .child(this.tab === "roles" ? this.roles(t) : this.tab === "network" ? this.networkView(t) : this.sandboxView(t)));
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

  // One network group in a list: picked or not, how many hosts, and a badge.
  option(t, id, group, on, badge, click) {
    return h_flex().id(id).h(30).px(8).gap(8).items_center().rounded(6).cursor_pointer()
      .when(on, (el) => el.bg(t.selected)).hover((s) => s.bg(t.hover)).on_click((_e, cx) => click(cx))
      .child(div().w(14).flex().items_center().justify_center()
        .when(on, (el) => el.child(svg(I("check")).size(12).text_color(t.accent))))
      .child(div().flex_1().min_w(0).text_size(12.5).truncate().child(group.name))
      .when(Boolean(badge), (el) => el.child(div().px(6).py(1).rounded(5).bg(t.raised).border_1().border_color(t.border).text_size(10.5).text_color(t.muted).child(badge)))
      .child(div().text_size(11.5).text_color(t.dim).child(hosts(group)));
  }

  // What a group allows, one host a line.
  allows(t, group) {
    const rules = group?.rules ?? [];
    return v_flex().gap(2).text_size(11.5).text_color(t.muted)
      .when(!rules.length, (el) => el.child(div().child("Every outbound connection is denied.")))
      .children(rules.map((r) => div().truncate().child(`${r.host}:${r.port} · ${r.access} · ${(r.binaries ?? []).join(", ")}`)));
  }

  // The New sandbox form's network list, opened in place.
  networkSelect(t) {
    const group = groupById(networks(), this.networkId) ?? NONE;
    const open = this.picking === "create";
    return h_flex().id("os-network").h(30).px(10).gap(8).items_center().rounded(7).border_1().border_color(open ? t.accent : t.input)
      .bg(t.background).cursor_pointer().hover((s) => s.bg(t.hover))
      .on_click((_e, cx) => { this.picking = open ? null : "create"; cx.notify(); })
      .child(div().flex_1().min_w(0).text_size(12.5).truncate().child(group.name))
      .child(div().text_size(11.5).text_color(t.dim).child(hosts(group)))
      .child(svg(I("chevron-down")).size(12).text_color(t.dim));
  }

  networkOptions(t) {
    return v_flex().p(4).gap(2).rounded(8).border_1().border_color(t.border).bg(t.raised)
      .children([NONE, ...networks()].map((g) => this.option(t, `os-net-create-${g.id}`, g, g.id === this.networkId, "", (cx) => {
        this.networkId = g.id;
        this.picking = null;
        this.createError = null;
        cx.notify();
      })))
      .child(div().id("os-net-manage").px(8).py(6).text_size(12).text_color(t.accent).cursor_pointer().hover((s) => s.bg(t.hover)).rounded(6)
        .on_click((_e, cx) => { this.picking = null; this.tab = "network"; this.editNetwork(groupById(networks(), this.networkId) === NONE ? null : groupById(networks(), this.networkId), cx); })
        .child(networks().length ? "Edit network rules" : "Make a network rule"));
  }

  sandboxView(t) {
    const ok = Boolean(this.status?.ok);
    const list = this.sandboxes ?? [];
    return v_flex().gap(8)
      .child(v_flex().p(12).gap(10).rounded(10).border_1().border_color(t.border).bg(t.surface)
        .child(div().text_size(12.8).font_semibold().child("New sandbox"))
        .child(this.field(t, "Role", h_flex().gap(6).flex_wrap().children(roles().map((r) =>
          this.chip(t, `os-role-${r.id}`, r.name, r.id === this.roleId, (cx) => { this.roleId = r.id; this.createError = null; cx.notify(); })))))
        .child(h_flex().gap(8).items_end()
          .child(this.field(t, "Name", this.input(t, this.nameInput)).flex_1())
          .child(this.field(t, "Network rule", this.networkSelect(t)).flex_1())
          .child(this.button(t, "os-create", "Create", (cx) => this.create(cx), { primary: true, off: !ok || Boolean(this.creating) })))
        .when(this.picking === "create", (el) => el.child(this.networkOptions(t)))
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
    const net = networkNote(assigned()[s.name], networks(), s.version);
    const note = this.notes[s.name];
    const color = { Ready: t.ansi2, Stopped: t.dim, Error: t.blocked, Completed: t.blocked }[s.phase] ?? t.working;
    const labels = { open: "Open", connect: "Connect", network: "Apply network rules", stop: "Stop", start: "Start", delete: "Delete" };
    const buttons = actions(s.phase, state);
    return v_flex().gap(6).p(10).rounded(10).border_1().border_color(t.border)
      .child(h_flex().gap(10).items_center()
        .child(svg(I("server")).size(15).text_color(t.muted))
        .child(v_flex().flex_1().min_w(0)
          .child(div().text_size(13).font_medium().truncate().child(s.name))
          .child(div().text_size(11.5).text_color(t.dim).truncate()
            .child([role ? `Role: ${role}` : "", state ? `machine ${state}` : "not connected to Herdr"].filter(Boolean).join(" · ")))
          .child(div().text_size(11.5).text_color(net.warn ? t.working : t.dim).truncate().child(net.text)))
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
      .when(this.picking === s.name && !busy && s.phase === "Ready", (el) => el.child(this.networkPanel(t, s.name)))
      .when(Boolean(note), (el) => el.child(h_flex().gap(6).items_start().text_size(12).text_color(note?.warn ? t.working : t.ansi2)
        .child(svg(I(note?.warn ? "clock" : "circle-check")).size(12))
        .child(div().flex_1().min_w(0).child(TextView.markdown(`os-note-${s.name}`, note?.text ?? "").selectable(true)))))
      .when(Boolean(this.errors[s.name]), (el) => el.child(div().text_size(12).text_color(t.blocked)
        .child(TextView.markdown(`os-error-${s.name}`, this.errors[s.name] ?? "").selectable(true))));
  }

  // Apply network rules: every group, the one the sandbox has marked, and what
  // the picked one allows.
  networkPanel(t, name) {
    const now = assigned()[name];
    const pick = this.netPick[name] ?? NONE.id;
    const group = groupById(networks(), pick) ?? NONE;
    const same = now?.id === group.id && networkNote(now, networks(), null).warn === false;
    return v_flex().gap(6).p(10).rounded(8).bg(t.background).border_1().border_color(t.border)
      .child(div().text_size(12).font_medium().child(`Network rule for ${name}`))
      .child(div().text_size(11.5).line_height("17px").text_color(t.dim)
        .child(`Now: ${networkNote(now, networks(), null).text.replace(/^Network: /, "")}. The running sandbox gets the rule at once, without restarting: only its network rules change; folders, Landlock and providers' rules stay.`))
      .child(v_flex().gap(2).children([NONE, ...networks()].map((g) =>
        this.option(t, `os-net-${name}-${g.id}`, g, g.id === pick, now?.id === g.id ? "current" : "", (cx) => { this.netPick[name] = g.id; cx.notify(); }))))
      .child(div().pt(2).text_size(11.5).font_medium().text_color(t.dim).child(`${group.name} allows`))
      .child(this.allows(t, group))
      .child(h_flex().pt(4).gap(8).flex_wrap()
        .child(this.button(t, `os-apply-${name}`, same ? `Apply ${group.name} again` : `Apply ${group.name}`, (cx) => this.act(name, "apply", cx), { primary: true }))
        .child(this.button(t, `os-apply-edit-${name}`, "Edit network rules", (cx) => { this.tab = "network"; this.editNetwork(group === NONE ? null : group, cx); }))
        .child(this.button(t, `os-apply-cancel-${name}`, "Cancel", (cx) => { this.picking = null; cx.notify(); })));
  }

  roles(t) {
    const f = this.form;
    const role = this.formRole();
    return v_flex().gap(10)
      .child(h_flex().gap(6).flex_wrap()
        .children(roles().map((r) => this.chip(t, `os-edit-${r.id}`, r.name, r.id === f.id, (cx) => this.editRole(r, cx))))
        .child(this.chip(t, "os-edit-new", "New role", f.id === null, (cx) => this.editRole(null, cx))))
      .child(div().text_size(12).line_height("18px").text_color(t.muted)
        .child("A role is what a sandbox is made from: the agent and what it can use inside. OpenShell fixes folders and Landlock when it creates a sandbox, so changes apply to sandboxes made afterwards. Which hosts it reaches is its network rule's (Network rules). Credentials go in OpenShell providers, never here."))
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
      .when(this.formErrors.length > 0, (el) => el.child(v_flex().gap(2).children(this.formErrors.map((e) => div().text_size(12).text_color(t.blocked).child(e)))))
      .child(h_flex().gap(8).items_center()
        .child(this.button(t, "os-role-save", "Save role", (cx) => this.saveRole(cx), { primary: true }))
        .when(f.id !== null && roles().length > 1, (el) => el.child(this.button(t, "os-role-delete", "Delete role", (cx) => this.deleteRole(cx), { danger: true })))
        .when(this.saved, (el) => el.child(div().text_size(12).text_color(t.ansi2).child("Saved"))))
      .child(div().pt(4).text_size(11.5).font_medium().text_color(t.dim).child("What the role puts in the policy"))
      .child(div().p(10).rounded(8).bg(t.background).border_1().border_color(t.border).text_size(11.5)
        .child(TextView.markdown("os-policy", "```yaml\n" + policyYaml(role, "<name>") + "```").selectable(true)));
  }

  networkView(t) {
    const f = this.net;
    const group = this.formNetwork();
    const users = this.users(f.id);
    const label = (text, w) => div().text_size(11).font_medium().text_color(t.dim).when(Boolean(w), (el) => el.w(w)).when(!w, (el) => el.flex_1()).child(text);
    return v_flex().gap(10)
      .child(h_flex().gap(6).flex_wrap()
        .children(networks().map((g) => this.chip(t, `os-net-edit-${g.id}`, g.name, g.id === f.id, (cx) => this.editNetwork(g, cx))))
        .child(this.chip(t, "os-net-edit-new", "New rule", f.id === null, (cx) => this.editNetwork(null, cx))))
      .child(div().text_size(12).line_height("18px").text_color(t.muted)
        .child(`A network rule lists the hosts a sandbox may reach; everything else is denied. Pick one when you create a sandbox, and give a running sandbox another with Apply network rules, without restarting it. Providers add their own rules on top. "${NONE.name}" is always there.`))
      .child(this.field(t, "Name", this.input(t, f.name)))
      .child(h_flex().gap(6).pt(2)
        .child(label("Rule", 96)).child(label("Host")).child(label("Port", 64)).child(label("Access", 84)).child(label("Programs allowed")).child(div().w(24)))
      .when(!f.rules.length, (el) => el.child(div().text_size(12).text_color(t.dim).child("No hosts: sandboxes with this rule reach nothing outside.")))
      .children(f.rules.map((r, i) => h_flex().gap(6).items_center()
        .child(this.input(t, r.name).w(96))
        .child(this.input(t, r.host).flex_1())
        .child(this.input(t, r.port).w(64))
        .child(this.chip(t, `os-access-${i}`, r.access, false, (cx) => { r.access = ACCESS[(ACCESS.indexOf(r.access) + 1) % ACCESS.length]; this.netSaved = false; cx.notify(); }).w(84).justify_center())
        .child(this.input(t, r.binaries).flex_1())
        .child(div().id(`os-rule-x-${i}`).w(24).h(24).flex().items_center().justify_center().rounded(5).text_color(t.dim).cursor_pointer().hover((s) => s.bg(t.hover))
          .on_click((_e, cx) => { this.releaseRule(r); f.rules.splice(i, 1); this.netSaved = false; cx.notify(); })
          .child(svg(I("x")).size(12)))))
      .child(h_flex().child(this.button(t, "os-rule-add", "Add a host", (cx) => { f.rules.push(this.rule({ access: "read-only" })); this.netSaved = false; cx.notify(); })))
      .child(div().text_size(11.5).line_height("17px").text_color(t.dim)
        .child("Access: read-only (GET, HEAD, OPTIONS), read-write (also POST, PUT, PATCH) or full. Programs: the real path of each program allowed to connect, not a symlink to it; what it starts is allowed too."))
      .when(this.netErrors.length > 0, (el) => el.child(v_flex().gap(2).children(this.netErrors.map((e) => div().text_size(12).text_color(t.blocked).child(e)))))
      .child(this.netConfirm
        ? h_flex().gap(8).items_center().flex_wrap()
          .child(div().text_size(12).text_color(t.blocked).child(`Delete ${group.name}? ${users.join(", ")} keep${users.length === 1 ? "s" : ""} it until you apply another rule.`))
          .child(this.button(t, "os-net-delete-yes", "Delete", (cx) => this.deleteNetwork(cx), { danger: true }))
          .child(this.button(t, "os-net-delete-no", "Cancel", (cx) => { this.netConfirm = false; cx.notify(); }))
        : h_flex().gap(8).items_center()
          .child(this.button(t, "os-net-save", "Save rule", (cx) => this.saveNetwork(cx), { primary: true }))
          .when(f.id !== null, (el) => el.child(this.button(t, "os-net-delete", "Delete rule", (cx) => this.deleteNetwork(cx), { danger: true })))
          .when(this.netSaved, (el) => el.child(div().text_size(12).text_color(t.ansi2).child("Saved"))))
      .child(div().text_size(11.5).text_color(t.dim).child(f.id === null
        ? "Save the rule to pick it for sandboxes."
        : users.length
          ? `Used by ${users.join(", ")}. Saving changes none of them: use Apply network rules on each.`
          : "No sandbox uses this rule yet."))
      .child(div().pt(4).text_size(11.5).font_medium().text_color(t.dim).child("The network rules OpenShell gets"))
      .child(div().p(10).rounded(8).bg(t.background).border_1().border_color(t.border).text_size(11.5)
        .child(TextView.markdown("os-net-policy", "```yaml\n" + networkYaml(group) + "```").selectable(true)));
  }
}
