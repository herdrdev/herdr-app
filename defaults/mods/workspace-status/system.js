// CPU, memory and disk for the status bar: one shell call per sample, parsed here.
// ponytail: macOS and Linux only (sh, top/vm_stat, /proc); on Windows the bar shows no stats.

// macOS: top needs two samples for a real CPU figure (the first is since boot).
// The Data volume, not "/": on APFS "/" is the small sealed system volume.
const MAC = "echo @cpu; top -l 2 -n 0 -s 1 | grep '^CPU usage' | tail -1; echo @mem; sysctl -n hw.memsize; vm_stat; echo @disk; df -kP /System/Volumes/Data";
const LINUX = "echo @cpu; head -1 /proc/stat; echo @mem; cat /proc/meminfo; echo @disk; df -kP /";

export function sampleCommand(platform) {
  return platform === "macos" ? MAC : platform === "linux" ? LINUX : null;
}

// The five busiest processes, header line included.
export function procsCommand(platform) {
  return platform === "macos" ? "ps -Aceo pcpu,rss,comm -r | head -6" : "ps -eo pcpu,rss,comm --sort=-pcpu | head -6";
}

function sections(text) {
  const out = {};
  let cur = null;
  for (const line of text.split("\n")) {
    const m = line.match(/^@(\w+)$/);
    if (m) out[(cur = m[1])] = [];
    else if (cur && line.trim()) out[cur].push(line);
  }
  return out;
}

// prev: the last sample; Linux CPU is the difference between two reads of /proc/stat.
// Bytes everywhere; a figure that can't be read is null.
export function parseSample(platform, text, prev = null) {
  const s = sections(text), mem = s.mem ?? [], out = { cpu: null, memUsed: null, memTotal: null, diskUsed: null, diskTotal: null };
  if (platform === "macos") {
    const idle = s.cpu?.[0]?.match(/([\d.]+)% idle/);
    if (idle) out.cpu = Math.max(0, 100 - Number(idle[1]));
    out.memTotal = Number(mem[0]) || null;
    const page = Number(mem.find((l) => l.includes("page size of"))?.match(/page size of (\d+)/)?.[1] ?? 4096);
    const pages = (name) => Number(mem.find((l) => l.startsWith(`${name}:`))?.match(/(\d+)\.?\s*$/)?.[1] ?? 0);
    // Activity Monitor's "Memory Used": app memory, wired and compressed, without file cache.
    const used = pages("Pages active") + pages("Pages inactive") + pages("Pages speculative") + pages("Pages wired down")
      + pages("Pages occupied by compressor") - pages("Pages purgeable") - pages("File-backed pages");
    if (out.memTotal) out.memUsed = Math.min(out.memTotal, Math.max(0, used * page));
  } else {
    const t = s.cpu?.[0]?.trim().split(/\s+/).slice(1).map(Number) ?? [];
    const total = t.reduce((a, b) => a + b, 0), idle = (t[3] ?? 0) + (t[4] ?? 0), p = prev?.ticks;
    out.ticks = { total, idle };
    if (p && total > p.total) out.cpu = Math.max(0, Math.min(100, (1 - (idle - p.idle) / (total - p.total)) * 100));
    const kb = (name) => Number(mem.find((l) => l.startsWith(`${name}:`))?.match(/(\d+)/)?.[1] ?? NaN) * 1024;
    const total_ = kb("MemTotal"), avail = kb("MemAvailable");
    if (total_ > 0) { out.memTotal = total_; if (avail >= 0) out.memUsed = total_ - avail; }
  }
  // df -kP: size, used, available in KiB. Used is size minus available, so other volumes in the
  // same APFS container count too, as Finder shows it.
  const d = s.disk?.[1]?.trim().split(/\s+/);
  if (d && Number(d[1]) > 0) { out.diskTotal = Number(d[1]) * 1024; out.diskUsed = (Number(d[1]) - Number(d[3])) * 1024; }
  return out;
}

export function parseProcs(text) {
  return text.split("\n").slice(1).map((l) => l.trim().match(/^([\d.]+)\s+(\d+)\s+(.+)$/)).filter(Boolean)
    .map(([, cpu, rss, name]) => ({ name: name.split("/").pop(), cpu: Number(cpu), mem: Number(rss) * 1024 }));
}

export const pct = (used, total) => (used != null && total ? Math.round((used / total) * 100) : null);
export const gb = (b) => (b >= 1073741824 ? `${(b / 1073741824).toFixed(1)} GB` : `${Math.round(b / 1048576)} MB`);
