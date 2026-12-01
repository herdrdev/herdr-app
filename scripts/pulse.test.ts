import { expect, test } from "bun:test";
import { readFile } from "node:fs/promises";

// The My PRs page's merge rules, without a window or gh.
const source = await readFile(new URL("../defaults/mods/pulse/main.js", import.meta.url), "utf8");
const { mergeState, methods, ticks, trend } = new Function("View", "PathBuilder", source.replace(/^import .*;\n/gm, "").replace(/^export (default )?/gm, "") + "\nreturn { mergeState, methods, ticks, trend };")(class {});

test("merge button follows GitHub's merge state", () => {
  expect(mergeState({ mergeStateStatus: "CLEAN" })).toMatchObject({ ok: true });
  expect(mergeState({ mergeStateStatus: "UNSTABLE" })).toMatchObject({ ok: true });
  expect(mergeState({ mergeStateStatus: "BLOCKED" })).toMatchObject({ ok: false, auto: true });
  expect(mergeState({ mergeStateStatus: "BEHIND" })).toMatchObject({ ok: false, update: true });
  expect(mergeState({ mergeable: "CONFLICTING", mergeStateStatus: "CLEAN" })).toMatchObject({ ok: false, why: "merge conflicts" });
  expect(mergeState({ isDraft: true, mergeStateStatus: "CLEAN" })).toMatchObject({ ok: false, why: "draft" });
  expect(mergeState({ mergeStateStatus: "UNKNOWN" })).toMatchObject({ ok: false, why: "GitHub is checking" });
});

test("merge methods: only allowed ones, last used first", () => {
  const repo = { squashMergeAllowed: true, mergeCommitAllowed: false, rebaseMergeAllowed: true, viewerDefaultMergeMethod: "REBASE" };
  expect(methods({ repository: repo })).toEqual(["rebase", "squash"]);
  // An older cache has no flags: offer everything.
  expect(methods({ repository: { nameWithOwner: "a/b" } })).toEqual(["squash", "merge", "rebase"]);
});

test("activity chart: round y axis and a trailing 7-day average", () => {
  expect(ticks(0)).toEqual({ top: 1, step: 1 });
  expect(ticks(7)).toEqual({ top: 8, step: 2 });
  expect(ticks(31)).toEqual({ top: 40, step: 10 });
  expect(trend([7, 0, 2])).toEqual([7, 3.5, 3]);
  expect(trend([1, 1, 1, 1, 1, 1, 1, 8])[7]).toBe(2);
});
