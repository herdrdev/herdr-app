import { expect, test } from "bun:test";
import { readFile } from "node:fs/promises";

// The default sidebar's Spaces list (sheet-side), drawn with fake elements that keep their text.
const source = (await readFile(new URL("../defaults/mods/sheet-side/spaces.js", import.meta.url), "utf8"))
  .replace(/^import .*;\n/gm, "").replace(/^export /gm, "");

type Pane = { pane: string; terminal: string | null; tab: string; title: string; cwd: string | null; program: { key: string; name: string; agent: boolean } };
type Space = { id: string; name: string; named: boolean; folder: string; machine: string | null; active: boolean; status: string | null; tabs: { id: string }[] };

const claude = { key: "claude", name: "Claude Code", agent: true };
const zsh = { key: "shell", name: "zsh", agent: false };
const space = (id: string, name: string, named = false, tabs = ["t1"]): Space =>
  ({ id, name, named, folder: "", machine: null, active: false, status: null, tabs: tabs.map(id => ({ id })) });
const pane = (tab: string, title: string, program = claude, terminal: string | null = "t2s"): Pane =>
  ({ pane: `p-${tab}-${terminal}`, terminal, tab, title, cwd: "/Users/me", program });

function sidebar(sp: Space[], ps: Pane[]) {
  const texts: string[] = [];
  const tips: string[] = [];
  const element: any = new Proxy({}, { get: (_, method) => (...args: any[]) => {
    if (method === "when" && args[0]) args[1](element);
    if (method === "child" && typeof args[0] === "string") texts.push(args[0]);
    if (method === "tooltip" && typeof args[0] === "string") tips.push(args[0]);
    return element;
  } });
  const make = () => element;
  const globals = {
    div: make, svg: make, v_flex: make, h_flex: make,
    spaces: () => sp, panes: () => ps, machines: () => [{ name: null, layout: "ready" }],
    run() {}, openOverlay() {}, exec() {}, hc: async () => ({ code: 1 }), shared: () => ({}), setShared() {},
    watchFolder() {}, window: () => ({ visible: true }), checking: () => true, layoutOptions: () => ({}),
    localStorage: { getItem: () => null, setItem() {} },
  };
  const SpaceList = new Function(...Object.keys(globals), `${source}\nreturn SpaceList;`)(...Object.values(globals));
  const view = new SpaceList({}, false);
  const theme = new Proxy({}, { get: () => "#000000" });
  return {
    names() { texts.length = 0; view.rows(theme, false, sp); return [...texts]; },
    rail() { tips.length = 0; view.rows(theme, true, sp); return [...tips]; },
  };
}

test("an unnamed space at home shows its agent's session title, and follows a rename", () => {
  const ps = [pane("t1", "✳ Plan the release notes")];
  const list = sidebar([space("s1", "~")], ps);
  expect(list.names()).toEqual(["Plan the release notes"]);
  expect(list.rail()).toEqual(["Plan the release notes"]);
  ps[0].title = "✳ Fix sidebar names";
  expect(list.names()).toEqual(["Fix sidebar names"]);
});

test("a name someone gave and a repo or folder name stay", () => {
  const sp = [space("s1", "notes", true, ["t1"]), space("s2", "herdr", false, ["t2"]), space("s3", "~", true, ["t3"])];
  const ps = [pane("t1", "Write the docs"), pane("t2", "Fix the picker", claude, "t3a"), pane("t3", "Sort the inbox", claude, "t4a")];
  expect(sidebar(sp, ps).names()).toEqual(["notes", "herdr", "~"]);
});

test("a shell at home, and a title that says nothing, keep ~", () => {
  for (const ps of [
    [pane("t1", "me@mac:~", zsh)],
    [pane("t1", "vim notes.md", zsh)],
    [pane("t1", "")],
    [pane("t1", "Claude Code")],
    [pane("t1", "claude")],
    [pane("t1", "t2s")],
    [pane("t1", "~/Desktop/code")],
    [pane("t1", "⠋ /Users/me")],
    [],
  ]) expect(sidebar([space("s1", "~")], ps).names()).toEqual(["~"]);
});

test("the title comes from the space's first terminal, the one its ~ came from", () => {
  const sp = [space("s1", "~", false, ["t1", "t2"])];
  // A mod pane has no terminal: the first terminal after it counts.
  expect(sidebar(sp, [pane("t1", "files", claude, null), pane("t1", "Review the diff")]).names()).toEqual(["Review the diff"]);
  // A shell first: its ~ stays, even with an agent in a later tab.
  expect(sidebar(sp, [pane("t1", "me@mac:~", zsh, "t5"), pane("t2", "Review the diff")]).names()).toEqual(["~"]);
  // Another space's agent never names this one.
  expect(sidebar([space("s1", "~", false, ["t1"]), space("s2", "~", false, ["t2"])], [pane("t2", "Review the diff")]).names()).toEqual(["~", "Review the diff"]);
});
