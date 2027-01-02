import { expect, test } from "bun:test";
import { readFile } from "node:fs/promises";

// Exercise the shipped prompt without a window: what Enter and Esc run.
const source = (await readFile(new URL("../defaults/mods/prompt/main.js", import.meta.url), "utf8"))
  .replace(/^import .*;\n/gm, "").replace("export default class Prompt", "return class Prompt");

function prompt(props: Record<string, unknown>) {
  const runs: [string, unknown][] = [];
  const closed: unknown[] = [];
  const handlers: Record<string, (e?: unknown, cx?: unknown) => void> = {};
  const input = { value: () => text, on(event: string, f: (e?: unknown, cx?: unknown) => void) { handlers[event] = f; }, set_selected_range() {}, focus() {} };
  let text = String(props.value ?? "");
  const all = { overlay: "rename", command: { name: "tab.rename", args: { id: "tb1" } }, ...props };
  const Prompt = new Function("View", "div", "v_flex", "h_flex", "InputState", "Input", "run", "props", "closeOverlay", "theme", source)(
    class {}, null, null, null, { new: () => input }, null,
    (name: string, args: unknown) => runs.push([name, args]), () => all, (id: unknown) => closed.push(id), () => ({}),
  );
  const view = new Prompt();
  view.init(all, { timer: { after() {} }, focus_handle: () => null });
  return {
    runs, closed,
    type(value: string) { text = value; handlers.change(null, { notify() {} }); },
    enter: () => handlers.submit(),
    escape: () => view.key({ key: "escape" }, { stop_propagation() {} }),
  };
}

test("enter on an unchanged automatic name runs nothing", () => {
  const p = prompt({ value: "my-task", automatic: true });
  p.enter();
  expect(p.closed).toEqual(["rename"]);
  expect(p.runs).toEqual([]);
});

test("an edited or emptied automatic name is saved", () => {
  for (const name of ["my-task 2", ""]) {
    const p = prompt({ value: "my-task", automatic: true });
    p.type(name);
    p.enter();
    expect(p.runs).toEqual([["tab.rename", { id: "tb1", name }]]);
  }
});

test("a given name saved as it is is saved again", () => {
  const p = prompt({ value: "review", automatic: false });
  p.enter();
  expect(p.runs).toEqual([["tab.rename", { id: "tb1", name: "review" }]]);
});

test("esc closes without running", () => {
  const p = prompt({ value: "my-task", automatic: true });
  p.escape();
  expect(p.closed).toEqual(["rename"]);
  expect(p.runs).toEqual([]);
});
