// Themes for the welcome's «Your Bond» page: the same pieces as bond-titlebar's «Tema»
// (a frame mod can't import from a mod's folder; tests/mods keeps the copies identical).
// Pure JavaScript, no herdr or gpui imports.

/** The source of the themes to download in «Tema». Its themes are downloaded when the person picks one, not shipped. */
export const TERMINALCOLORS = "https://terminalcolors.com";


/** The terminalcolors.com grid of «Tema»: [slug, family, variant] (slug = <family>-<variant> on the site). */
export const THEME_PICKS = [
  ["catppuccin-mocha", "Catppuccin", "Mocha"], ["catppuccin-latte", "Catppuccin", "Latte"],
  ["dracula-default", "Dracula", ""], ["gruvbox-dark", "Gruvbox", "Dark"],
  ["nord-default", "Nord", ""], ["tokyo-night-default", "Tokyo Night", ""],
  ["rose-pine-default", "Rosé Pine", ""], ["rose-pine-dawn", "Rosé Pine", "Dawn"],
  ["kanagawa-wave", "Kanagawa", "Wave"], ["solarized-dark", "Solarized", "Dark"],
  ["solarized-light", "Solarized", "Light"], ["one-dark", "One", "Dark"],
  ["everforest-dark", "Everforest", "Dark"],
];


/** Where its Alacritty file is (it has every color a bond-app theme needs). */
export function themeDownloadUrl(slug) {
  return `${TERMINALCOLORS}/downloads/alacritty/${slug}.toml`;
}

/**
 * An Alacritty color scheme → a bond-app theme ({background, foreground, selection, cursor,
 * ansi[16]}; bond-app derives the panel colors). Null when a color is missing or malformed.
 */
export function themeFromAlacritty(text) {
  const sections = {};
  let current = null;
  for (const raw of String(text ?? "").split("\n")) {
    const line = raw.replace(/#(?![0-9a-fA-F]{6}\b).*$/, "").trim();
    const sec = /^\[([a-z.]+)\]$/.exec(line);
    if (sec) { current = sec[1]; sections[current] = sections[current] ?? {}; continue; }
    const kv = /^([a-z_]+)\s*=\s*["']?(#[0-9a-fA-F]{6})["']?$/.exec(line);
    if (kv && current) sections[current][kv[1]] = kv[2].toLowerCase();
  }
  const primary = sections["colors.primary"] ?? {};
  const normal = sections["colors.normal"] ?? {};
  const bright = sections["colors.bright"] ?? {};
  const names = ["black", "red", "green", "yellow", "blue", "magenta", "cyan", "white"];
  const ansi = [...names.map((n) => normal[n]), ...names.map((n) => bright[n])];
  if (!primary.background || !primary.foreground || ansi.some((c) => !c)) return null;
  return {
    background: primary.background,
    foreground: primary.foreground,
    selection: sections["colors.selection"]?.background ?? ansi[8],
    cursor: sections["colors.cursor"]?.cursor ?? primary.foreground,
    ansi,
  };
}

/** A light background (its relative luminance), for the Claros / Oscuros filter. */
export function isLightTheme(th) {
  const hex = String(th?.background ?? "").replace("#", "");
  if (hex.length !== 6) return false;
  const [r, g, b] = [0, 2, 4].map((i) => parseInt(hex.slice(i, i + 2), 16) / 255);
  return 0.2126 * r + 0.7152 * g + 0.0722 * b > 0.5;
}

/**
 * The installed theme that is showing (bond-app does not name it): the one whose background,
 * foreground and accent are the window's. Null when none matches (colors overridden).
 */
export function activeTheme(list, colors) {
  const keys = ["background", "foreground", "accent"];
  const hit = (list ?? []).find((th) => keys.every((k) => String(th?.colors?.[k] ?? "").toLowerCase() === String(colors?.[k] ?? "").toLowerCase()));
  return hit ? hit.name : null;
}

/**
 * The appearance a theme sets when picked: a pair (Bond's light and dark) follows the system,
 * a light theme keeps Bond light and a dark one keeps it dark, whatever the system shows.
 */
export function appearanceFor(card) {
  if (card?.both) return "system";
  return card?.light ? "light" : "dark";
}
