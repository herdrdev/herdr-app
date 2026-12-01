import { expect, test } from "bun:test";
import { parseSample, parseProcs, pct, sampleCommand } from "../defaults/mods/workspace-status/system.js";

// The status bar's CPU, memory and disk, read from saved command output.

const MAC = `@cpu
CPU usage: 18.20% user, 6.30% sys, 75.50% idle
@mem
17179869184
Mach Virtual Memory Statistics: (page size of 16384 bytes)
Pages free:                                    43136.
Pages active:                                 225473.
Pages inactive:                               220298.
Pages speculative:                              5073.
Pages wired down:                             136178.
Pages purgeable:                                 842.
File-backed pages:                            136931.
Pages occupied by compressor:                  80000.
@disk
Filesystem     1024-blocks      Used Available Capacity  Mounted on
/dev/disk3s5   239362496 191819116  15580992    93%    /System/Volumes/Data
`;

test("macOS: CPU from top's idle, memory like Activity Monitor, disk from df", () => {
  const s = parseSample("macos", MAC);
  expect(s.cpu).toBeCloseTo(24.5);
  expect(s.memTotal).toBe(17179869184);
  expect(s.memUsed).toBe((225473 + 220298 + 5073 + 136178 + 80000 - 842 - 136931) * 16384);
  expect(pct(s.diskUsed, s.diskTotal)).toBe(93);
});

test("Linux: CPU is the change between two reads of /proc/stat", () => {
  const read = (busy: number, idle: number) => `@cpu
cpu  ${busy} 0 0 ${idle} 0 0 0 0 0 0
@mem
MemTotal:       16000000 kB
MemAvailable:    4000000 kB
@disk
Filesystem     1024-blocks      Used Available Capacity Mounted on
/dev/nvme0n1p2   100000000  60000000  40000000      60% /
`;
  const first = parseSample("linux", read(100, 900));
  expect(first.cpu).toBeNull();
  expect(pct(first.memUsed, first.memTotal)).toBe(75);
  expect(pct(first.diskUsed, first.diskTotal)).toBe(60);
  expect(parseSample("linux", read(130, 970), first).cpu).toBeCloseTo(30);
});

test("unreadable output gives no numbers instead of wrong ones", () => {
  expect(parseSample("macos", "")).toMatchObject({ cpu: null, memUsed: null, diskUsed: null });
  expect(sampleCommand("windows")).toBeNull();
});

test("top processes: names with spaces and paths", () => {
  expect(parseProcs("%CPU    RSS COMM\n 41.5 712000 Google Chrome Helper\n  3.0  20480 /usr/bin/node\n")).toEqual([
    { name: "Google Chrome Helper", cpu: 41.5, mem: 712000 * 1024 },
    { name: "node", cpu: 3, mem: 20480 * 1024 },
  ]);
});
