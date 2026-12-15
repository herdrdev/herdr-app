// A downloaded theme is data, never a script. Match the theme file format before creating a file.
export function themeFile(path, text, taken) {
  const file = path.split(/[\\/]/).pop();
  if (!/\.json$/i.test(file)) throw Error("Choose a theme file ending in .json.");
  const name = file.slice(0, -5).toLowerCase().replace(/[^a-z0-9_-]+/g, "-").replace(/^-+|-+$/g, "");
  if (!name || name.length > 80 || /^(con|prn|aux|nul|com\d|lpt\d)$/.test(name)) throw Error("Give the file a short, unique name and try again.");
  if (taken.some((key) => key.toLowerCase() === name)) throw Error("That theme or layout already exists. Rename your file to import a copy.");
  let value;
  try { value = JSON.parse(text); } catch { throw Error("This file is not valid JSON."); }
  const rgb = (v) => typeof v === "string" && /^#[0-9a-f]{6}$/i.test(v);
  const { background, foreground, selection, cursor, ansi, colors = {} } = value ?? {};
  if (![background, foreground, selection, cursor ?? foreground].every(rgb) || !Array.isArray(ansi) || ansi.length !== 16 || !ansi.every(rgb)) {
    throw Error("Use #rrggbb for background, foreground, selection, cursor and 16 ANSI colors.");
  }
  if (Object.keys(value).some(k => !["background", "foreground", "selection", "cursor", "ansi", "colors"].includes(k)) ||
      !colors || typeof colors !== "object" || Array.isArray(colors) ||
      !Object.values(colors).every(v => typeof v === "string" && /^#[0-9a-f]{6}([0-9a-f]{2})?$/i.test(v))) {
    throw Error("Check the theme keys and color overrides in this file.");
  }
  return { name, text: JSON.stringify(value, null, 2) + "\n" };
}

// Start from the current terminal and brand colors; let the app derive the rest as the user edits.
export function starterTheme(t) {
  const rgb = (value) => value.slice(0, 7);
  return JSON.stringify({
    background: rgb(t.background),
    foreground: rgb(t.terminal_foreground ?? t.foreground),
    selection: rgb(t.selection),
    cursor: rgb(t.cursor),
    ansi: Array.from({ length: 16 }, (_, i) => rgb(t[`ansi${i}`])),
    colors: { accent: t.accent, megamind: t.megamind ?? t.foreground },
  }, null, 2) + "\n";
}
