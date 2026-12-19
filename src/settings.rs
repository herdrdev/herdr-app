//! Live settings and the resolved layout look, including persisted app zoom.
//!
//! A theme is a palette plus optional color overrides: a built-in preset
//! (graphite, ink, moss, paper) or `themes/<name>.json`. Chrome colors are
//! derived from the palette (dark or light by its background), so every
//! theme is consistent and overrides only need what they change.

use crate::vt::Rgb;
use gpui::{Hsla, Pixels, Rgba, px};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Mutex;

/// A terminal palette, as herdr-app shipped them.
#[derive(Clone)]
struct Palette {
    background: u32,
    foreground: u32,
    selection: u32,
    cursor: Option<u32>,
    ansi: [u32; 16],
    /// working, blocked, done: the presets pick their own; theme files take
    /// them from ansi (yellow, red, blue). Idle is grey: it needs nobody.
    status: Option<[u32; 3]>,
}

const DARK_STATUS: Option<[u32; 3]> = Some([0xe5c07b, 0xf0705f, 0x76a8ff]);

const GRAPHITE: Palette = Palette {
    background: 0x17191d,
    foreground: 0xd2d4d9,
    selection: 0x394454,
    cursor: None,
    status: DARK_STATUS,
    ansi: [
        0x45484f, 0xdc8c95, 0xa6bd91, 0xd8be87, 0x96b2d7, 0xb5a2ce, 0x8cbdc3, 0xd2d4d9, 0x818793, 0xf0a5ad, 0xbad5a2, 0xead2a1, 0xb0cbef,
        0xcbb7e6, 0xa4d5db, 0xf0f0f2,
    ],
};
const INK: Palette = Palette {
    background: 0x111720,
    foreground: 0xcdd6e4,
    selection: 0x344861,
    cursor: None,
    status: DARK_STATUS,
    ansi: [
        0x414b5a, 0xe58c9a, 0x89c5aa, 0xd9be82, 0x91b6ee, 0xb9a0e2, 0x85c4d0, 0xcdd6e4, 0x7f91a7, 0xf5a5b2, 0xa5dec3, 0xedd39c, 0xaccbfa,
        0xd0b7f4, 0xa0dce5, 0xf0f5fc,
    ],
};
const MOSS: Palette = Palette {
    background: 0x151c19,
    foreground: 0xcdd7ce,
    selection: 0x354a40,
    cursor: None,
    status: DARK_STATUS,
    ansi: [
        0x435248, 0xdf978d, 0xa0c4a2, 0xd4bc8b, 0x99b9cd, 0xbba4c8, 0x8bbdb5, 0xcdd7ce, 0x82968a, 0xf1afa3, 0xb8dab9, 0xe9d2a5, 0xb1d0e2,
        0xd1bddc, 0xa4d6ca, 0xeff5ee,
    ],
};

/// Light: white paper, dark ink. Every ANSI color stays readable on white
/// (bright white is ink, not white: programs write it as "strong" text).
const PAPER: Palette = Palette {
    background: 0xffffff,
    foreground: 0x25272c,
    selection: 0xcfdcf5,
    cursor: Some(0x25272c),
    status: Some([0x9a6700, 0xc93c2c, 0x2f6fe4]),
    ansi: [
        0x25272c, 0xc62a2a, 0x1a7f37, 0x8f5d00, 0x1f62d0, 0x7a45c8, 0x0f6f74, 0x5f6068, 0x7b7e87, 0xd1242f, 0x1f883d, 0x9a6700, 0x0969da,
        0x8250df, 0x1b7c83, 0x111214,
    ],
};

pub const PRESETS: &[&str] = &["graphite", "ink", "moss", "paper"];

/// The theme a layout without one shows, by appearance.
pub const DEFAULT_DARK: &str = "graphite";
pub const DEFAULT_LIGHT: &str = "paper";

fn preset(name: &str) -> Option<&'static Palette> {
    match name {
        "graphite" => Some(&GRAPHITE),
        "ink" => Some(&INK),
        "moss" => Some(&MOSS),
        "paper" => Some(&PAPER),
        _ => None,
    }
}

/// The shipped theme files (defaults/themes), written to `themes/` when missing.
const THEMES: &[(&str, &str)] = &[
    ("atom-one-dark", include_str!("../defaults/themes/atom-one-dark.json")),
    ("win98", include_str!("../defaults/themes/win98.json")),
];
pub const SHIPPED_THEMES: &[&str] = &["atom-one-dark", "win98"];

/// `themes/<name>.json`: a palette, plus `colors` overrides like settings.json's.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ThemeFile {
    background: String,
    foreground: String,
    selection: String,
    cursor: Option<String>,
    ansi: [String; 16],
    #[serde(default)]
    colors: BTreeMap<String, String>,
}

fn theme_path(name: &str) -> std::path::PathBuf {
    crate::mods::app_dir().join("themes").join(format!("{name}.json"))
}

// Only these exact shipped versions may be replaced; personal themes stay intact.
const PREVIOUS_THEMES: &[(&str, &str)] = &[
    ("atom-one-dark", r##"{
  "background": "#21252b",
  "foreground": "#abb2bf",
  "selection": "#323844",
  "cursor": "#abb2bf",
  "ansi": [
    "#21252b", "#e06c75", "#98c379", "#e5c07b", "#61afef", "#c678dd", "#56b6c2", "#abb2bf",
    "#767676", "#e06c75", "#98c379", "#e5c07b", "#61afef", "#c678dd", "#56b6c2", "#abb2bf"
  ]
}
"##),
    ("win98", r##"{
  "background": "#ffffff",
  "foreground": "#c0c0c0",
  "selection": "#000080",
  "cursor": "#c0c0c0",
  "ansi": [
    "#000000", "#aa0000", "#00aa00", "#aa5500", "#0000aa", "#aa00aa", "#00aaaa", "#aaaaaa",
    "#555555", "#ff5555", "#55ff55", "#ffff55", "#5555ff", "#ff55ff", "#55ffff", "#ffffff"
  ],
  "colors": {
    "foreground": "#000000",
    "surface": "#c0c0c0",
    "popover": "#c0c0c0",
    "raised": "#dfdfdf",
    "hover": "#dfdfdf",
    "border": "#808080",
    "input": "#ffffff",
    "muted": "#404040",
    "dim": "#808080",
    "accent": "#000080",
    "accent_foreground": "#ffffff",
    "ring": "#000000",
    "working": "#808000",
    "blocked": "#ff0000",
    "done": "#0000ff",
    "idle": "#808080",
    "unknown": "#808080"
  }
}
"##),
];

pub fn install_themes() {
    let _ = std::fs::create_dir_all(crate::mods::app_dir().join("themes"));
    for (name, text) in THEMES {
        install_theme(&theme_path(name), name, text);
    }
}

fn install_theme(path: &std::path::Path, name: &str, text: &str) {
    let previous = PREVIOUS_THEMES.iter().find(|(n, _)| *n == name).map(|(_, s)| *s);
    if !path.exists() || std::fs::read_to_string(path).ok().as_deref().is_some_and(|s| Some(s) == previous) {
        let _ = crate::persist::write_atomic(path, text.as_bytes());
    }
}

/// A theme by name: a preset, or `themes/<name>.json`.
fn palette(name: &str) -> Result<(Palette, BTreeMap<String, String>), String> {
    if let Some(p) = preset(name) {
        return Ok((p.clone(), BTreeMap::new()));
    }
    let path = theme_path(name);
    let text = std::fs::read_to_string(&path)
        .map_err(|_| format!("theme {name:?} is not one of {} and there is no themes/{name}.json", PRESETS.join(", ")))?;
    parse_theme_file(name, &text)
}

fn parse_theme_file(name: &str, text: &str) -> Result<(Palette, BTreeMap<String, String>), String> {
    let f: ThemeFile = serde_json::from_str(text).map_err(|e| format!("themes/{name}.json: {e}"))?;
    let c = |k: &str, v: &str| {
        let h = v.trim().trim_start_matches('#');
        (h.len() == 6).then(|| u32::from_str_radix(h, 16).ok()).flatten().ok_or(format!("themes/{name}.json: {k} {v:?} is not #rrggbb"))
    };
    let mut ansi = [0; 16];
    for (i, v) in f.ansi.iter().enumerate() {
        ansi[i] = c(&format!("ansi[{i}]"), v)?;
    }
    for (k, v) in &f.colors {
        if parse_hex(v).is_none() {
            return Err(format!("themes/{name}.json: colors.{k}: {v:?} is not #rrggbb or #rrggbbaa"));
        }
    }
    let cursor = f.cursor.as_deref().map(|v| c("cursor", v)).transpose()?;
    let p = Palette {
        background: c("background", &f.background)?,
        foreground: c("foreground", &f.foreground)?,
        selection: c("selection", &f.selection)?,
        cursor,
        ansi,
        status: None,
    };
    Ok((p, f.colors))
}

#[test]
fn shipped_theme_upgrades_preserve_personal_edits() {
    let root = std::env::temp_dir().join(format!("herdr-theme-upgrades-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    for (name, previous) in PREVIOUS_THEMES {
        let path = root.join(format!("{name}.json"));
        let current = THEMES.iter().find(|(n, _)| n == name).unwrap().1;
        install_theme(&path, name, current);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), current);
        std::fs::write(&path, previous).unwrap();
        install_theme(&path, name, current);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), current);
        let edited = previous.replace("#abb2bf", "#abcdef").replace("#c0c0c0", "#abcdef");
        std::fs::write(&path, &edited).unwrap();
        install_theme(&path, name, current);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), edited);
        std::fs::remove_file(&path).unwrap();
    }
    std::fs::remove_dir(root).unwrap();
}

#[test]
fn shipped_theme_files() {
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("defaults/themes");
    let mut found = std::collections::BTreeSet::new();
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|s| s.to_str()) != Some("json") { continue; }
        let name = path.file_stem().unwrap().to_str().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        parse_theme_file(name, &text).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(THEMES.iter().find(|(n, _)| *n == name).unwrap().1, text);
        found.insert(name.to_owned());
    }
    assert_eq!(found, THEMES.iter().map(|(n, _)| n.to_string()).collect());
    assert_eq!(found, SHIPPED_THEMES.iter().map(|n| n.to_string()).collect());
}

/// Whether `name` is a theme that can be shown.
pub fn theme_exists(name: &str) -> bool {
    palette(name).is_ok()
}

/// Whether a theme is light (by its background), for picking its half of a pair.
pub fn theme_is_light(name: &str) -> bool {
    palette(name).map(|(p, _)| is_light(p.background)).unwrap_or(false)
}

fn is_light(c: u32) -> bool {
    let ch = |s: u32| ((c >> s) & 255) as f32 / 255.0;
    0.2126 * ch(16) + 0.7152 * ch(8) + 0.0722 * ch(0) > 0.5
}

