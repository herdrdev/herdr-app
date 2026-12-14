// Run on Linux from the repository root:
// bun scripts/default-layout-upgrade.ts /path/to/released-0.1.18 /path/to/candidate
import assert from "node:assert/strict";
import { mkdir, readdir } from "node:fs/promises";
import { resolve } from "node:path";

const [released, candidate] = process.argv.slice(2).map(path => resolve(path));
assert(released && candidate, "Pass the 0.1.18 release binary and the candidate binary.");
assert(process.platform === "linux", "This test needs the Linux sandbox.");
const name = "default-upgrade-" + process.pid;
const home = "/var/tmp/herdr-app-" + name + "/home";
const offlineSession = name + "-offline";
const env = { ...process.env, HERDR_APP_SANDBOX: name, HERDR_APP_HOME: home };
let binary = released;

function sandbox(...args: string[]) {
  const out = Bun.spawnSync(["scripts/sandbox", ...args], {
    env: { ...env, HERDR_APP_BIN: binary }, stderr: "inherit",
    stdout: args[0] === "restart" || args[0] === "down" ? "inherit" : "pipe",
  });
  const stdout = out.stdout?.toString() ?? "";
  assert.equal(out.exitCode, 0, args.join(" ") + (stdout ? "\n" + stdout : ""));
  return stdout;
}
function offlineHc(...args: string[]) {
  const out = Bun.spawnSync(["hc", ...args], {
    env: { ...env, HC_SESSION: offlineSession, XDG_STATE_HOME: resolve(home, "../state") },
    stderr: "inherit",
    stdout: "pipe",
  });
  assert.equal(out.exitCode, 0, args.join(" "));
  return out.stdout.toString();
}
const run = (action: string, args = {}) => JSON.parse(sandbox("do", action, JSON.stringify(args)));
const file = (path: string) => Bun.file(home + "/" + path);
const read = (path: string) => file(path).json();
const write = (path: string, value: unknown) => Bun.write(file(path), JSON.stringify(value));
const store = (mod: string) => read("data/" + mod + "/store.json");
const clicks = async () => (await read("layouts/.state/main.json")).nodes;
const panelChoices = async () => JSON.parse((await store("sheet-tabs")).panels);

async function sidebarStorePath(key: string) {
  const dir = "data/sheet-side";
  for (const name of await readdir(home + "/" + dir)) {
    const path = dir + "/" + name;
    if (name.endsWith(".json") && key in await read(path)) return path;
  }
  throw new Error("No sidebar store contains " + key);
}
async function until(check: () => Promise<void>) {
  for (let i = 0; ; i++) {
    try { await check(); return; }
    catch (error) {
      if (i === 79) throw error;
      await Bun.sleep(125);
    }
  }
}
function start(next: string) {
  binary = next;
  sandbox("restart");
}
function shown() {
  const status = JSON.parse(sandbox("status"));
  assert.equal(status.layout, "main");
  assert.deepEqual(status.errors, []);
  return status;
}
async function hasPanel(id: string) {
  const nodes = await clicks();
  assert.equal(nodes.panel.hidden, false);
  assert.equal(nodes["panel-body"]?.active ?? "files", id);
}
function assertPinned(address: string) {
  const record = JSON.parse(sandbox("hc", "get", address, "--json"));
  assert.equal(record.labels["herdr.pinned"], "1");
}
async function stop() {
  run("window.close");
  await until(async () => assert.notEqual(Bun.spawnSync([binary, "status"], {
    env, stdout: "ignore", stderr: "ignore",
  }).exitCode, 0));
}

