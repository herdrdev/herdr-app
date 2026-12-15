// Each Gate 2 batch gets a fresh heap. Invoke Bun's test runner directly,
// never this package script, and finish each child before starting the next.
const otherTests = [
  "scripts/changes.test.ts",
  "scripts/files.test.ts",
  "scripts/machine-add.test.ts",
  "scripts/picker.test.ts",
  "scripts/palette.test.ts",
  "scripts/agents.test.ts",
  "scripts/spaces.test.ts",
  "scripts/mod-storage.test.ts",
  "scripts/default-layout-storage.test.ts",
  "scripts/worktree.test.ts",
  "scripts/settings.test.ts",
  "scripts/tabs.test.ts",
  "scripts/theme-import.test.ts",
];

const args = process.argv.slice(2);
let status = 0;
let batches = 1; // The first child reports how many batches to run.
for (let i = 0; i < batches; i++) {
  let reported = 0;
  const child = Bun.spawn([process.execPath, "--smol", "test", "scripts/api-lock.test.ts", ...args], {
    env: { ...process.env, HERDR_GATE2_BATCH: String(i) },
    stdout: "inherit",
    stderr: "inherit",
    ipc(total: number) { reported = total; },
  });
  const code = await child.exited;
  if (child.signalCode) process.exit(code || 1);
  if (!Number.isSafeInteger(reported) || reported < 1 || (i > 0 && reported !== batches)) {
    console.error(`Missing or inconsistent Gate 2 batch count: ${reported}`);
    process.exit(code || 1);
  }
  batches = reported;
  status ||= code;
}

// As with a single `bun test`, run the remaining tests even after a failure.
const rest = Bun.spawnSync([process.execPath, "test", ...otherTests, ...args], {
  stdout: "inherit",
  stderr: "inherit",
});
process.exit(status || rest.exitCode);