/// Every theme that can be shown, presets first, each with its colors
/// (the settings screen draws them as swatches).
pub fn themes() -> Vec<(String, Theme)> {
    let mut files: Vec<String> = std::fs::read_dir(crate::mods::app_dir().join("themes"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.strip_suffix(".json").map(str::to_owned))
        .filter(|n| !PRESETS.contains(&n.as_str()))
        .collect();
    files.sort();
    PRESETS
        .iter()
        .map(|n| n.to_string())
        .chain(files)
        .filter_map(|n| palette(&n).ok().map(|(p, o)| (n, resolve(&p, &o))))
        .collect()
}

fn hex(c: u32) -> String {
    format!("#{c:06x}")
}

fn mix(a: u32, b: u32, t: f32) -> u32 {
    [16, 8, 0].iter().fold(0, |acc, s| {
        let (x, y) = (((a >> s) & 255) as f32, ((b >> s) & 255) as f32);
        acc | (((x * (1.0 - t) + y * t).round() as u32) << s)
    })
}

/// Every color the app and mods use, resolved. Values are `#rrggbb` or `#rrggbbaa`.
pub type Theme = BTreeMap<String, String>;

/// The panel colors around a palette. `chrome` (sidebars, bars) and
/// `canvas` (behind cards) step away from the terminal's background:
/// darker on a dark theme, toward warm grey on a light one.
fn resolve(p: &Palette, overrides: &BTreeMap<String, String>) -> Theme {
    let bg = p.background;
    let light = is_light(bg);
    let fg = if light { 0x1b1b1e } else { 0xeeeeef };
    let [working, blocked, done] = p.status.unwrap_or([p.ansi[3], p.ansi[1], p.ansi[4]]);
    let (popover, raised, hover, selected, border, input, canvas, chrome) = if light {
        let warm = 0xe8e8e2;
        (hex(bg), hex(mix(bg, 0, 0.035)), "#0000000c".into(), "#00000012".into(), "#00000017".into(), "#00000026".into(), mix(bg, warm, 0.2), mix(bg, warm, 0.6))
    } else {
        (
            hex(mix(bg, 0xffffff, 0.06)),
            hex(mix(bg, 0xffffff, 0.09)),
            "#ffffff0e".into(),
            "#ffffff17".into(),
            "#ffffff18".into(),
            "#ffffff24".into(),
            mix(bg, 0, 0.16),
            mix(bg, 0, 0.32),
        )
    };
    let mut t: Theme = [
        ("background", hex(bg)),
        ("terminal_foreground", hex(p.foreground)),
        ("foreground", hex(fg)),
        ("surface", hex(bg)),
        ("canvas", hex(canvas)),
        ("chrome", hex(chrome)),
        ("popover", popover),
        ("raised", raised),
        ("hover", hover),
        ("selected", selected),
        ("border", border),
        ("input", input),
        ("muted", hex(mix(bg, fg, if light { 0.66 } else { 0.6 }))),
        ("dim", hex(mix(bg, fg, if light { 0.56 } else { 0.38 }))),
        ("accent", hex(p.ansi[4])),
        ("accent_foreground", hex(bg)),
        ("solid", hex(fg)),
        ("solid_foreground", hex(if light { 0xffffff } else { mix(bg, 0, 0.28) })),
        ("ring", hex(mix(bg, fg, 0.7))),
        ("selection", hex(p.selection)),
        ("cursor", hex(p.cursor.unwrap_or(p.foreground))),
        ("working", hex(working)),
        ("blocked", hex(blocked)),
        ("done", hex(done)),
        ("idle", hex(mix(bg, fg, 0.38))),
        ("unknown", hex(mix(bg, fg, 0.38))),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v))
    .collect();
    for (i, c) in p.ansi.iter().enumerate() {
        t.insert(format!("ansi{i}"), hex(*c));
    }
    for (k, v) in overrides {
        t.insert(k.clone(), v.clone());
    }
    t
}

fn default_port() -> u16 { 22 }

/// One remote herdr-core target (SSH host or local Docker container).
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum RemoteEntry {
    Ssh {
        name: String,
        host: String,
        port: u16,
        user: String,
        key: String,
    },
    Docker {
        name: String,
        container: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        user: Option<String>,
    },
}

impl RemoteEntry {
    pub fn name(&self) -> &str {
        match self {
            Self::Ssh { name, .. } | Self::Docker { name, .. } => name,
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Self::Ssh { .. } => "ssh",
            Self::Docker { .. } => "docker",
        }
    }

    pub fn is_docker(&self) -> bool {
        matches!(self, Self::Docker { .. })
    }

    pub fn is_ssh(&self) -> bool {
        matches!(self, Self::Ssh { .. })
    }

    fn normalized(self) -> Self {
        match self {
            Self::Docker { name, container, user } => Self::Docker {
                name,
                container,
                user: user.filter(|u| !u.is_empty()),
            },
            other => other,
        }
    }
}

impl Default for RemoteEntry {
    fn default() -> Self {
        Self::Ssh {
            name: String::new(),
            host: String::new(),
            port: default_port(),
            user: String::new(),
            key: String::new(),
        }
    }
}

