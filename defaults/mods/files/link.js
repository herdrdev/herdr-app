// Opens a file clicked in a terminal in a Herdr tab, at its line, as VS Code's terminal does.
import { run, readTextFile } from "herdr";

// A remote path's text without the `:line[:column]`, `:a-b` or `#L…` the click carried.
const bare = raw => raw.replace(/(:\d+(-\d+)?(:\d+)?|#L\d+(-L?\d+)?)$/, "");

export async function handleLink({ link, source }) {
  if (link.kind !== "file") return "pass";
  const on = source.machine;
  let file = link.path;
  if (!file && on) {
    const raw = bare(link.raw);
    file = raw.startsWith("/") ? raw : source.cwd ? `${source.cwd.replace(/\/$/, "")}/${raw.replace(/^\.\//, "")}` : null;
  }
  if (!file) return "pass";
  // Binary or unreadable files keep going to the system's app.
  const text = await readTextFile(file, { on }).catch(() => null);
  if (text === null || text.includes("\0")) return "pass";
  run("tab.new", { mod: "files", space: source.space ?? undefined, props: { file, line: link.line ?? null, on } });
  return "handled";
}