try {
  await mkdir(home, { recursive: true });
  await write("shared.json", { "frame.welcomed": "skipped" });
  start(released);
  const argv = ["sh", "-c", "printf '\\033]7501;state=working:app=codex\\033\\\\'; exec sleep 10000"];
  const first = run("space.new", { name: "Files", argv });
  await until(async () => assert.equal(shown().space, first.space));
  run("layout.show", { id: "panel" });
  await until(async () => {
    await hasPanel("files");
    assert.equal(JSON.parse((await store("tabs")).panels)[first.space], "files");
  });
  const second = run("space.new", { name: "Changes" });
  await until(async () => assert.equal(shown().space, second.space));
  run("layout.select", { stack: "panel-body", child: "changes" });
  run("layout.show", { id: "panel" });
  run("layout.resize", { id: "panel", px: 411 });
  run("layout.resize", { id: "sidebar", px: 44 });
  await until(async () => assert.equal(JSON.parse((await store("agents")).changed)[first.terminal]?.s, "working"));
  run("terminal.pin", { terminal: first.terminal, pinned: true });
  await until(async () => {
    await hasPanel("changes");
    assertPinned(first.terminal);
    assert.equal((await clicks()).sidebar.size.px, 44);
    assert.equal(JSON.parse((await store("tabs")).panels)[second.space], "changes");
  });
  await stop();

  const oldTabs = await store("tabs");
  const offline = JSON.parse(offlineHc("run", "--bg", "--no-parent", "--json", ...argv));
  const pendingPin = "agent-offline/" + offline.address;
  const oldAge = { s: "working", at: Date.now() - 42 * 60 * 1000 };
  const oldAgents = { changed: JSON.stringify({ [first.terminal]: oldAge }), pins: JSON.stringify([pendingPin]) };
  const repair = {
    offline: {
      machine: { name: "offline", target: "ssh-wrapper", via: true, session: "dev", state: "unreachable" },
      removed: true, busy: false, error: "Couldn't connect.",
    },
  };
  const oldSpaces = { "machines.folded": "[null]", "machines.reconnecting": JSON.stringify(repair) };
  await write("data/agents/store.json", oldAgents);
  await write("data/spaces/store.json", oldSpaces);
  const shared = await read("shared.json");
  shared["sidebar.width"] = 390;
  shared["space.colors"][second.space] = "#8b5cf6";
  await write("shared.json", shared);

  start(candidate);
  await until(async () => {
    assert.equal(shown().space, second.space);
    await hasPanel("changes");
    assertPinned(first.terminal);
    const nodes = await clicks();
    assert.equal(nodes.sidebar.size.px, 44);
    assert.equal(nodes.panel.size.px, 411);
    assert.deepEqual(await panelChoices(), { [first.space]: "files", [second.space]: "changes" });
    const ages = await read(await sidebarStorePath("agents.changed"));
    assert.deepEqual(JSON.parse(ages["agents.changed"])[first.terminal], oldAge);
  });
  assert.equal((await read("layouts/main.json")).preview, "mods/sheet-tabs/preview.svg");
  assert.equal(await file("layouts/main-edited.json").exists(), false);
  const spacesStorePath = await sidebarStorePath("machines.reconnecting");
  assert.deepEqual(await read(spacesStorePath), oldSpaces);
  assert.equal((await read("shared.json"))["space.colors"][second.space], "#8b5cf6");
  assert.equal((await read("shared.json"))['["sidebar.width","main"]'], 390);
  assert.deepEqual(await store("agents"), oldAgents);
  const pinsStorePath = await sidebarStorePath("agents.pendingPins");
  const pendingPins = async () => JSON.parse((await read(pinsStorePath))["agents.pendingPins"]);
  assert.deepEqual(await pendingPins(), [pendingPin]);
  sandbox("hc", "machine", "add", "--name", "agent-offline", "--via", "sh -c", "--session", offlineSession);
  await until(async () => {
    assertPinned(pendingPin);
    assert.deepEqual(await pendingPins(), []);
  });
  run("terminal.pin", { terminal: pendingPin, pinned: false });
  const pinLabel = () => JSON.parse(sandbox("hc", "get", pendingPin, "--json")).labels?.["herdr.pinned"];
  await until(async () => assert(!pinLabel()));
  start(candidate);
  await until(async () => assert.equal(shown().space, second.space));
  assert.deepEqual(await pendingPins(), []);
  assert(!pinLabel());
  assert.deepEqual(await store("agents"), oldAgents);
  console.log("The offline pin was restored on reconnect and stayed unpinned after removal and restart.");
  assert.deepEqual(await store("spaces"), oldSpaces);
  assert.deepEqual(await store("tabs"), oldTabs);

  run("space.select", { id: first.space });
  await until(async () => {
    assert.equal(shown().space, first.space);
    await hasPanel("files");
  });
  const newTabs = await panelChoices();

  start(released);
  await until(() => hasPanel("files"));
  assert.equal((await read("layouts/main.json")).preview, undefined);
  assert.equal(await file("layouts/main-edited.json").exists(), false);
  assert.deepEqual(await panelChoices(), newTabs);
  assertPinned(first.terminal);

  // Re-pair while on the old layout. The live new Spaces list must clear its own
  // stale repair in the same file that received the imported fold and repair.
  sandbox("hc", "machine", "rm", "agent-offline");
  sandbox("hc", "machine", "add", "--name", "offline", "--via", "sh -c", "--session", offlineSession);

  for (let restart = 0; restart < 3; restart++) {
    start(candidate);
    await until(async () => {
      assert.equal(shown().space, first.space);
      await hasPanel("files");
      assert.deepEqual(await panelChoices(), newTabs);
    });
    assert.equal(await file("layouts/main-edited.json").exists(), false);
  }
  await until(async () => assert.deepEqual(await read(spacesStorePath), {
    "machines.folded": "[null]",
    "machines.reconnecting": "{}",
  }));
  assert.deepEqual(await store("spaces"), oldSpaces);
  console.log("The live Spaces list cleared the saved repair after reconnect and kept the imported machine fold.");
  run("layout.reset", { name: "main" });
  await until(async () => {
    assert.equal((await clicks().catch(() => ({}))).sidebar, undefined);
    assert.deepEqual(await panelChoices(), { ...newTabs, [first.space]: null });
  });
  start(candidate);
  await until(async () => assert.equal(shown().space, first.space));
  assert.deepEqual(await panelChoices(), { ...newTabs, [first.space]: null });
  assert.deepEqual(await store("tabs"), oldTabs);
  assertPinned(first.terminal);
  console.log("Layout clicks, shared colors and core pins survived the update. The old and new mods kept separate stores.");

  // Real edits are still rescued when crossing the version boundary either way.
  await stop();
  const editedCandidate = { ...await read("layouts/main.json"), padding: 31 };
  await write("layouts/main.json", editedCandidate);
  start(released);
  await until(async () => {
    shown();
    assert.deepEqual(await read("layouts/main-edited.json"), editedCandidate);
    assert.equal((await read("layouts/main.json")).preview, undefined);
  });
  await stop();
  const editedRelease = { ...await read("layouts/main.json"), padding: 37 };
  await write("layouts/main.json", editedRelease);
  start(candidate);
  await until(async () => {
    shown();
    assert.deepEqual(await read("layouts/main-edited-2.json"), editedRelease);
    assert.equal((await read("layouts/main.json")).preview, "mods/sheet-tabs/preview.svg");
  });

  // Option order is meaningful to the candidate's Settings and layout.
  await stop();
  const reordered = await read("layouts/main.json");
  reordered.options = Object.fromEntries(Object.entries(reordered.options).reverse());
  await write("layouts/main.json", reordered);
  start(candidate);
  await until(async () => {
    shown();
    const editedOptions = (await read("layouts/main-edited-3.json")).options;
    assert.deepEqual(Object.keys(editedOptions), Object.keys(reordered.options));
  });
  console.log("Stock layouts upgraded and downgraded without rescue copies. Actual edits, including option order, were rescued.");

  // A selected personal layout can mount a mod as soon as saved options apply.
  await stop();
  await mkdir(home + "/mods/startup-probe", { recursive: true });
  await write("mods/startup-probe/mod.json", { place: "none" });
  await Bun.write(file("mods/startup-probe/main.js"), `
    import { View } from "gpui-kit";
    import { keys, knownAgents, layoutOptions, machines, settings, shared, setShared, theme } from "herdr";
    export default class StartupProbe extends View {
      init(_props, cx) {
        const initial = {
          compact: layoutOptions().compact,
          key: keys().find(binding => binding.keys === "ctrl-shift-f8")?.action,
          local: machines().some(machine => machine.name === null),
          zoom: settings().zoom,
          accent: theme().accent,
          shared: shared("startup.seed"),
        };
        cx.spawn(async () => {
          const agent = (await knownAgents()).find(agent => agent.key === "startup-agent");
          setShared("startup.probe", { ...initial, run: agent?.run });
        });
      }
      render() { return null; }
    }
  `);
  await write("layouts/personal.json", {
    id: "root", type: "block", content: { mod: "startup-probe" },
    options: { compact: { kind: "switch", label: "Compact", default: false, set: { on: { root: { padding: 6 } } } } },
  });
  await write("programs.json", { programs: { "startup-agent": { name: "Startup agent", run: ["sh", "--version"] } } });
  await write("keys.json", { global: { "ctrl-shift-f8": "app.settings" } });
  const prefs = await read("settings.json");
  prefs.layouts = { ...prefs.layouts, personal: { compact: true } };
  prefs.zoom = 1.25;
  prefs.colors = { ...prefs.colors, accent: "#5b3cc4" };
  await write("settings.json", prefs);
  await write("shared.json", { ...await read("shared.json"), layout: "personal", "startup.seed": "saved" });

  start(candidate);
  await until(async () => {
    assert.equal(JSON.parse(sandbox("status")).layout, "personal");
    assert.deepEqual((await read("shared.json"))["startup.probe"], {
      compact: true, key: "app.settings", local: true, zoom: 1.25, accent: "#5b3cc4", shared: "saved",
      run: ["sh", "--version"],
    });
  });
  console.log("The personal layout's mod saw the user's configuration and program table at init.");
} finally {
  try { sandbox("down"); }
  finally { offlineHc("server", "stop"); }
}