impl<'de> Deserialize<'de> for RemoteEntry {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = serde_json::Value::deserialize(deserializer)?;
        let Some(obj) = value.as_object() else {
            return Err(serde::de::Error::custom("remote entry must be an object"));
        };
        let kind = match obj.get("kind") {
            None => "ssh",
            Some(v) => match v.as_str() {
                Some("ssh") => "ssh",
                Some("docker") => "docker",
                Some(other) => return Err(serde::de::Error::custom(format!("unknown remote kind {other:?}"))),
                None => return Err(serde::de::Error::custom("remote kind must be a string")),
            },
        };
        match kind {
            "ssh" => {
                #[derive(Deserialize, Default)]
                #[serde(default)]
                struct RawSsh {
                    name: String,
                    host: String,
                    #[serde(default = "default_port")]
                    port: u16,
                    user: String,
                    key: String,
                }
                let raw = RawSsh::deserialize(value).map_err(serde::de::Error::custom)?;
                Ok(RemoteEntry::Ssh {
                    name: raw.name,
                    host: raw.host,
                    port: raw.port,
                    user: raw.user,
                    key: raw.key,
                })
            }
            "docker" => {
                #[derive(Deserialize, Default)]
                #[serde(default)]
                struct RawDocker {
                    name: String,
                    container: String,
                    user: Option<serde_json::Value>,
                }
                let raw = RawDocker::deserialize(value).map_err(serde::de::Error::custom)?;
                let user = match raw.user {
                    None | Some(serde_json::Value::Null) => None,
                    Some(serde_json::Value::String(s)) => {
                        if s.is_empty() { None } else { Some(s) }
                    }
                    Some(_) => return Err(serde::de::Error::custom("docker user must be a string")),
                };
                Ok(RemoteEntry::Docker {
                    name: raw.name,
                    container: raw.container,
                    user,
                })
            }
            _ => unreachable!(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct RemoteEntryError {
    pub raw_name: Option<String>,
    pub raw_value: serde_json::Value,
    pub detail: String,
}

/// settings.json: preferences used where a layout leaves its look unset.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Person {
    /// How big the whole app is drawn (1 = as designed). The zoom keys change it.
    pub zoom: f32,
    pub sounds: Sounds,
    #[serde(skip_serializing_if = "NotificationDelivery::is_in_app")]
    pub notifications: NotificationDelivery,
    /// The herdr-core to use, when it isn't where Herdr looks (core_bin.rs).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub core: Option<String>,
    /// Windows only: the WSL distribution that runs "This computer" (wsl.rs).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wsl: Option<String>,
    /// Fonts for layouts that don't set their own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font_size: Option<f32>,
    /// The terminals' text weight, 100 to 900.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font_weight: Option<u16>,
    /// The terminals' bold text weight, 100 to 900.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font_weight_bold: Option<u16>,
    /// Enable programming ligatures in terminal fonts.
    pub font_ligatures: bool,
    /// Reorder right-to-left text in terminal panes.
    pub terminal_rtl: bool,
    /// Cell height multiplier, 0.8..2.
    pub terminal_line_height: f32,
    /// Cell width multiplier, 0.8..2.
    pub terminal_cell_width: f32,
    /// Wheel and trackpad scroll multiplier, 0.1..5.
    pub terminal_scroll_speed: f32,
    /// The panels' font (their sizes follow zoom).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ui_font: Option<String>,
    /// Anonymous usage data (telemetry.rs). On unless set to false.
    #[serde(skip_serializing_if = "is_true")]
    pub telemetry: bool,
    /// Allow terminal programs (including remote ones) to copy text locally.
    #[serde(skip_serializing_if = "is_true")]
    pub clipboard_write: bool,
    /// Copy a mouse selection to the clipboard when the button is released.
    #[serde(skip_serializing_if = "is_true")]
    pub copy_on_select: bool,
    /// A draggable scroll position thumb at a terminal pane's right edge.
    #[serde(skip_serializing_if = "is_true")]
    pub pane_scrollbars: bool,
    /// Minimum terminal text contrast ratio; 1 leaves program colors unchanged.
    pub minimum_contrast: f32,
    /// macOS Option sends Alt shortcuts, or follows the keyboard layout.
    #[serde(skip_serializing_if = "OptionAsAlt::is_auto")]
    pub option_as_alt: OptionAsAlt,
    /// Light or dark: the system's, or one always.
    #[serde(skip_serializing_if = "Appearance::is_system")]
    pub appearance: Appearance,
    #[serde(skip_serializing_if = "UpdateMode::is_auto")]
    pub updates: UpdateMode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub theme: Option<crate::layout::ThemeChoice>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub colors: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "serde_json::Value::is_null")]
    pub layouts: serde_json::Value,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub remotes: Vec<RemoteEntry>,
    #[serde(skip)]
    pub remote_errors: Vec<RemoteEntryError>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_remote: Option<String>,
    #[serde(skip)]
    pub active_remote_error: Option<RemoteEntryError>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UpdateMode {
    #[default]
    Auto,
    Notify,
    Off,
}

impl UpdateMode {
    fn is_auto(&self) -> bool {
        *self == Self::Auto
    }
}

impl Appearance {
    fn is_system(&self) -> bool {
        *self == Appearance::System
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OptionAsAlt {
    #[default]
    Auto,
    Off,
    On,
    Left,
    Right,
}

impl OptionAsAlt {
    fn is_auto(&self) -> bool {
        *self == Self::Auto
    }
}

fn is_true(b: &bool) -> bool {
    *b
}

impl Default for Person {
    fn default() -> Self {
        Person {
            zoom: 1.0,
            sounds: Sounds::default(),
            notifications: NotificationDelivery::default(),
            core: None,
            wsl: None,
            font: None,
            font_size: None,
            font_weight: None,
            font_weight_bold: None,
            font_ligatures: false,
            terminal_rtl: false,
            terminal_line_height: 1.0,
            terminal_cell_width: 1.0,
            terminal_scroll_speed: 1.0,
            ui_font: None,
            telemetry: true,
            clipboard_write: true,
            copy_on_select: true,
            pane_scrollbars: true,
            minimum_contrast: 1.0,
            option_as_alt: OptionAsAlt::Auto,
            appearance: Appearance::System,
            updates: UpdateMode::Auto,
            theme: None,
            colors: BTreeMap::new(),
            layouts: serde_json::Value::Null,
            remotes: Vec::new(),
            remote_errors: Vec::new(),
            active_remote: None,
            active_remote_error: None,
        }
    }
}

fn default_zoom() -> f32 { 1.0 }
fn default_line_height() -> f32 { 1.0 }
fn default_cell_width() -> f32 { 1.0 }
fn default_scroll_speed() -> f32 { 1.0 }
fn default_min_contrast() -> f32 { 1.0 }
fn default_true() -> bool { true }

impl<'de> Deserialize<'de> for Person {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct RawPerson {
            #[serde(default = "default_zoom")]
            zoom: f32,
            #[serde(default)]
            sounds: Sounds,
            #[serde(default)]
            notifications: NotificationDelivery,
            core: Option<String>,
            wsl: Option<String>,
            font: Option<String>,
            font_size: Option<f32>,
            font_weight: Option<u16>,
            font_weight_bold: Option<u16>,
            #[serde(default)]
            font_ligatures: bool,
            #[serde(default)]
            terminal_rtl: bool,
            #[serde(default = "default_line_height")]
            terminal_line_height: f32,
            #[serde(default = "default_cell_width")]
            terminal_cell_width: f32,
            #[serde(default = "default_scroll_speed")]
            terminal_scroll_speed: f32,
            ui_font: Option<String>,
            #[serde(default = "default_true")]
            telemetry: bool,
            #[serde(default = "default_true")]
            clipboard_write: bool,
            #[serde(default = "default_true")]
            copy_on_select: bool,
            #[serde(default = "default_true")]
            pane_scrollbars: bool,
            #[serde(default = "default_min_contrast")]
            minimum_contrast: f32,
            #[serde(default)]
            option_as_alt: OptionAsAlt,
            #[serde(default)]
            appearance: Appearance,
            #[serde(default)]
            updates: UpdateMode,
            theme: Option<crate::layout::ThemeChoice>,
            #[serde(default)]
            colors: BTreeMap<String, String>,
            #[serde(default)]
            layouts: serde_json::Value,
            #[serde(default)]
            remotes: Vec<serde_json::Value>,
            #[serde(default)]
            active_remote: Option<serde_json::Value>,
        }
        let raw = RawPerson::deserialize(deserializer)?;
        let (remotes, remote_errors) = parse_remotes(raw.remotes);
        let (active_remote, active_remote_error) = match raw.active_remote {
            Some(v) if v.is_null() => (None, None),
            Some(v) if v.is_string() => {
                let raw_str = v.as_str().unwrap();
                let s = raw_str.trim().to_owned();
                if s.is_empty() {
                    (None, Some(RemoteEntryError { raw_name: None, raw_value: v.clone(), detail: "active_remote must not be blank".into() }))
                } else { (Some(s), None) }
            },
            Some(other) => (None, Some(RemoteEntryError { raw_name: None, raw_value: other.clone(), detail: format!("active_remote must be a string, got {}", other) })),
            None => (None, None),
        };
        Ok(Person {
            zoom: raw.zoom,
            sounds: raw.sounds,
            notifications: raw.notifications,
            core: raw.core,
            wsl: raw.wsl,
            font: raw.font,
            font_size: raw.font_size,
            font_weight: raw.font_weight,
            font_weight_bold: raw.font_weight_bold,
            font_ligatures: raw.font_ligatures,
            terminal_rtl: raw.terminal_rtl,
            terminal_line_height: raw.terminal_line_height,
            terminal_cell_width: raw.terminal_cell_width,
            terminal_scroll_speed: raw.terminal_scroll_speed,
            ui_font: raw.ui_font,
            telemetry: raw.telemetry,
            clipboard_write: raw.clipboard_write,
            copy_on_select: raw.copy_on_select,
            pane_scrollbars: raw.pane_scrollbars,
            minimum_contrast: raw.minimum_contrast,
            option_as_alt: raw.option_as_alt,
            appearance: raw.appearance,
            updates: raw.updates,
            theme: raw.theme,
            colors: raw.colors,
            layouts: raw.layouts,
            remotes,
            remote_errors,
            active_remote,
            active_remote_error,
        })
    }
}

fn is_valid_docker_container(s: &str) -> bool {
    let mut bytes = s.bytes();
    let Some(first) = bytes.next() else { return false };
    first.is_ascii_alphanumeric() && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

fn is_valid_docker_user_segment(s: &str) -> bool {
    let mut bytes = s.bytes();
    let Some(first) = bytes.next() else { return false };
    (first.is_ascii_alphanumeric() || first == b'_') && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

fn is_valid_docker_user(s: &str) -> bool {
    match s.split_once(':') {
        Some((user, group)) => is_valid_docker_user_segment(user) && is_valid_docker_user_segment(group),
        None => is_valid_docker_user_segment(s),
    }
}

pub fn validate_remote_entry(entry: &RemoteEntry) -> Result<(), String> {
    let name = entry.name();
    if name.trim().is_empty() {
        return Err("name is required".into());
    }
    if name != name.trim() {
        return Err("name must not have leading or trailing whitespace".into());
    }
    match entry {
        RemoteEntry::Ssh { host, port, user, key, .. } => {
            if host.trim().is_empty() {
                return Err("host is required".into());
            }
            if host.starts_with('-') {
                return Err("host must not start with '-'".into());
            }
            if !is_valid_host(host) {
                return Err("host contains invalid characters".into());
            }
            if user.trim().is_empty() {
                return Err("user is required".into());
            }
            if user != user.trim() {
                return Err("user must not have leading or trailing whitespace".into());
            }
            if user.starts_with('-') {
                return Err("user must not start with '-'".into());
            }
            if !is_valid_host(user) {
                return Err("user contains invalid characters".into());
            }
            if key.trim().is_empty() {
                return Err("key is required".into());
            }
            if *port == 0 {
                return Err("port must be 1-65535".into());
            }
        }
        RemoteEntry::Docker { container, user, .. } => {
            if container.trim().is_empty() {
                return Err("container is required".into());
            }
            if container != container.trim() {
                return Err("container must not have leading or trailing whitespace".into());
            }
            if !is_valid_docker_container(container) {
                return Err("container must start with an alphanumeric character and contain only letters, digits, '.', '_', or '-'".into());
            }
            if let Some(user) = user && !user.is_empty() {
                if user != user.trim() {
                    return Err("user must not have leading or trailing whitespace".into());
                }
                if !is_valid_docker_user(user) {
                    return Err("user must match <name-or-uid>[:<group-or-gid>]".into());
                }
            }
        }
    }
    Ok(())
}

fn is_valid_host(s: &str) -> bool {
    if s.starts_with('[') && s.ends_with(']') {
        let inner = &s[1..s.len()-1];
        if inner.is_empty() { return false; }
        // Must be valid IPv6 address
        return inner.parse::<std::net::Ipv6Addr>().is_ok();
    }
    if s.is_empty() { return false; }
    s.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-')
}

pub fn parse_remotes(raw: Vec<serde_json::Value>) -> (Vec<RemoteEntry>, Vec<RemoteEntryError>) {
    let mut valid = Vec::new();
    let mut errors = Vec::new();
    let mut seen_names: std::collections::HashSet<String> = std::collections::HashSet::new();
    for value in raw {
        let raw_name = value.get("name").and_then(|v| v.as_str()).map(|s| s.to_owned());
        // First-occurrence-wins: if raw_name already seen (valid or malformed), this entry is duplicate
        if let Some(name) = &raw_name {
            if seen_names.contains(name) {
                // Preserve original Value, not re-serialized entry, to keep unknown fields
                errors.push(RemoteEntryError { raw_name: raw_name.clone(), raw_value: value, detail: "duplicate name".into() });
                continue;
            }
        }
        match serde_json::from_value::<RemoteEntry>(value.clone()) {
            Ok(entry) => {
                // Validate further
                if let Err(detail) = validate_remote_entry(&entry) {
                    if let Some(name) = &raw_name {
                        seen_names.insert(name.clone());
                    }
                    errors.push(RemoteEntryError { raw_name, raw_value: value, detail });
                    continue;
                }
                // Valid and not duplicate: record
                seen_names.insert(entry.name().to_owned());
                valid.push(entry);
            }
            Err(e) => {
                if let Some(name) = &raw_name {
                    seen_names.insert(name.clone());
                }
                errors.push(RemoteEntryError { raw_name, raw_value: value, detail: e.to_string() });
            }
        }
    }
    (valid, errors)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotificationDelivery {
    #[default]
    InApp,
    System,
}

impl NotificationDelivery {
    fn is_in_app(&self) -> bool {
        *self == Self::InApp
    }
}

/// What the app runs with: the shown layout's look over the defaults, at
/// the person's zoom. Everything reads this one value.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub font_family: String,
    pub font_size: f32,
    /// The terminals' text weight.
    pub font_weight: u16,
    /// The terminals' bold text weight.
    pub font_weight_bold: u16,
    pub font_ligatures: bool,
    pub terminal_rtl: bool,
    /// Cell height multiplier, 0.8..2.
    pub terminal_line_height: f32,
    /// Cell width multiplier, 0.8..2.
    pub terminal_cell_width: f32,
    /// Wheel and trackpad scroll multiplier, 0.1..5.
    pub terminal_scroll_speed: f32,
    pub ui_font_family: String,
    pub ui_font_size: f32,
    /// How big the whole app is drawn (1 = as designed). The zoom keys change it.
    pub zoom: f32,
    /// The theme showing: a preset or a file in themes/.
    pub theme: String,
    /// The layout's theme for each appearance (the same one twice when it names one).
    pub theme_light: String,
    pub theme_dark: String,
    /// Whether the window is dark now (the person's `appearance`, else the system's).
    pub dark: bool,
    /// Any theme color by name (see `theme()` in herdr.d.ts), `#rrggbb` or `#rrggbbaa`.
    pub colors: BTreeMap<String, String>,
    /// A draggable scroll position thumb at a terminal pane's right edge.
    pub pane_scrollbars: bool,
    /// Space between a terminal's edge and its text, in px: [x, y].
    pub terminal_padding: [f32; 2],
    /// 0..1: below 1, what's behind a terminal shows through.
    pub terminal_opacity: f32,
    pub clipboard_write: bool,
    pub copy_on_select: bool,
    pub minimum_contrast: f32,
    pub option_as_alt: OptionAsAlt,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wsl: Option<String>,
    pub sounds: Sounds,
}

/// Attention sounds: when an agent needs you, and when one finished while you
/// weren't looking. `done` / `blocked`: an MP3 file instead of the bundled one
/// (absolute, or relative to ~/.config/herdr-app).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sounds {
    pub enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub done: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocked: Option<String>,
}

impl Default for Sounds {
    fn default() -> Self {
        Sounds { enabled: true, done: None, blocked: None }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            font_family: DEFAULT_FONT.into(),
            font_size: 14.0,
            font_weight: 500,
            font_weight_bold: 700,
            font_ligatures: false,
            terminal_rtl: false,
            terminal_line_height: 1.0,
            terminal_cell_width: 1.0,
            terminal_scroll_speed: 1.0,
            ui_font_family: "Geist".into(),
            ui_font_size: 13.0,
            zoom: 1.0,
            theme: DEFAULT_DARK.into(),
            theme_light: DEFAULT_LIGHT.into(),
            theme_dark: DEFAULT_DARK.into(),
            dark: true,
            colors: BTreeMap::new(),
            pane_scrollbars: true,
            terminal_padding: [10.0, 6.0],
            terminal_opacity: 1.0,
            clipboard_write: true,
            copy_on_select: true,
            minimum_contrast: 1.0,
            option_as_alt: OptionAsAlt::Auto,
            wsl: crate::wsl::active().map(str::to_owned),
            sounds: Sounds::default(),
        }
    }
}

impl Settings {
    pub fn compose(person: &Person, look: &crate::layout::Look, system_dark: bool) -> Settings {
        let d = Settings::default();
        let mut colors = person.colors.clone();
        colors.extend(look.colors.clone().unwrap_or_default());
        let dark = match person.appearance {
            Appearance::System => system_dark,
            Appearance::Light => false,
            Appearance::Dark => true,
        };
        let (theme_light, theme_dark) = match look.theme.as_ref().or(person.theme.as_ref()) {
            Some(c) => (c.pick(false).to_owned(), c.pick(true).to_owned()),
            None => (DEFAULT_LIGHT.to_owned(), DEFAULT_DARK.to_owned()),
        };
        Settings {
            // The layout's own, else the person's, else Herdr's.
            font_family: look.font.clone().or(person.font.clone()).unwrap_or(d.font_family),
            font_size: look.font_size.or(person.font_size).unwrap_or(d.font_size),
            font_weight: look.font_weight.or(person.font_weight).unwrap_or(d.font_weight),
            font_weight_bold: look.font_weight_bold.or(person.font_weight_bold).unwrap_or(d.font_weight_bold),
            font_ligatures: person.font_ligatures,
            terminal_rtl: person.terminal_rtl,
            terminal_line_height: look.terminal_line_height.unwrap_or(person.terminal_line_height).clamp(0.8, 2.0),
            terminal_cell_width: look.terminal_cell_width.unwrap_or(person.terminal_cell_width).clamp(0.8, 2.0),
            terminal_scroll_speed: look.terminal_scroll_speed.unwrap_or(person.terminal_scroll_speed).clamp(0.1, 5.0),
            ui_font_family: look.ui_font.clone().or(person.ui_font.clone()).unwrap_or(d.ui_font_family),
            ui_font_size: d.ui_font_size,
            zoom: person.zoom,
            theme: if dark { theme_dark.clone() } else { theme_light.clone() },
            theme_light,
            theme_dark,
            dark,
            colors,
            pane_scrollbars: person.pane_scrollbars,
            terminal_padding: look.terminal_padding.unwrap_or(d.terminal_padding),
            terminal_opacity: look.terminal_opacity.unwrap_or(1.0).clamp(0.0, 1.0),
            sounds: person.sounds.clone(),
            clipboard_write: person.clipboard_write,
            copy_on_select: person.copy_on_select,
            minimum_contrast: person.minimum_contrast,
            option_as_alt: person.option_as_alt,
            wsl: d.wsl,
        }
    }
}

pub fn parse_hex(s: &str) -> Option<Hsla> {
    let h = s.trim().trim_start_matches('#');
    let v = u32::from_str_radix(h, 16).ok()?;
    let (rgb, a) = match h.len() {
        6 => (v, 255),
        8 => (v >> 8, v & 255),
        _ => return None,
    };
    Some(
        Rgba {
            r: ((rgb >> 16) & 255) as f32 / 255.0,
            g: ((rgb >> 8) & 255) as f32 / 255.0,
            b: (rgb & 255) as f32 / 255.0,
            a: a as f32 / 255.0,
        }
        .into(),
    )
}

pub fn rgb(s: &str) -> Rgb {
    let h = s.trim().trim_start_matches('#');
    let v = u32::from_str_radix(&h[..h.len().min(6)], 16).unwrap_or(0xff00ff);
    Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

impl Settings {
    /// Problems an agent should hear about before the file is applied.
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        for name in [&self.theme_light, &self.theme_dark] {
            if let Err(e) = palette(name) {
                out.push(e);
            }
        }
        out.dedup();
        for (k, v) in &self.colors {
            if parse_hex(v).is_none() {
                out.push(format!("colors.{k}: {v:?} is not #rrggbb or #rrggbbaa"));
            }
        }
        if !(1.0..=21.0).contains(&self.minimum_contrast) {
            out.push(format!("minimum_contrast {} is outside 1..21", self.minimum_contrast));
        }
        for (key, weight) in [("font_weight", self.font_weight), ("font_weight_bold", self.font_weight_bold)] {
            if !(100..=900).contains(&weight) {
                out.push(format!("{key} {weight} is outside 100..900"));
            }
        }
        if !(6.0..=72.0).contains(&self.font_size) {
            out.push(format!("font_size {} is outside 6..72", self.font_size));
        }
        out
    }
}

pub fn path() -> std::path::PathBuf {
    crate::mods::app_dir().join("settings.json")
}

thread_local! {
    static CURRENT: RefCell<(Rc<Settings>, Rc<Theme>)> =
        RefCell::new((Rc::new(Settings::default()), Rc::new(resolve(&GRAPHITE, &BTreeMap::new()))));
}

const ZOOM_MIN: f32 = 0.5;
const ZOOM_MAX: f32 = 3.0;

pub fn get() -> Rc<Settings> {
    CURRENT.with(|c| c.borrow().0.clone())
}

/// The resolved theme: every color by name.
pub fn theme() -> Rc<Theme> {
    CURRENT.with(|c| c.borrow().1.clone())
}

const MISSING_COLOR: Hsla = gpui::hsla(0.83, 1.0, 0.5, 1.0);

/// A theme color as GPUI paint (magenta if missing, so mistakes show).
pub fn color(name: &str) -> Hsla {
    theme().get(name).and_then(|v| parse_hex(v)).unwrap_or(MISSING_COLOR)
}

/// A theme color name, or a literal `#rrggbb[aa]`.
pub fn color_or_literal(v: &str) -> Hsla {
    try_color(v).unwrap_or(MISSING_COLOR)
}

pub(crate) fn try_color(v: &str) -> Option<Hsla> {
    parse_hex(v).or_else(|| theme().get(v).and_then(|value| parse_hex(value)))
}

/// Reads settings.json (writing the defaults if it's missing), or says why it can't be used.
pub fn load_person() -> Result<Person, String> {
    let p = path();
    if !p.exists() {
        let _ = crate::persist::write_atomic(&p, serde_json::to_string_pretty(&Person::default()).unwrap() + "\n");
    }
    let text = std::fs::read_to_string(&p).map_err(|e| e.to_string())?;
    parse_person(&text)
}

#[derive(Default, Debug)]
pub struct ConnectionChoices {
    pub wsl: Option<String>,
    pub core: Option<String>,
    pub remotes: Vec<RemoteEntry>,
    pub remote_errors: Vec<RemoteEntryError>,
    pub active_remote: Option<String>,
    /// When active_remote is present but malformed (e.g. number/object), keep error for fail-closed
    pub active_remote_error: Option<RemoteEntryError>,
}

pub fn load_connection_choices() -> Result<ConnectionChoices, String> {
    let text = std::fs::read_to_string(path()).map_err(|e| e.to_string())?;
    parse_connection_choices(&text)
}

fn parse_connection_choices(text: &str) -> Result<ConnectionChoices, String> {
    // Per-entry isolation: read remotes as Vec<Value> to avoid whole-file failure
    let raw: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let wsl = raw.get("wsl").and_then(|v| v.as_str()).map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
    let core = raw.get("core").and_then(|v| v.as_str()).map(|s| s.to_owned());
    let (active_remote, active_remote_error) = match raw.get("active_remote") {
        Some(v) if v.is_null() => (None, None),
        Some(v) if v.is_string() => {
            let raw_str = v.as_str().unwrap();
            let s = raw_str.trim().to_owned();
            if s.is_empty() {
                (None, Some(RemoteEntryError { raw_name: None, raw_value: v.clone(), detail: "active_remote must not be blank".into() }))
            } else { (Some(s), None) }
        },
        Some(other) => (None, Some(RemoteEntryError { raw_name: None, raw_value: other.clone(), detail: format!("active_remote must be a string, got {}", other) })),
        None => (None, None),
    };
    // P2: reject non-object root
    if !raw.is_object() {
        return Err("settings.json must be an object".into());
    }
    let mut remote_errors_extra = Vec::new();
    if !raw.get("remotes").is_none() && raw.get("remotes").and_then(|v| v.as_array()).is_none() {
        // remotes is present but not an array -> treat as error for fail-closed
        remote_errors_extra.push(RemoteEntryError {
            raw_name: None,
            raw_value: raw.get("remotes").cloned().unwrap(),
            detail: "remotes must be an array".into(),
        });
    }
    let (remotes, mut remote_errors) = if let Some(arr) = raw.get("remotes").and_then(|v| v.as_array()) {
        parse_remotes(arr.clone())
    } else {
        (Vec::new(), Vec::new())
    };
    remote_errors.extend(remote_errors_extra);
    Ok(ConnectionChoices { wsl, core, remotes, remote_errors, active_remote, active_remote_error })
}

fn normalize_wsl(wsl: Option<String>) -> Option<String> {
    wsl.map(|d| d.trim().to_owned()).filter(|d| !d.is_empty())
}

fn normalize_active_remote(v: Option<String>) -> Option<String> {
    v.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
}

fn parse_person(text: &str) -> Result<Person, String> {
    let mut person: Person = serde_json::from_str(text).map_err(|e| e.to_string())?;
    person.wsl = normalize_wsl(person.wsl);
    person.active_remote = normalize_active_remote(person.active_remote);
    if !(ZOOM_MIN..=ZOOM_MAX).contains(&person.zoom) {
        return Err(format!("zoom {} is outside {ZOOM_MIN}..{ZOOM_MAX}", person.zoom));
    }
    Ok(person)
}

fn update_remotes_in_place(
    existing: Vec<serde_json::Value>,
    old_name: Option<&str>,
    entry: &RemoteEntry,
) -> Vec<serde_json::Value> {
    let new_val = serde_json::to_value(entry).unwrap();
    let mut updated = Vec::with_capacity(existing.len() + 1);
    let mut replaced = false;
    for val in existing {
        let name = val.get("name").and_then(|v| v.as_str());
        let matches_target = name == Some(entry.name()) || old_name.is_some_and(|old| name == Some(old));
        if matches_target {
            if !replaced {
                updated.push(new_val.clone());
                replaced = true;
            }
        } else {
            updated.push(val);
        }
    }
    if !replaced {
        updated.push(new_val);
    }
    updated
}

pub fn upsert_remote(entry: &RemoteEntry) -> std::io::Result<()> {
    let entry = entry.clone().normalized();
    validate_remote_entry(&entry).map_err(std::io::Error::other)?;
    edit_person_file(&path(), |previous| {
        let text = previous.unwrap_or("{}");
        let mut raw: serde_json::Map<String, serde_json::Value> = serde_json::from_str(text)?;
        let existing: Vec<serde_json::Value> = raw.get("remotes").and_then(|v| v.as_array()).cloned().unwrap_or_default();
        let updated = update_remotes_in_place(existing, None, &entry);
        raw.insert("remotes".into(), serde_json::Value::Array(updated));
        Ok(Some(serde_json::to_string_pretty(&raw)? + "\n"))
    })
}

pub fn upsert_remote_with_rename(old_name: Option<&str>, entry: &RemoteEntry) -> std::io::Result<()> {
    // For rename, use atomic save that handles active migration
    save_remote_and_activate(old_name, entry)
}

pub fn save_remote_and_activate(old_name: Option<&str>, entry: &RemoteEntry) -> std::io::Result<()> {
    save_remote_and_activate_checked(old_name, entry, false)
}

pub fn save_remote_and_activate_checked(old_name: Option<&str>, entry: &RemoteEntry, create_only: bool) -> std::io::Result<()> {
    save_remote_and_activate_at(&path(), old_name, entry, create_only)
}

fn save_remote_and_activate_at(path: &std::path::Path, old_name: Option<&str>, entry: &RemoteEntry, create_only: bool) -> std::io::Result<()> {
    let entry = entry.clone().normalized();
    validate_remote_entry(&entry).map_err(std::io::Error::other)?;
    edit_person_file(path, |previous| {
        let text = previous.unwrap_or("{}");
        let mut raw: serde_json::Map<String, serde_json::Value> = serde_json::from_str(text)?;
        let existing: Vec<serde_json::Value> = raw.get("remotes").and_then(|v| v.as_array()).cloned().unwrap_or_default();
        let (remotes, errors) = parse_remotes(existing.clone());
        let has_conflict = |name: &str| {
            remotes.iter().any(|r| r.name() == name) || errors.iter().any(|e| e.raw_name.as_deref() == Some(name))
        };
        if let Some(old) = old_name {
            if old != entry.name() && has_conflict(entry.name()) {
                return Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, format!("remote '{}' already exists", entry.name())));
            }
        } else if create_only && has_conflict(entry.name()) {
            return Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, format!("remote '{}' already exists", entry.name())));
        }
        let updated = update_remotes_in_place(existing, old_name, &entry);
        raw.insert("remotes".into(), serde_json::Value::Array(updated));
        // Atomically set active_remote to new name within same CAS
        raw.insert("active_remote".into(), serde_json::Value::String(entry.name().to_owned()));
        // Handle rename active migration: if old was active, already overwritten above
        Ok(Some(serde_json::to_string_pretty(&raw)? + "\n"))
    })
}

