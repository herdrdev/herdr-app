// bond-* mods: bond's look, in one place. The same file in every bond-* mod (mods
// cannot import from another mod's folder; a test keeps the copies identical). Pure
// JavaScript with no herdr or gpui imports, so Node tests can import it.
//
// Colors never live here: they come from the theme (app/themes/bond-*.json, mapped from
// the opendesign palette in app/brand/TOKENS.md). This file only says which theme color
// each part uses, with a fallback to herdr's own names when the person picked another
// theme. Sizes and radii are here so a visual tweak is one edit.

/** Where app:install puts the brand images (app/brand), relative to the bond-app home. */
export const BRAND_DIR = "mods/bond-titlebar/brand";

/** Sizes, in px at zoom 1. */
export const UI = {
  radius: 8,
  radiusLg: 12,
  text: { title: 13, body: 12, small: 11, tiny: 10 },
  button: 26,
  folded: 34, // width of a folded (empty) board column
  columnWidth: 270, // fixed column width
  columnMax: 560, // an open board column is never wider than this
  fontFamily: "JetBrains Mono",
  fontSans: "Geist",
};

/** Theme color of each board column / ticket state; herdr's name when the theme has no bond_*. */
const STATE_FALLBACK = {
  ready: "idle",
  running: "working",
  waiting: "working",
  finished: "done",
  error: "blocked",
  verifying: "accent",
  pr_ready: "done",
  blocked: "blocked",
  failed: "blocked",
};

const STATE_THEME_KEY = {
  waiting: "bond_waiting",
  finished: "bond_finished",
  error: "bond_error",
};

/**
 * Running is green and waiting yellow (2026-11-23: less red on the board). A theme without
 * bond_* colors falls back to herdr's palette, which has neither (its `working` is yellow,
 * `blocked` red): these get fixed hues, [light, dark], AA-safe as fills on either.
 */
const STATE_HEX = {
  running: ["#047857", "#34d399"],
  waiting: ["#a16207", "#facc15"],
  blocked: ["#a16207", "#facc15"],
};

/** The color of a board column or state (`ready`, `running`, ...) in theme `t`. */
export function stateColor(t, id) {
  const own = t[`bond_${id}`] ?? t[STATE_THEME_KEY[id]];
  if (own) return own;
  const hex = STATE_HEX[id];
  if (hex) return hex[isDark(t) ? 1 : 0];
  return t[STATE_FALLBACK[id]] ?? t.accent;
}

/** Relative luminance of `#rrggbb[aa]` (WCAG), 0..1. */
export function luminance(hex) {
  const m = /^#([0-9a-f]{6})/i.exec(String(hex ?? ""));
  if (!m) return 0;
  const c = [0, 2, 4].map((i) => parseInt(m[1].slice(i, i + 2), 16) / 255)
    .map((v) => (v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4));
  return 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
}

/** Is theme `t` dark? Judged on the bars' color, so it follows whatever theme is shown. */
export function isDark(t) {
  return luminance(t.chrome ?? t.background) < 0.4;
}

/** The logo images (isotype and wordmark) that suit theme `t`: the dark version on dark. */
export function logo(t) {
  const mode = isDark(t) ? "dark" : "light";
  return {
    isotype: `${BRAND_DIR}/isotype-${mode}.svg`,
    wordmark: `${BRAND_DIR}/wordmark-${mode}.svg`,
    // Aspect ratios of the SVGs' viewBoxes (width / height).
    isotypeRatio: 415 / 312,
    wordmarkRatio: 398 / 108,
  };
}

/**
 * Ajustes as a modal dialog (plan bond-app-ajustes-imagen P1): what every bond-* mod passes
 * to herdr's openOverlay to open it. `section` picks the section (orchestrator, agents,
 * github, image, advanced); `{ view: "wizard", step }` opens the first-launch walk.
 */
export function settingsOverlay(props = {}) {
  return { mod: "bond-settings", kind: "dialog", modal: true, width: 820, height: 0.7, props: { view: "settings", ...props } };
}

/**
 * «Nuevo ticket» (Qué · Dónde · Quién): every button that opens it passes this, so the
 * dialog always has its height (its body scrolls; without a height it collapses).
 */
export function createOverlay() {
  return { mod: "bond-board", kind: "dialog", modal: true, width: 820, height: 0.92, props: { view: "create" } };
}

/** «Nuevo hub» (the title bar's menu → Hubs): a dialog of bond-board, which has the repo search. */
export function hubNewOverlay() {
  return { mod: "bond-board", kind: "dialog", modal: true, width: 820, height: 0.92, props: { view: "hub-new" } };
}

/** «Nuevo catálogo» (the title bar's menu → Catálogos): the same dialog, only its repo block. */
export function catalogNewOverlay() {
  return { mod: "bond-board", kind: "dialog", modal: true, width: 820, height: 0.8, props: { view: "catalog-new" } };
}

/**
 * Fixed hues bond uses outside the state palette (host badges, the favorite star, the
 * theme button), [light, dark]: readable on either theme, never a hex that only suits one.
 */
const MARK_HEX = {
  github: ["#6d28d9", "#a78bfa"],
  azure: ["#0067b8", "#3b9cff"],
  jira: ["#0055cc", "#579dff"],
  star: ["#b45309", "#f5b301"],
  sun: ["#b45309", "#f59e0b"],
};

/** The color of mark `key` (github, azure, jira, star, sun) in theme `t`. */
export function markColor(t, key) {
  const hex = MARK_HEX[key];
  return hex ? hex[isDark(t) ? 1 : 0] : t.accent;
}
