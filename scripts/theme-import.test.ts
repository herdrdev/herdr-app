import { expect, test } from "bun:test";
import { starterTheme, themeFile } from "../defaults/frame/settings/pages/theme-import.js";

const source = (name: string) => Bun.file(new URL(`../defaults/themes/${name}.json`, import.meta.url)).text();
for (const n of ["mm-iris", "mm-aurora", "mm-dune", "megamind-light", "mm-lilac", "mm-sakura", "megamind-dark", "mm-carbon"]) {
  test(`import a copy of ${n} without changing its colors`, async () => {
    const text = await source(n);
    const copy = themeFile(`C:\\Downloads\\My ${n}.json`, text, []);
    expect(copy.name).toBe(`my-${n}`);
    expect(JSON.parse(copy.text)).toEqual(JSON.parse(text));
  });
}
test("reject malformed themes, path traversal and name collisions", async () => {
  const text = await source("mm-iris");
  for (const path of ["..json", "../../.json", "x.js", "CON.json", "Graphite.json", "MAIN.json"]) {
    expect(() => themeFile(path, text, ["graphite", "main"])).toThrow();
  }
  for (const patch of [{ background: "red" }, { colors: null }, { ansi: [] }, { commands: [] }, { colors: { accent: "wrong" } }]) {
    expect(() => themeFile("custom.json", JSON.stringify({ ...JSON.parse(text), ...patch }), [])).toThrow();
  }
});

test("the palette template is an importable JSON file", async () => {
  const data = JSON.parse(await source("mm-dune"));
  const ansi = Object.fromEntries(data.ansi.map((v: string, i: number) => [`ansi${i}`, v]));
  const text = starterTheme({ ...data, ...data.colors, ...ansi });
  const copy = JSON.parse(themeFile("my-dune.json", text, []).text);
  expect(copy.ansi).toEqual(data.ansi);
  expect(copy.colors.megamind).toBe(data.colors.megamind);
});