pub fn remove_remote(name: &str) -> std::io::Result<()> {
    edit_person_file(&path(), |previous| {
        let Some(previous) = previous else { return Ok(None) };
        let mut raw: serde_json::Map<String, serde_json::Value> = serde_json::from_str(previous)?;
        let Some(arr) = raw.get("remotes").and_then(|v| v.as_array()).cloned() else { return Ok(None) };
        let filtered: Vec<serde_json::Value> = arr.into_iter().filter(|v| v.get("name").and_then(|n| n.as_str()) != Some(name)).collect();
        // Also need to delete via parse_remotes to handle duplicate errors that may have same name but different raw_value
        // The filter above already removes every raw entry with that name, including duplicate errors
        let had = raw.get("remotes").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0) != filtered.len();
        if !had {
            // Also check if active_remote needs clearing
            if raw.get("active_remote").and_then(|v| v.as_str()) == Some(name) {
                raw.remove("active_remote");
                return Ok(Some(serde_json::to_string_pretty(&raw)? + "\n"));
            }
            return Ok(None);
        }
        raw.insert("remotes".into(), serde_json::Value::Array(filtered));
        if raw.get("active_remote").and_then(|v| v.as_str()) == Some(name) {
            raw.remove("active_remote");
        }
        Ok(Some(serde_json::to_string_pretty(&raw)? + "\n"))
    })
}

pub fn set_active_remote(name: Option<&str>) -> std::io::Result<()> {
    edit_person_file(&path(), |previous| {
        let mut raw: serde_json::Map<String, serde_json::Value> = serde_json::from_str(previous.unwrap_or("{}"))?;
        match name {
            Some(n) => { raw.insert("active_remote".into(), serde_json::Value::String(n.to_owned())); },
            None => { raw.remove("active_remote"); },
        }
        Ok(Some(serde_json::to_string_pretty(&raw)? + "\n"))
    })
}



/// The value of settings.json's own `telemetry`, read even when the file has
/// another problem: an explicit `false` always counts.
pub fn telemetry_setting(person: &Result<Person, String>) -> bool {
    match person {
        Ok(p) => p.telemetry,
        Err(_) => raw_setting("telemetry").unwrap_or(true),
    }
}

/// Honor an update choice even if another setting is invalid. Keep the current
/// mode on reload if the update choice can't be read.
pub fn updates_setting(person: &Result<Person, String>) -> Option<UpdateMode> {
    match person {
        Ok(person) => Some(person.updates),
        Err(_) => read_updates_setting(&path()),
    }
}

fn read_updates_setting(path: &std::path::Path) -> Option<UpdateMode> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(UpdateMode::Auto),
        Err(_) => return None,
    };
    let raw: serde_json::Map<String, serde_json::Value> = serde_json::from_str(&text).ok()?;
    match raw.get("updates") {
        Some(value) => UpdateMode::deserialize(value).ok(),
        None => Some(UpdateMode::Auto),
    }
}

fn raw_setting<T: serde::de::DeserializeOwned>(key: &str) -> Option<T> {
    let text = std::fs::read_to_string(path()).ok()?;
    let raw: serde_json::Value = serde_json::from_str(&text).ok()?;
    T::deserialize(raw.get(key)?).ok()
}

pub fn write_person(person: &Person) -> std::io::Result<()> {
    edit_person_file(&path(), |raw| person_text(person, raw.unwrap_or("{}")).map(Some))
}

pub fn clear_wsl() -> std::io::Result<()> {
    edit_person_file(&path(), |previous| {
        let Some(previous) = previous else { return Ok(None) };
        let mut raw: serde_json::Map<String, serde_json::Value> = serde_json::from_str(previous)?;
        if raw.remove("wsl").is_none() { return Ok(None); }
        Ok(Some(serde_json::to_string_pretty(&raw)? + "\n"))
    })
}

pub fn remember_core(core: &str) -> std::io::Result<()> {
    edit_person_file(&path(), |previous| {
        let mut raw = validated_person_map(previous.unwrap_or("{}"))?;
        raw.insert("core".into(), core.into());
        Ok(Some(serde_json::to_string_pretty(&raw)? + "\n"))
    })
}

fn validated_person_map(text: &str) -> std::io::Result<serde_json::Map<String, serde_json::Value>> {
    parse_person(text).map_err(std::io::Error::other)?;
    Ok(serde_json::from_str(text)?)
}

pub fn saved_layout_names(home: &std::path::Path) -> Option<std::collections::BTreeSet<String>> {
    let text = crate::mod_files::read(&home.join("settings.json")).ok()??;
    let settings = validated_person_map(&text).ok()?;
    Some(settings.get("layouts").and_then(serde_json::Value::as_object)
        .into_iter().flat_map(|layouts| layouts.keys().cloned()).collect())
}

pub fn layout_options_taken(name: &str) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::AlreadyExists,
        format!("{name:?} already has layout options in settings.json. Choose another name."))
}

#[derive(Debug)]
pub struct CopyLayoutOptionsError {
    pub error: std::io::Error,
    // None when settings could not be read or validated.
    pub has_choices: Option<bool>,
}

pub fn copy_layout_options(home: &std::path::Path, from: &str, to: &str) -> Result<(), CopyLayoutOptionsError> {
    let mut has_choices = None;
    edit_person_file(&home.join("settings.json"), |previous| {
        let Some(previous) = previous else { return Ok(None) };
        let mut raw = validated_person_map(previous)?;
        let Some(layouts) = raw.get_mut("layouts").and_then(serde_json::Value::as_object_mut) else { return Ok(None) };
        if layouts.contains_key(to) {
            return Err(layout_options_taken(to));
        }
        let Some(options) = layouts.get(from).and_then(serde_json::Value::as_object) else { return Ok(None) };
        has_choices = Some(!options.is_empty());
        layouts.insert(to.into(), serde_json::Value::Object(options.clone()));
        Ok(Some(serde_json::to_string_pretty(&raw)? + "\n"))
    }).map_err(|error| CopyLayoutOptionsError { error, has_choices })
}

fn edit_person_file(path: &std::path::Path, mut edit: impl FnMut(Option<&str>) -> std::io::Result<Option<String>>) -> std::io::Result<()> {
    let mut result = Ok(());
    for _ in 0..3 {
        let previous = crate::mod_files::read(path).map_err(std::io::Error::other)?;
        let Some(text) = edit(previous.as_deref())? else { return Ok(()) };
        result = crate::mod_files::write(path, &text, previous.as_deref()).map_err(std::io::Error::other);
        if result.is_ok() {
            break;
        }
    }
    result
}

// App look changes keep the latest layout options and mod preferences.
fn person_text(person: &Person, previous: &str) -> std::io::Result<String> {
    let old: Person = serde_json::from_str(previous)?;
    let mut raw: serde_json::Map<String, serde_json::Value> = serde_json::from_str(previous)?;
    let previous_raw_remotes = raw.get("remotes").cloned();
    let previous_raw_active = raw.get("active_remote").cloned();
    if let serde_json::Value::Object(owned) = serde_json::to_value(old)? {
        for key in owned.keys() {
            if key != "layouts" {
                raw.remove(key);
            }
        }
        // old's Serialize skips remote_errors/active_remote_error, so remotes/active_remote removed even if malformed existed.
        // Restore them so we can properly merge, unless new person explicitly changes them.
        // We saved previous_raw_* above before removal.
    }
    if let serde_json::Value::Object(mut owned) = serde_json::to_value(person)? {
        owned.remove("layouts");
        // Always reconstruct remotes from person's state to preserve malformed entries
        // Merge previous malformed entries that new Person doesn't already have (e.g. stale Person via Default)
        // For person_text (app look changes), always preserve previous raw remotes/active_remote wholesale
        // to avoid stale Person resurrection and unknown-field duplication. Remotes are managed via
        // dedicated CAS helpers (upsert/remove/set_active) that use edit_person_file directly.
        if let Some(prev) = previous_raw_remotes.clone() {
            if !prev.is_null() {
                // Preserve previous remotes verbatim; new Person's remotes are stale for this path
                raw.insert("remotes".to_owned(), prev);
            }
        } else if !person.remotes.is_empty() || !person.remote_errors.is_empty() {
            // Only when previous had no remotes but new Person does (e.g. first remote added via write_person, though
            // normally remotes use CAS helpers, we support this for completeness)
            let mut combined = Vec::new();
            for r in &person.remotes {
                combined.push(serde_json::to_value(r)?);
            }
            for e in &person.remote_errors {
                combined.push(e.raw_value.clone());
            }
            if !combined.is_empty() {
                owned.insert("remotes".to_owned(), serde_json::Value::Array(combined));
            }
        }
        // For person_text, always preserve previous raw remotes/active_remote wholesale to avoid stale resurrection
        // Remove them from owned so extend doesn't overwrite preserved values
        if previous_raw_remotes.is_some() {
            owned.remove("remotes");
        }
        if previous_raw_active.is_some() {
            owned.remove("active_remote");
        }
        // Only if previous had no remotes and new does, use new's remotes (already handled above via raw.insert)
        // For active_remote, if previous had none and new has one, keep owned's value
        if previous_raw_active.is_none() {
            if let Some(err) = &person.active_remote_error {
                owned.insert("active_remote".to_owned(), err.raw_value.clone());
            } else if let Some(active) = &person.active_remote {
                owned.insert("active_remote".to_owned(), serde_json::Value::String(active.clone()));
            }
        }
        raw.extend(owned);
    }
    Ok(serde_json::to_string_pretty(&raw)? + "\n")
}

/// Installs new settings; returns whether anything changed.
pub fn set(s: Settings) -> bool {
    #[cfg(target_os = "macos")]
    gpui_macos::set_option_as_alt(match s.option_as_alt {
        OptionAsAlt::Auto => None,
        OptionAsAlt::Off => Some(gpui_macos::OptionAsAlt::None),
        OptionAsAlt::On => Some(gpui_macos::OptionAsAlt::Both),
        OptionAsAlt::Left => Some(gpui_macos::OptionAsAlt::Left),
        OptionAsAlt::Right => Some(gpui_macos::OptionAsAlt::Right),
    });
    CURRENT.with(|c| {
        // Read the theme even when the settings are the same: its file may
        // have new colors under the same name.
        let (p, mut colors) = palette(&s.theme).unwrap_or_else(|_| (GRAPHITE.clone(), BTreeMap::new()));
        colors.extend(s.colors.clone());
        let theme = resolve(&p, &colors);
        if *c.borrow().0 == s && *c.borrow().1 == theme {
            return false;
        }
        herdr_shell::set_pixel_scale(s.zoom);
        *c.borrow_mut() = (Rc::new(s), Rc::new(theme));
        true
    })
}

/// The zoom a first start picks: the system's text size (GNOME's large text,
/// Windows' "make text bigger"), a little more on a big screen at 100%
/// (logical px: a scaled screen already draws bigger), in tenths.
pub fn first_zoom(display_width: Option<f32>) -> f32 {
    let text = system_text_scale().clamp(1.0, 2.0);
    let screen = if display_width.is_some_and(|w| w >= 2400.0) { 1.15 } else { 1.0 };
    ((text * screen * 10.0).round() / 10.0).clamp(ZOOM_MIN, ZOOM_MAX)
}

fn system_text_scale() -> f32 {
    let run = |cmd: &str, args: &[&str]| -> Option<String> {
        let out = crate::spawn::command(cmd).args(args).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output().ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    };
    if cfg!(windows) {
        // Percent, 100..225, as REG_DWORD hex.
        return run("reg", &["query", r"HKCU\Software\Microsoft\Accessibility", "/v", "TextScaleFactor"])
            .and_then(|o| o.split_whitespace().last().and_then(|h| u32::from_str_radix(h.trim_start_matches("0x"), 16).ok()))
            .map_or(1.0, |p| p as f32 / 100.0);
    }
    if cfg!(target_os = "linux") {
        return run("gsettings", &["get", "org.gnome.desktop.interface", "text-scaling-factor"]).and_then(|o| o.trim().parse().ok()).unwrap_or(1.0);
    }
    1.0
}

/// The next zoom level in `steps` tenths (0 resets).
pub fn next_zoom(steps: i32) -> f32 {
    if steps == 0 {
        return 1.0;
    }
    ((zoom() * 10.0).round() + steps as f32).clamp(ZOOM_MIN * 10.0, ZOOM_MAX * 10.0) / 10.0
}

pub fn zoom() -> f32 {
    get().zoom
}

/// A designed size in px, at the current zoom.
pub fn z(v: f32) -> Pixels {
    px(v * zoom())
}

pub fn font_size() -> f32 {
    get().font_size * zoom()
}

pub fn ui_font_size() -> f32 {
    get().ui_font_size * zoom()
}

/// Font families on this machine (the bundled ones and the home's included).
static FONTS: Mutex<Option<std::collections::HashSet<String>>> = Mutex::new(None);

pub fn note_fonts(names: Vec<String>) {
    *FONTS.lock().unwrap() = Some(names.into_iter().map(|n| n.to_lowercase()).collect());
}

/// Font files the home brings: `fonts/` and each mod's `fonts/` (a layout's
/// look travels with its mod, as Herdr 98's does). Loads the ones not loaded
/// yet; true when any was.
pub fn load_home_fonts(cx: &mut gpui::App) -> bool {
    static LOADED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
    let home = crate::mods::app_dir();
    let mut dirs = vec![home.join("fonts")];
    dirs.extend(std::fs::read_dir(home.join("mods")).into_iter().flatten().flatten().map(|e| e.path().join("fonts")));
    let mut new = Vec::new();
    let mut loaded = LOADED.lock().unwrap();
    for dir in dirs {
        for path in std::fs::read_dir(&dir).into_iter().flatten().flatten().map(|e| e.path()) {
            let font = path.extension().and_then(|e| e.to_str()).is_some_and(|e| matches!(e.to_lowercase().as_str(), "ttf" | "otf" | "ttc"));
            if font && !loaded.contains(&path) && let Ok(bytes) = std::fs::read(&path) {
                new.push(std::borrow::Cow::Owned(bytes));
                loaded.push(path);
            }
        }
    }
    if new.is_empty() {
        return false;
    }
    if let Err(e) = cx.text_system().add_fonts(new) {
        tracing::warn!("fonts in {} not loaded: {e:#}", home.display());
    }
    FONTS_ADDED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    note_fonts(cx.text_system().all_font_names());
    true
}

static FONTS_ADDED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// How many times fonts were added while running: text shaped before may now
/// fall back to other glyphs.
pub fn fonts_added() -> u64 {
    FONTS_ADDED.load(std::sync::atomic::Ordering::Relaxed)
}

/// The terminal font, or the bundled default when this machine lacks it:
/// the platform's own fallback is proportional and breaks the grid.
pub fn terminal_font() -> String {
    let family = get().font_family.clone();
    match FONTS.lock().unwrap().as_ref() {
        Some(have) if !have.contains(&family.to_lowercase()) => DEFAULT_FONT.into(),
        _ => family,
    }
}

/// Fonts Herdr ships, so the defaults look the same everywhere.
pub const BUNDLED_FONTS: &[&[u8]] = &[
    include_bytes!("../assets/fonts/GeistMono-Variable.ttf"),
    include_bytes!("../assets/fonts/GeistMono-Italic-Variable.ttf"),
    include_bytes!("../assets/fonts/Geist.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMono-Variable.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMono-Italic-Variable.ttf"),
    SYMBOLS_FONT_FILE,
];

/// The symbols font itself: terminals read icons' glyphs from it directly.
pub const SYMBOLS_FONT_FILE: &[u8] = include_bytes!("../assets/fonts/SymbolsNerdFont-Regular.ttf");

/// Nerd Font icons for terminals, under any font (MIT, nerd-fonts).
pub const SYMBOLS_FONT: &str = "Symbols Nerd Font";

/// Terminals' font unless a layout or settings.json picks another.
pub const DEFAULT_FONT: &str = "JetBrains Mono";

#[cfg(test)]
mod tests {
    #[test]
    fn terminal_ligatures_default_off_and_can_be_enabled() {
        use super::*;
        let person: Person = serde_json::from_str("{}").unwrap();
        assert!(!Settings::compose(&person, &crate::layout::Look::default(), true).font_ligatures);
        assert!(!Settings::default().font_ligatures);
        let person: Person = serde_json::from_str(r#"{"font_ligatures":true}"#).unwrap();
        let saved = serde_json::to_string(&person).unwrap();
        let restored: Person = serde_json::from_str(&saved).unwrap();
        assert!(Settings::compose(&restored, &crate::layout::Look::default(), true).font_ligatures);
        assert!(serde_json::from_str::<Person>(r#"{"font_ligatures":"yes"}"#).is_err());
    }

    use super::*;

    #[test]
    fn reload_preserves_update_mode_when_settings_are_malformed() {
        let root = crate::test_tmp().join(format!("herdr-settings-updates-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("settings.json");
        assert_eq!(read_updates_setting(&path), Some(UpdateMode::Auto));
        for (text, expected) in [
            (r#"{"updates":"off",}"#, None),
            (r#"{"updates":"invalid"}"#, None),
            (r#"{"zoom":"bad","updates":"off"}"#, Some(UpdateMode::Off)),
            (r#"{"zoom":"bad","updates":"notify"}"#, Some(UpdateMode::Notify)),
            (r#"{"zoom":"bad"}"#, Some(UpdateMode::Auto)),
            ("", None),
            (" \n", None),
        ] {
            assert!(parse_person(text).is_err(), "{text:?}");
            std::fs::write(&path, text).unwrap();
            assert_eq!(read_updates_setting(&path), expected, "{text:?}");
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn terminal_rtl_defaults_off_and_can_be_enabled() {
        let person: Person = serde_json::from_str("{}").unwrap();
        assert!(!Settings::compose(&person, &crate::layout::Look::default(), true).terminal_rtl);
        assert!(!Settings::default().terminal_rtl);
        let person: Person = serde_json::from_str(r#"{"terminal_rtl":true}"#).unwrap();
        let saved = serde_json::to_string(&person).unwrap();
        let restored: Person = serde_json::from_str(&saved).unwrap();
        assert!(Settings::compose(&restored, &crate::layout::Look::default(), true).terminal_rtl);
        assert!(serde_json::from_str::<Person>(r#"{"terminal_rtl":"yes"}"#).is_err());
    }

    #[test]
    fn dim_text_uses_a_stronger_light_theme_color_and_respects_overrides() {
        let contrast = |palette| {
            let theme = resolve(palette, &BTreeMap::new());
            let rgb = |name: &str| {
                let color = u32::from_str_radix(&theme[name][1..], 16).unwrap();
                crate::vt::Rgb((color >> 16) as u8, (color >> 8) as u8, color as u8)
            };
            crate::vt::contrast(rgb("dim"), rgb("chrome"))
        };
        let light = contrast(&PAPER);
        let dark = contrast(&GRAPHITE);
        assert!(light >= dark, "light sidebar contrast {light:.2} is below dark {dark:.2}");

        let overrides = BTreeMap::from([("dim".into(), "#123456".into())]);
        assert_eq!(resolve(&PAPER, &overrides)["dim"], "#123456");
    }

    #[test]
    fn retrying_a_settings_edit_preserves_an_intervening_change() {
        let root = crate::test_tmp().join(format!("herdr-settings-cas-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("settings.json");
        std::fs::write(&path, r#"{"zoom":1}"#).unwrap();
        let attempts = std::cell::Cell::new(0);
        edit_person_file(&path, |raw| {
            let mut settings: serde_json::Value = serde_json::from_str(raw.unwrap()).unwrap();
            if attempts.replace(attempts.get() + 1) == 0 {
                std::fs::write(&path, r#"{"zoom":1,"keep":"external edit"}"#).unwrap();
            }
            settings["zoom"] = serde_json::json!(1.5);
            Ok(Some(settings.to_string()))
        }).unwrap();
        assert_eq!(attempts.get(), 2);
        let saved: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved, serde_json::json!({"zoom":1.5,"keep":"external edit"}));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn zoom_writes_preserve_mod_preferences_and_clear_unset_app_fields() {
        let raw = r#"{"zoom":1,"font":"custom","telemetry":false,"worktrees":{"directory":"~/Developer/worktrees","future":true},"another_mod":{"enabled":true}}"#;
        let mut person: Person = serde_json::from_str(raw).unwrap();
        person.zoom = 1.5;
        person.font = None;
        person.telemetry = true;
        let mut latest: serde_json::Value = serde_json::from_str(raw).unwrap();
        latest["layouts"] = serde_json::json!({"example":{"compact":false,"retired":["untouched"]}});
        let saved: serde_json::Value = serde_json::from_str(&person_text(&person, &latest.to_string()).unwrap()).unwrap();
        assert_eq!(saved["layouts"], latest["layouts"]);
        assert_eq!(saved["zoom"], 1.5);
        assert_eq!(saved["worktrees"], serde_json::json!({"directory":"~/Developer/worktrees","future":true}));
        assert_eq!(saved["another_mod"], serde_json::json!({"enabled":true}));
        assert!(saved.get("font").is_none());
        assert!(saved.get("telemetry").is_none());
        assert_eq!(serde_json::from_value::<Person>(saved).unwrap().zoom, 1.5);
        for broken in ["{", "null", "[]", r#"{"zoom":"big"}"#] {
            assert!(person_text(&person, broken).is_err());
        }
    }

    #[test]
    fn terminal_multipliers_default_inherit_override_and_clamp() {
        let default: Person = serde_json::from_str("{}").unwrap();
        let look = crate::layout::Look::default();
        let s = Settings::compose(&default, &look, true);
        assert_eq!((s.terminal_line_height, s.terminal_scroll_speed), (1.0, 1.0));
        let person: Person = serde_json::from_str(r#"{"terminal_line_height":1.3,"terminal_scroll_speed":0.5}"#).unwrap();
        let roundtrip: Person = serde_json::from_value(serde_json::to_value(&person).unwrap()).unwrap();
        let s = Settings::compose(&roundtrip, &look, true);
        assert_eq!((s.terminal_line_height, s.terminal_scroll_speed), (1.3, 0.5));
        let look: crate::layout::Look = serde_json::from_str(r#"{"terminal_line_height":0.1,"terminal_scroll_speed":10}"#).unwrap();
        let s = Settings::compose(&person, &look, true);
        assert_eq!((s.terminal_line_height, s.terminal_scroll_speed), (0.8, 5.0));
        let person = Person { terminal_line_height: 5.0, terminal_scroll_speed: 0.0, ..default };
        let s = Settings::compose(&person, &crate::layout::Look::default(), true);
        assert_eq!((s.terminal_line_height, s.terminal_scroll_speed), (2.0, 0.1));
    }

    #[test]
    fn terminal_cell_width_defaults_inherits_overrides_and_clamps() {
        let default: Person = serde_json::from_str("{}").unwrap();
        let none = crate::layout::Look::default();
        assert_eq!(Settings::compose(&default, &none, true).terminal_cell_width, 1.0);
        let person: Person = serde_json::from_str(r#"{"terminal_cell_width":0.95}"#).unwrap();
        let roundtrip: Person = serde_json::from_value(serde_json::to_value(&person).unwrap()).unwrap();
        assert_eq!(Settings::compose(&roundtrip, &none, true).terminal_cell_width, 0.95);
        let look: crate::layout::Look = serde_json::from_str(r#"{"terminal_cell_width":1.1}"#).unwrap();
        assert_eq!(Settings::compose(&person, &look, true).terminal_cell_width, 1.1);
        let look: crate::layout::Look = serde_json::from_str(r#"{"terminal_cell_width":0.1}"#).unwrap();
        assert_eq!(Settings::compose(&person, &look, true).terminal_cell_width, 0.8);
        let person = Person { terminal_cell_width: 5.0, ..default };
        assert_eq!(Settings::compose(&person, &none, true).terminal_cell_width, 2.0);
    }

    #[test]
    fn layout_look_wins_and_settings_fill_what_it_leaves_unset() {
        let person = Person {
            font: Some("person".into()), font_size: Some(19.0), ui_font: Some("person-ui".into()),
            theme: Some(crate::layout::ThemeChoice::One("paper".into())),
            colors: [("accent".into(), "#123456".into())].into(),
            ..Person::default()
        };
        let look = crate::layout::Look {
            font: Some("layout".into()), font_size: Some(14.0), ui_font: Some("layout-ui".into()),
            theme: Some(crate::layout::ThemeChoice::One("ink".into())),
            colors: Some([("accent".into(), "#abcdef".into()), ("text".into(), "#ffffff".into())].into()),
            ..Default::default()
        };
        let inherited = Settings::compose(&person, &crate::layout::Look::default(), true);
        assert_eq!((inherited.font_family.as_str(), inherited.font_size, inherited.ui_font_family.as_str(), inherited.theme.as_str()), ("person", 19.0, "person-ui", "paper"));
        assert_eq!(inherited.colors["accent"], "#123456");
        let own = Settings::compose(&person, &look, true);
        assert_eq!((own.font_family.as_str(), own.font_size, own.ui_font_family.as_str(), own.theme.as_str()), ("layout", 14.0, "layout-ui", "ink"));
        assert_eq!(own.colors["accent"], "#abcdef");
        assert_eq!(own.colors["text"], "#ffffff");
    }

    #[test]
    fn option_as_alt_defaults_to_auto_and_round_trips() {
        let default: Person = serde_json::from_str("{}").unwrap();
        assert_eq!(default.option_as_alt, OptionAsAlt::Auto);
        for (value, expected) in [("auto", OptionAsAlt::Auto), ("off", OptionAsAlt::Off), ("on", OptionAsAlt::On), ("left", OptionAsAlt::Left), ("right", OptionAsAlt::Right)] {
            let person: Person = serde_json::from_value(serde_json::json!({"option_as_alt": value})).unwrap();
            let settings = Settings::compose(&person, &crate::layout::Look::default(), true);
            assert_eq!(settings.option_as_alt, expected);
            assert_eq!(serde_json::to_value(settings).unwrap()["option_as_alt"], value);
        }
        assert!(serde_json::from_value::<Person>(serde_json::json!({"option_as_alt": "invalid"})).is_err());
    }

    #[test]
    fn font_weight_defaults_to_medium_and_validates_the_range() {
        let default: Person = serde_json::from_str("{}").unwrap();
        assert_eq!(Settings::compose(&default, &crate::layout::Look::default(), true).font_weight, 500);
        assert!(serde_json::to_value(&default).unwrap().get("font_weight").is_none());
        for weight in [100, 300, 400, 900, 50, 950] {
            let person: Person = serde_json::from_value(serde_json::json!({"font_weight": weight})).unwrap();
            let settings = Settings::compose(&person, &crate::layout::Look::default(), true);
            assert_eq!(settings.font_weight, weight);
            assert_eq!(settings.problems().is_empty(), (100..=900).contains(&weight));
        }
        let look = crate::layout::Look { font_weight: Some(300), ..Default::default() };
        let person = Person { font_weight: Some(400), ..Person::default() };
        assert_eq!(Settings::compose(&person, &look, true).font_weight, 300);
    }

    #[test]
    fn bold_weight_defaults_to_bold_and_validates_the_range() {
        let default: Person = serde_json::from_str("{}").unwrap();
        assert_eq!(Settings::compose(&default, &crate::layout::Look::default(), true).font_weight_bold, 700);
        assert!(serde_json::to_value(&default).unwrap().get("font_weight_bold").is_none());
        for weight in [100, 600, 900, 50, 950] {
            let person: Person = serde_json::from_value(serde_json::json!({"font_weight_bold": weight})).unwrap();
            let settings = Settings::compose(&person, &crate::layout::Look::default(), true);
            assert_eq!(settings.font_weight_bold, weight);
            assert_eq!(settings.problems().is_empty(), (100..=900).contains(&weight));
        }
        let look = crate::layout::Look { font_weight_bold: Some(600), ..Default::default() };
        let person = Person { font_weight: Some(300), font_weight_bold: Some(500), ..Person::default() };
        let settings = Settings::compose(&person, &look, true);
        assert_eq!((settings.font_weight, settings.font_weight_bold), (300, 600));
    }

    #[test]
    fn minimum_contrast_defaults_off_and_validates_the_ratio() {
        let default: Person = serde_json::from_str("{}").unwrap();
        assert_eq!(default.minimum_contrast, 1.0);
        assert_eq!(Settings::default().minimum_contrast, 1.0);
        for ratio in [1.0, 1.6, 21.0, 0.0, 21.1] {
            let person: Person = serde_json::from_value(serde_json::json!({"minimum_contrast": ratio})).unwrap();
            let settings = Settings::compose(&person, &crate::layout::Look::default(), true);
            assert_eq!(settings.minimum_contrast, ratio);
            assert_eq!(serde_json::to_value(person).unwrap()["minimum_contrast"], serde_json::json!(ratio));
            assert_eq!(settings.problems().is_empty(), (1.0..=21.0).contains(&ratio));
        }
    }

    #[test]
    fn program_clipboard_writes_default_on_and_can_be_disabled() {
        let default: Person = serde_json::from_str("{}").unwrap();
        assert!(default.clipboard_write);
        let off: Person = serde_json::from_str(r#"{"clipboard_write":false}"#).unwrap();
        assert!(!Settings::compose(&off, &crate::layout::Look::default(), true).clipboard_write);
        assert_eq!(serde_json::to_value(off).unwrap()["clipboard_write"], false);
    }

    #[test]
    fn copy_on_select_defaults_on_and_can_be_disabled() {
        let default: Person = serde_json::from_str("{}").unwrap();
        assert!(default.copy_on_select);
        assert!(Settings::default().copy_on_select);
        let off: Person = serde_json::from_str(r#"{"copy_on_select":false}"#).unwrap();
        assert!(!Settings::compose(&off, &crate::layout::Look::default(), true).copy_on_select);
        assert_eq!(serde_json::to_value(off).unwrap()["copy_on_select"], false);
    }

    #[test]
    fn shipped_looks_and_theme_clicks_have_the_same_precedence() {
        use crate::layout::{Node, ThemeChoice};
        let person = Person { font_size: Some(19.0), theme: Some(ThemeChoice::One("moss".into())), ..Person::default() };
        let main: Node = serde_json::from_str(include_str!("../defaults/layouts/main.json")).unwrap();
        assert!(main.look.theme.is_none() && main.look.colors.is_none() && main.look.font.is_none() && main.look.font_size.is_none() && main.look.ui_font.is_none());
        assert_eq!(Settings::compose(&Person::default(), &main.look, true).font_size, 14.0);
        assert_eq!(main.look.terminal_padding, Some([6.0, 18.0]));
        let terminals: Node = serde_json::from_str(include_str!("../defaults/layouts/terminals.json")).unwrap();
        assert_eq!(Settings::compose(&person, &terminals.look, true).font_size, 15.0);
        let main_settings = Settings::compose(&person, &main.look, true);
        assert_eq!((main_settings.font_size, main_settings.theme.as_str()), (19.0, "moss"));
        let mut win98: Node = serde_json::from_str(include_str!("../defaults/layouts/win98.json")).unwrap();
        let win_settings = Settings::compose(&person, &win98.look, true);
        assert_eq!(win_settings.theme, "win98");
        assert_eq!(win_settings.font_family, "PxPlus IBM VGA 8x16");
        let clicks = crate::layout_sync::State { theme: Some(ThemeChoice::One("ink".into())), ..Default::default() };
        clicks.apply(&mut win98);
        assert_eq!(Settings::compose(&person, &win98.look, true).theme, "ink");
    }

    /// The guide agents read (written to the home folder) explains every
    /// settings.json key.
    #[test]
    fn the_guide_explains_every_setting() {
        let all = Person { core: Some(String::new()), wsl: Some(String::new()), font: Some(String::new()), font_size: Some(1.0), font_weight: Some(400), font_weight_bold: Some(700), ui_font: Some(String::new()), telemetry: false, clipboard_write: false, copy_on_select: false, appearance: Appearance::Light, updates: UpdateMode::Off, notifications: NotificationDelivery::System, theme: Some(crate::layout::ThemeChoice::One(String::new())), colors: [("text".into(), String::new())].into(), layouts: serde_json::json!({"example":{"compact":true}}), ..Person::default() };
        let keys: Vec<String> = serde_json::to_value(&all).unwrap().as_object().unwrap().keys().cloned().collect();
        let guide = include_str!("../defaults/AGENTS.md");
        let section = guide.split("## The person").nth(1).and_then(|s| s.split("\n## ").next()).unwrap_or_default();
        let missing: Vec<&String> = keys.iter().filter(|k| !section.contains(&format!("`{k}`"))).collect();
        assert!(missing.is_empty(), "defaults/AGENTS.md (## The person) doesn't explain: {missing:?}");
    }

    #[test]
    fn notification_delivery_round_trips_and_defaults_to_in_app() {
        let default = parse_person("{}").unwrap();
        assert_eq!(default.notifications, NotificationDelivery::InApp);
        assert_eq!(serde_json::to_value(default).unwrap().get("notifications"), None);

        let in_app = parse_person(r#"{"notifications":"in_app"}"#).unwrap();
        assert_eq!(in_app.notifications, NotificationDelivery::InApp);
        let system = parse_person(r#"{"notifications":"system"}"#).unwrap();
        assert_eq!(system.notifications, NotificationDelivery::System);
        assert_eq!(serde_json::to_value(system).unwrap()["notifications"], "system");
    }

    #[test]
    fn update_modes_round_trip_and_default_to_auto() {
        let default = parse_person("{}").unwrap();
        assert_eq!(default.updates, UpdateMode::Auto);
        assert_eq!(serde_json::to_value(default).unwrap().get("updates"), None);
        for (value, mode) in [("auto", UpdateMode::Auto), ("notify", UpdateMode::Notify), ("off", UpdateMode::Off)] {
            let loaded = parse_person(&format!(r#"{{"updates":"{value}"}}"#)).unwrap();
            assert_eq!(loaded.updates, mode);
            let saved = serde_json::to_string(&loaded).unwrap();
            assert_eq!(parse_person(&saved).unwrap().updates, mode);
        }
        assert!(parse_person(r#"{"updates":"weekly"}"#).is_err());
    }

    #[test]
    fn invalid_appearance_keeps_connection_choices() {
        let settings = r#"{"wsl":" Ubuntu ","core":"/opt/herdr/hc","zoom":4}"#;
        assert!(super::parse_person(settings).unwrap_err().contains("zoom 4"));
        let choices = super::parse_connection_choices(settings).unwrap();
        assert_eq!(choices.wsl.as_deref(), Some("Ubuntu"));
        assert_eq!(choices.core.as_deref(), Some("/opt/herdr/hc"));
    }

    #[test]
    fn remote_entry_deserializes_legacy_ssh_unknown_kind_and_docker_user_normalization() {
        let legacy: RemoteEntry = serde_json::from_str(
            r#"{"name":"prod","host":"10.0.0.1","user":"alice","key":"~/.ssh/id_ed25519","extra_note":"keep"}"#
        ).unwrap();
        assert_eq!(legacy, RemoteEntry::Ssh {
            name: "prod".into(),
            host: "10.0.0.1".into(),
            port: 22,
            user: "alice".into(),
            key: "~/.ssh/id_ed25519".into(),
        });

        let explicit_ssh: RemoteEntry = serde_json::from_str(
            r#"{"kind":"ssh","name":"prod2","host":"example.com","port":2222,"user":"bob","key":"~/.ssh/id","other":true}"#
        ).unwrap();
        assert!(explicit_ssh.is_ssh());

        // Unknown kind / non-string kind fails closed per entry in parse_remotes without breaking valid entries
        let raw = vec![
            serde_json::json!({"name": "legacy", "host": "10.0.0.1", "user": "alice", "key": "~/.ssh/id", "extra": 1}),
            serde_json::json!({"kind": "podman", "name": "bad-kind", "container": "dev"}),
            serde_json::json!({"kind": 123, "name": "num-kind", "container": "dev"}),
            serde_json::json!({"kind": null, "name": "null-kind", "host": "10.0.0.2", "user": "a", "key": "k"}),
            serde_json::json!({"kind": "docker", "name": "d1", "container": "dev-box", "extra": "ignored"}),
            serde_json::json!({"kind": "docker", "name": "d2", "container": "dev-box2", "user": null}),
            serde_json::json!({"kind": "docker", "name": "d3", "container": "dev-box3", "user": ""}),
            serde_json::json!({"kind": "docker", "name": "d4", "container": "dev-box4", "user": "1000:1000"}),
            serde_json::json!({"kind": "docker", "name": "d-ws", "container": "dev-box5", "user": "   "}),
            serde_json::json!({"kind": "docker", "name": "d-lead", "container": "dev-box6", "user": " alice"}),
        ];
        let (valid, errors) = parse_remotes(raw);
        assert_eq!(valid.len(), 5);
        assert_eq!(valid[0].name(), "legacy");
        assert_eq!(valid[1], RemoteEntry::Docker { name: "d1".into(), container: "dev-box".into(), user: None });
        assert_eq!(valid[2], RemoteEntry::Docker { name: "d2".into(), container: "dev-box2".into(), user: None });
        assert_eq!(valid[3], RemoteEntry::Docker { name: "d3".into(), container: "dev-box3".into(), user: None });
        assert_eq!(valid[4], RemoteEntry::Docker { name: "d4".into(), container: "dev-box4".into(), user: Some("1000:1000".into()) });

        let err_names: Vec<_> = errors.iter().filter_map(|e| e.raw_name.as_deref()).collect();
        assert_eq!(err_names, vec!["bad-kind", "num-kind", "null-kind", "d-ws", "d-lead"]);
        assert!(errors[0].detail.contains("unknown remote kind"));
        assert!(errors[1].detail.contains("must be a string"));
        assert!(errors[2].detail.contains("must be a string"));
        assert!(errors[3].detail.contains("whitespace"));
        assert!(errors[4].detail.contains("whitespace"));
    }

    #[test]
    fn docker_validation_enforces_container_and_user_rules() {
        let valid_cases = [
            ("dev", None),
            ("dev-box_1.0", Some("alice")),
            ("0abc", Some("1000")),
            ("c1", Some("1000:1000")),
            ("c2", Some("_svc:staff")),
            ("c3", Some("a.b-c_1:grp.2-3")),
        ];
        for (container, user) in valid_cases {
            let entry = RemoteEntry::Docker {
                name: "ok".into(),
                container: container.into(),
                user: user.map(str::to_owned),
            };
            assert!(validate_remote_entry(&entry).is_ok(), "expected valid: {container:?} {user:?}");
        }

        let invalid_containers = ["", "   ", " dev", "dev ", "-dev", ".dev", "_dev", "dev box", "dev;ls", "dev/box"];
        for container in invalid_containers {
            let entry = RemoteEntry::Docker { name: "bad".into(), container: container.into(), user: None };
            assert!(validate_remote_entry(&entry).is_err(), "expected invalid container: {container:?}");
        }

        let invalid_users = ["   ", " alice", "alice ", "-alice", ".alice", "alice:", ":1000", ":", "a:b:c", "alice:-grp", "alice:.grp", "alice bob", "alice;id"];
        for user in invalid_users {
            let entry = RemoteEntry::Docker { name: "bad".into(), container: "dev".into(), user: Some(user.into()) };
            assert!(validate_remote_entry(&entry).is_err(), "expected invalid user: {user:?}");
        }
    }

    #[test]
    fn save_remote_and_activate_checked_enforces_create_only_atomically() {
        let root = crate::test_tmp().join(format!("herdr-remote-create-only-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("settings.json");
        std::fs::write(&path, serde_json::json!({
            "remotes": [
                {"kind": "docker", "name": "dev", "container": "dev-1"},
                {"kind": "podman", "name": "broken", "container": "bad"}
            ]
        }).to_string()).unwrap();

        let dup_valid = RemoteEntry::Docker { name: "dev".into(), container: "dev-2".into(), user: None };
        let err = save_remote_and_activate_at(&path, None, &dup_valid, true).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);

        let dup_err = RemoteEntry::Docker { name: "broken".into(), container: "dev-2".into(), user: None };
        let err2 = save_remote_and_activate_at(&path, None, &dup_err, true).unwrap_err();
        assert_eq!(err2.kind(), std::io::ErrorKind::AlreadyExists);

        // create_only = false still upserts
        save_remote_and_activate_at(&path, None, &dup_valid, false).unwrap();
        let choices = parse_connection_choices(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(choices.active_remote.as_deref(), Some("dev"));
        assert!(choices.remotes.iter().any(|r| matches!(r, RemoteEntry::Docker { name, container, .. } if name == "dev" && container == "dev-2")));

        // New unique Docker remote succeeds with create_only = true and normalizes Some("") user
        let fresh = RemoteEntry::Docker { name: "fresh".into(), container: "fresh-c".into(), user: Some(String::new()) };
        save_remote_and_activate_at(&path, None, &fresh, true).unwrap();
        let saved_text = std::fs::read_to_string(&path).unwrap();
        let choices2 = parse_connection_choices(&saved_text).unwrap();
        assert_eq!(choices2.active_remote.as_deref(), Some("fresh"));
        assert!(choices2.remotes.iter().any(|r| matches!(r, RemoteEntry::Docker { name, user: None, .. } if name == "fresh")));

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn save_remote_updates_in_place_preserving_order_and_repairing_malformed_entries() {
        let root = crate::test_tmp().join(format!("herdr-remote-inplace-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("settings.json");
        std::fs::write(&path, serde_json::json!({
            "remotes": [
                {"kind": "docker", "name": "first", "container": "c-1"},
                {"kind": "podman", "name": "broken", "container": "bad", "extra": 42},
                {"kind": "docker", "name": "second", "container": "c-2"},
                {"kind": "docker", "name": "broken", "container": "dup-broken"}
            ]
        }).to_string()).unwrap();

        // Editing "first" updates index 0 in place; "broken" and "second" keep their relative order
        let edited_first = RemoteEntry::Docker { name: "first".into(), container: "c-1-new".into(), user: Some("alice".into()) };
        save_remote_and_activate_at(&path, Some("first"), &edited_first, false).unwrap();
        let raw_arr: Vec<serde_json::Value> = serde_json::from_str::<serde_json::Value>(&std::fs::read_to_string(&path).unwrap()).unwrap()["remotes"].as_array().unwrap().clone();
        assert_eq!(raw_arr[0]["name"], "first");
        assert_eq!(raw_arr[0]["container"], "c-1-new");
        assert_eq!(raw_arr[1]["name"], "broken");
        assert_eq!(raw_arr[1]["extra"], 42);
        assert_eq!(raw_arr[2]["name"], "second");
        assert_eq!(raw_arr[3]["name"], "broken");

        // Repairing "broken" with a rename to an existing remote ("second") is rejected
        let conflict = RemoteEntry::Docker { name: "second".into(), container: "repaired".into(), user: None };
        let err = save_remote_and_activate_at(&path, Some("broken"), &conflict, false).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);

        // Repairing "broken" and renaming to "repaired" replaces index 1 in place and drops duplicate "broken"
        let repaired = RemoteEntry::Docker { name: "repaired".into(), container: "c-repaired".into(), user: None };
        save_remote_and_activate_at(&path, Some("broken"), &repaired, false).unwrap();
        let raw_arr2: Vec<serde_json::Value> = serde_json::from_str::<serde_json::Value>(&std::fs::read_to_string(&path).unwrap()).unwrap()["remotes"].as_array().unwrap().clone();
        assert_eq!(raw_arr2.len(), 3);
        assert_eq!(raw_arr2[0]["name"], "first");
        assert_eq!(raw_arr2[1]["name"], "repaired");
        assert_eq!(raw_arr2[1]["container"], "c-repaired");
        assert_eq!(raw_arr2[2]["name"], "second");

        std::fs::remove_dir_all(root).unwrap();
    }
}
