//! The window. The chrome (`layouts/<name>.json`) is a tree of the locked
//! primitives; a `{ "tab": "active" }` block shows the selected
//! tab's terminals as it arranges them. Every visible part that isn't a
//! terminal is a mod. Commands (commands.rs) are the one way to change
//! anything: keys, mods, menus and agents all run them.

use crate::hc::Core;
mod corners;
mod floats;
mod movable;
mod pane_drag;
mod pane_size;
mod titlebar;

use crate::layout::{
    Axis, Background as Paint, Content, Divider, Fit, HeaderContent, Kind, Line, Node, PaneFrame,
    Size as Span,
};
use crate::layout_sync;
use crate::model::{self, Model, Tab};
use crate::mods::{self, Found, Instance, Request};
use crate::settings;
use crate::terminal::{TerminalEvent, TerminalView, scroll_target};
use gpui::prelude::FluentBuilder as _;
use gpui::*;
use herdr_shell::action::ShellAction;
use herdr_shell::{ShellRoot, ShellRuntime, Watcher};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

const HEADER_HEIGHT: f32 = 30.0;
const HANDLE: f32 = 6.0;

// The three native buttons plus their trailing breathing room (also used by the tabs mod).
const TRAFFIC_LIGHT_WIDTH: f32 = 64.0;

fn traffic_light_divider_inset(n: &Node, axis: Axis, index: usize, macos: bool, zoom: f32) -> f32 {
    if !macos || axis != Axis::Row || n.titlebar != Some(crate::layout::Titlebar::Layout) {
        return 0.0;
    }
    let Some([x, _]) = n.traffic_lights else {
        return 0.0;
    };
    let shown: Vec<_> = n.children().iter().filter(|child| !child.hidden).collect();
    let mut edge = n.padding.map_or(0.0, |padding| padding.axes().1)
        + index as f32 * (n.gap.unwrap_or(0.0) + n.divider.as_ref().map_or(0.0, |line| line.width));
    for child in shown.iter().take(index + 1) {
        let Some(Span::Px { px }) = child.size else {
            return 0.0;
        };
        edge += px;
    }
    if edge * zoom < x || edge * zoom > x + TRAFFIC_LIGHT_WIDTH {
        return 0.0;
    }
    // Keep the toolbar continuous above the rail; the divider starts with the content.
    shown
        .iter()
        .skip(index)
        .take(2)
        .filter_map(|column| {
            let header = column.children().iter().find(|child| !child.hidden)?;
            match header.size {
                Some(Span::Px { px }) if header.window_drag => Some(px),
                _ => None,
            }
        })
        .reduce(f32::min)
        .unwrap_or(0.0)
}

fn separator_line(row: bool, width: f32, color: Hsla, top: f32) -> Div {
    div()
        .bg(color)
        .when(row, |d| d.w(px(width)))
        .when(row && top == 0.0, |d| d.h_full())
        .when(row && top > 0.0, |d| d.absolute().top(px(top)).bottom_0())
        .when(!row, |d| d.h(px(width)).w_full())
}

fn c(name: &str) -> Hsla {
    settings::color_or_literal(name)
}

/// A color the layout paints behind its blocks. A see-through quick terminal
/// clears the backdrop ones, so only the terminals' own opacity is left
/// between the text and the desktop; mods and panels keep `c`'s solid colors.
fn layout_color(name: &str) -> Hsla {
    if settings::get().glass && matches!(name, "background" | "canvas") {
        return gpui::transparent_black();
    }
    c(name)
}

fn file(name: &str) -> PathBuf {
    mods::app_dir().join(name)
}

fn is_dark(a: gpui::WindowAppearance) -> bool {
    matches!(
        a,
        gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
    )
}

/// A layout's theme after picking `name`: it takes the half of its own
/// lightness; the other half stays (a single theme of the other lightness
/// becomes that half).
fn with_theme(was: Option<crate::layout::ThemeChoice>, name: String) -> crate::layout::ThemeChoice {
    use crate::layout::ThemeChoice::{One, Pair};
    let light = settings::theme_is_light(&name);
    let (l, d) = match was {
        Some(Pair { light, dark }) => (light, dark),
        Some(One(x)) if settings::theme_is_light(&x) == light => return One(name),
        Some(One(x)) => (x.clone(), x),
        None => (
            settings::DEFAULT_LIGHT.into(),
            settings::DEFAULT_DARK.into(),
        ),
    };
    if light {
        Pair {
            light: name,
            dark: d,
        }
    } else {
        Pair {
            light: l,
            dark: name,
        }
    }
}

fn mtime(p: &std::path::Path) -> Option<SystemTime> {
    std::fs::metadata(p).ok()?.modified().ok()
}

pub fn shell() -> String {
    if cfg!(windows) {
        let path = std::env::var_os("PATH").unwrap_or_default();
        return std::env::split_paths(&path)
            .map(|dir| dir.join("pwsh.exe"))
            .find(|exe| exe.is_file())
            .map_or_else(
                || "powershell.exe".into(),
                |exe| exe.to_string_lossy().into_owned(),
            );
    }
    std::env::var("SHELL")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/bin/sh".into())
}

fn unix_agent_argv(sh: String, cmd: Vec<String>, login: bool) -> Vec<String> {
    let name = std::path::Path::new(&sh)
        .file_name()
        .and_then(|s| s.to_str());
    if !matches!(name, Some("sh" | "bash" | "zsh" | "dash" | "ksh" | "fish")) {
        // Other shells cannot parse our wrapper: sh runs the command on the app's PATH, which the
        // installed check searches when the shell can't run it (`programs::installed_here`),
        // then the person's shell takes over.
        let path = std::env::var("PATH")
            .map(|p| format!("PATH='{}' ", p.replace('\'', "'\\''")))
            .unwrap_or_default();
        let mut run = vec![
            "/bin/sh".into(),
            "-c".into(),
            format!("{path}\"$@\"; exec \"$0\" -i"),
            sh,
        ];
        run.extend(cmd);
        return run;
    }
    let fish = name == Some("fish");
    let script = match (fish, login) {
        (true, true) => "command $argv[2..]; exec $argv[1] -li",
        (true, false) => "command $argv[2..]; exec $argv[1] -i",
        (false, true) => "\"$@\"; exec \"$0\" -li",
        (false, false) => "\"$@\"; exec \"$0\" -i",
    };
    let mut run = vec![
        sh.clone(),
        if login { "-lic" } else { "-ic" }.into(),
        script.into(),
        sh,
    ];
    run.extend(cmd);
    run
}

fn launch_failure(record: &Value, output: &str) -> Option<String> {
    let code = record["exit_code"].as_i64().filter(|c| *c != 0)?;
    let elapsed = record["finished_ms"]
        .as_u64()?
        .checked_sub(record["created_ms"].as_u64()?)?;
    if record["reason"].as_str() != Some("exited") || elapsed > 2000 {
        return None;
    }
    let lines = output
        .lines()
        .filter(|l| !l.trim().is_empty())
        .collect::<Vec<_>>();
    let tail = lines[lines.len().saturating_sub(5)..].join("\n");
    Some(if tail.is_empty() {
        format!("Exit code {code}")
    } else {
        format!("Exit code {code}\n{tail}")
    })
}

/// The shipped layouts (defaults/layouts): `main` is Herdr's window (spaces
/// sidebar, tab bar).
const LAYOUTS: &[(&str, &str)] = &[
    ("main", include_str!("../defaults/layouts/main.json")),
    (
        "terminals",
        include_str!("../defaults/layouts/terminals.json"),
    ),
    ("win98", include_str!("../defaults/layouts/win98.json")),
    (
        "dropdown",
        include_str!("../defaults/layouts/dropdown.json"),
    ),
];

/// Pictures shipped layouts name as their `preview`, written beside them.
const LAYOUT_PREVIEWS: &[(&str, &str)] =
    &[("win98.svg", include_str!("../defaults/layouts/win98.svg"))];

pub fn shipped_layouts() -> Vec<&'static str> {
    LAYOUTS.iter().map(|(n, _)| *n).collect()
}

fn shipped_layout(name: &str) -> &'static str {
    LAYOUTS
        .iter()
        .find(|(n, _)| *n == name)
        .unwrap_or(&LAYOUTS[0])
        .1
}

/// Whether the layout Herdr starts with is a drop-down (`"dropdown": true` on its root).
/// Read before the window opens: a window's kind can't change while it's open.
pub fn starts_dropdown() -> bool {
    // The same pick as the window's: a layout whose mods are gone starts on main.
    let Some(name) = mods::shared("layout")
        .and_then(|v| v.as_str().map(str::to_owned))
        .filter(|n| layout_path(n).exists() && missing_mods(n).is_empty())
    else {
        return false;
    };
    std::fs::read_to_string(layout_path(&name))
        .ok()
        .and_then(|text| serde_json::from_str::<Node>(&text).ok())
        .is_some_and(|n| n.dropdown)
}

/// A layout as shipped (main for names Herdr doesn't ship).
fn default_layout(name: &str) -> Node {
    serde_json::from_str(shipped_layout(name)).expect("defaults/layouts are valid")
}

/// `Name key = value`, built rather than parsed: gpui's parser never returns
/// on a value with a character like `.` (a mod folder `a.b`), so names go in whole.
fn key_context(name: &'static str, key: &'static str, value: &str) -> KeyContext {
    let mut context = KeyContext::default();
    context.add(name);
    context.set(key, value.to_owned());
    context
}

fn layout_path(name: &str) -> PathBuf {
    file(&format!("layouts/{name}.json"))
}

/// Layout names on disk, in order: main first, then the rest alphabetically.
/// A layout whose mods are gone (Zen after the update) isn't offered;
/// `layout.switch {name}` still reaches it.
pub(crate) fn layout_names() -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(file("layouts"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            e.file_name()
                .to_str()?
                .strip_suffix(".json")
                .map(str::to_owned)
        })
        .filter(|n| missing_mods(n).is_empty())
        .collect();
    names.sort_by_key(|n| (n != "main", n.clone()));
    names
}

fn state_path(name: &str) -> PathBuf {
    file(&format!("layouts/.state/{name}.json"))
}

/// The clicks on a layout (layout_sync.rs), none if unreadable.
fn read_state(name: &str) -> layout_sync::State {
    std::fs::read_to_string(state_path(name))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn state_text(s: &layout_sync::State) -> String {
    serde_json::to_string_pretty(s).unwrap_or_default() + "\n"
}

/// Where to set `path` aside: `<path>.<tag>-<time>`, with `-2`, `-3` ... when
/// that's taken, so an older one is never replaced.
pub(crate) fn aside(path: &std::path::Path, tag: &str) -> PathBuf {
    let stamp = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    (1..)
        .map(|i| {
            path.with_file_name(if i == 1 {
                format!("{name}.{tag}-{stamp}")
            } else {
                format!("{name}.{tag}-{stamp}-{i}")
            })
        })
        .find(|p| !p.exists())
        .unwrap_or_else(|| path.to_path_buf())
}

/// Writes through a temporary file and a rename, so a reader never sees half
/// a file. Says whether it worked.
fn write_atomic(path: &std::path::Path, text: &str) -> bool {
    match crate::persist::write_atomic(path, text) {
        Ok(()) => true,
        Err(error) => {
            tracing::warn!("cannot write {}: {error}", path.display());
            false
        }
    }
}

/// The mods a layout file names that aren't in mods/ (frame mods are always there).
fn missing_mods(name: &str) -> Vec<String> {
    fn walk(v: &Value, out: &mut Vec<String>) {
        match v {
            Value::Object(o) => o.iter().for_each(|(k, v)| match v {
                Value::String(s) if k == "mod" => out.push(s.clone()),
                _ => walk(v, out),
            }),
            Value::Array(a) => a.iter().for_each(|v| walk(v, out)),
            _ => {}
        }
    }
    let Ok(text) = std::fs::read_to_string(layout_path(name)) else {
        return vec![];
    };
    let Ok(layout) = serde_json::from_str::<Value>(&text) else {
        return vec![];
    };
    if layout["options"].as_object().is_some_and(|options| {
        options.values().any(|option| {
            matches!(option["kind"].as_str(), Some("switch" | "choice"))
                && option.get("set").is_some()
        })
    }) {
        // Let the layout reader report an invalid set before checking its mods.
        let Ok(parsed) = serde_json::from_str::<Node>(&text) else {
            return vec![];
        };
        if parsed.has_option_sets() {
            let dir = mods::mods_dir();
            let missing: BTreeSet<_> = parsed
                .required_option_mods()
                .filter(|name| !name.starts_with("frame-") && !dir.join(name).is_dir())
                .map(str::to_owned)
                .collect();
            return missing.into_iter().collect();
        }
    }
    let mut used = Vec::new();
    walk(&layout, &mut used);
    used.sort();
    used.dedup();
    used.retain(|m| !m.starts_with("frame-") && !mods::mods_dir().join(m).is_dir());
    used
}

fn install_layouts() {
    if let Err(e) = mods::sync_layouts(&mods::app_dir(), LAYOUTS) {
        tracing::warn!("cannot install layouts: {e}");
    }
    for (name, text) in LAYOUT_PREVIEWS {
        let _ = std::fs::write(file(&format!("layouts/{name}")), text);
    }
}

fn clone_destination(
    home: &std::path::Path,
    source: &str,
    requested: Option<String>,
    last_good: &Value,
) -> std::io::Result<String> {
    if !mods::valid_name(source) {
        return Err(std::io::Error::other("names use letters, digits, - or _"));
    }
    let saved = settings::saved_layout_names(home);
    let reserved = |name: &str| match &saved {
        Some(names) => names.contains(name),
        None => last_good.get(name).is_some(),
    };
    if let Some(name) = requested {
        if reserved(&name) {
            return Err(settings::layout_options_taken(&name));
        }
        return Ok(name);
    }
    Ok(mods::available_name(
        &home.join("layouts"),
        &format!("{source}-copy"),
        ".json",
        reserved,
    ))
}

fn clone_layout(
    home: &std::path::Path,
    name: &str,
    to: &str,
) -> std::io::Result<Option<settings::CopyLayoutOptionsError>> {
    if !mods::valid_name(name) || !mods::valid_name(to) {
        return Err(std::io::Error::other("names use letters, digits, - or _"));
    }
    let dir = home.join("layouts");
    let destination = dir.join(format!("{to}.json"));
    let clicks = dir.join(".state").join(format!("{to}.json"));
    let previous_clicks = match std::fs::read(&clicks) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    let mut node: Node =
        serde_json::from_str(&std::fs::read_to_string(dir.join(format!("{name}.json")))?)?;
    node.cloned_from = Some(crate::layout::ClonedFrom {
        name: name.into(),
        version: env!("CARGO_PKG_VERSION").into(),
    });
    let text = layout_sync::text_of(&node);
    use std::io::Write;
    let dest = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&destination)?;
    let result = (|| {
        let mut dest = dest;
        dest.write_all(text.as_bytes())?;
        mods::copy_layout_state(home, name, to)?;
        match settings::copy_layout_options(home, name, to) {
            Ok(()) => Ok(None),
            Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {
                Err(error.error)
            }
            Err(error) => Ok(Some(error)),
        }
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(destination);
        if let Some(previous) = previous_clicks {
            let _ = crate::persist::write_atomic(&clicks, previous);
        } else {
            let _ = std::fs::remove_file(clicks);
        }
    }
    result
}

struct Term {
    view: Entity<TerminalView>,
    address: String,
    focus: FocusHandle,
    _sub: Subscription,
}

enum TerminalChange {
    Keep {
        space: String,
        tab: String,
        pane: String,
        name: String,
        target: Option<String>,
        axis: Axis,
    },
    Park,
}

struct PendingTerminalChange {
    change: TerminalChange,
    reply: std::sync::mpsc::Receiver<Result<(), String>>,
}

/// The slot of a terminal shown in a pane in place of its own (`<pane>#swap`).
const SWAP: &str = "#swap";

/// The share of the script VM's heap ceiling past which a mod edit starts a
/// new VM instead of reloading into the old one (`files_changed`).
const RESTART_MODS_AT: f64 = 0.75;

/// QuickJS reports allocation failures both as exceptions and as host errors.
fn out_of_memory(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        let message = cause.to_string();
        message.contains("out of memory")
            || message.contains("Allocation failed while creating object")
    })
}

struct Copy {
    inst: Instance,
    /// Its number for commands (`mods::prepare_load`); 0 if it never loaded.
    id: u64,
    root: Option<Entity<ShellRoot>>,
    _watch: Option<Watcher>,
    error: Option<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum OverlayKind {
    Dialog,
    Popup,
    Toast,
    /// Stays until closed, moves where it's dropped, comes to the front when
    /// pressed (`movable.rs`). Never holds the keyboard on its own.
    Window,
}

impl OverlayKind {
    /// Dialogs and popups hold the keyboard while open (Esc closes them).
    fn modal_keys(self) -> bool {
        matches!(self, OverlayKind::Dialog | OverlayKind::Popup)
    }
}

struct Overlay {
    id: String,
    kind: OverlayKind,
    slot: String,
    at: Point<Pixels>,
    /// As designed; drawn at the current zoom. Up to 1: a share of the window.
    size: Size<f32>,
    expires: Option<Instant>,
    focus: FocusHandle,
    /// Blocks instead of one mod (terminals too), ids prefixed with the overlay's.
    layout: Option<Node>,
    /// `at: "top"`: centered, this far below the window's top.
    top: Option<f32>,
    /// As tall as its content (size.height is the most).
    fit: bool,
    /// A click beside it doesn't close it (the first-run welcome).
    modal: bool,
    /// `frame: "none"`: no border, corners, shadow or background; the mod draws its own.
    bare: bool,
    /// A window: where its top left is (None: centered) and its name (`key`).
    place: Option<Point<Pixels>>,
    key: Option<String>,
    /// The app's own screen (a `frame-` mod: What's new, the welcome): only
    /// its own close ends it, never a layout switch.
    frame: bool,
}

enum DividerResize {
    Before,
    After,
    Both,
}

struct Drag {
    container: String,
    index: usize,
    axis: Axis,
}

#[derive(Default)]
struct Watched {
    settings: Option<SystemTime>,
    keys: Option<SystemTime>,
    programs: Option<SystemTime>,
}

pub struct AppWindow {
    core: Arc<Core>,
    runtime: Option<Rc<ShellRuntime>>,
    restarting_mods: bool,
    load_recovery: Option<Instant>,
    failed_loads: HashSet<String>,
    mod_stamps: RefCell<HashMap<String, crate::files::ModStamp>>,
    chrome: Node,
    /// Which layout `chrome` is (`layouts/<name>.json`).
    layout_name: String,
    /// The agent an `{ "agent": "focused" }` block shows (by address); any core
    /// terminal, so sub-agents outside workspaces work too.
    agent: Option<String>,
    /// The agent view that has the keyboard, so it's only taken on change.
    agent_focused: Option<String>,
    /// Panes showing another terminal for now (pane → address), e.g. a sub-agent
    /// looked at in place of its parent. Not saved; the pane keeps its own.
    swapped: HashMap<String, String>,
    float_drag: Option<floats::FloatDrag>,
    pane_drag: Option<pane_drag::PaneDrag>,
    pane_grip_hover: Option<String>,
    /// Each pane's top row the grip sits centered in: its top header, else a strip.
    pane_grip_rows: RefCell<HashMap<String, f32>>,
    /// A window (`kind: "window"` overlay) being pressed or dragged.
    win_drag: Option<movable::WinDrag>,
    float_anims: HashMap<String, floats::FloatAnim>,
    float_reveal: HashMap<String, floats::Reveal>,
    float_hover: HashSet<String>,
    /// Bumped on every hover change, so a delayed leave knows it's still current.
    float_leave: HashMap<String, u64>,
    divider_hover: HashSet<(String, usize)>,
    divider_hover_epoch: u64,
    divider_window_hovered: bool,
    model: Model,
    /// Terminal views by block id (panes and chrome terminal blocks).
    terms: HashMap<String, Term>,
    /// Mod copies by slot (block id, `<stack>#header`, or `overlay:<id>`).
    copies: HashMap<String, Copy>,
    overlays: Vec<Overlay>,
    toast_scroll: ScrollHandle,
    folders: BTreeMap<String, Found>,
    link_handlers: Rc<RefCell<crate::links::Handlers>>,
    failed_link_enrollments: HashSet<String>,
    link_errors: BTreeMap<String, String>,
    link_tasks: HashMap<String, Task<()>>,
    /// View placements and link enrollments already offered to a layout.
    seen: BTreeSet<String>,
    bounds: Rc<RefCell<HashMap<String, Bounds<Pixels>>>>,
    hidden_fit: pane_size::HiddenFit,
    drag: Option<Drag>,
    written_layout: String,
    /// The shown layout as its file has it; `chrome` is this plus the clicks
    /// (layout_sync.rs).
    file_chrome: Node,
    // The authored tree with clicks is kept in chrome. Only the projection is rendered.
    option_projection: Option<crate::layout::Projection>,
    option_projection_dirty: bool,
    written_state: String,
    picked_theme: Option<crate::layout::ThemeChoice>,
    /// Whether the shown layout's file read and parsed (or is simply
    /// missing): a broken one is never written over.
    layout_file_ok: bool,
    written_view: String,
    /// settings.json: zoom and sounds.
    person: settings::Person,
    /// What the last command made or why it didn't (for callers that wait for it).
    reply: Option<Value>,
    /// The `where` label last written per terminal address.
    written_where: HashMap<String, String>,
    /// `herdr.seen` turns written but not yet back from the core.
    written_seen: HashMap<String, u64>,
    /// Agents the person is looking at, and the turn they were shared as seen at.
    looked: HashMap<String, u64>,
    watched: Watched,
    /// Core's terminal records by address.
    live: HashMap<String, Value>,
    listed_once: bool,
    /// Live folders by address (from the shell process).
    cwds: HashMap<String, String>,
    /// When each terminal's repo and branch were last read, and what it was doing.
    folders_checked: HashMap<String, FolderCheck>,
    /// When Herdr started each terminal: a listing already in flight can't know them yet.
    born: RefCell<HashMap<String, Instant>>,
    /// Connection epoch: ignore replies from an old connection.
    core_generation: u64,
    checking_closed: bool,
    documents_watching: bool,
    draining: bool,
    changing_terminals: HashSet<String>,
    /// Closed terminals stay excluded until kill completes and a listing drops them.
    closing_terminals: HashMap<String, bool>,
    pending_terminals: std::collections::BTreeMap<String, PendingTerminalChange>,
    /// Each machine owns a document; the empty key is this core.
    documents: std::collections::BTreeMap<String, crate::mirror_sync::Slot>,
    initial_view: Option<crate::mirror::View>,
    pointer: Point<Pixels>,
    /// Where a press on a `window_drag` node started, until it moves the window.
    drag_from: Option<Point<Pixels>>,
    titlebar_applied: Option<(crate::layout::Titlebar, Option<[f32; 2]>)>,
    blur_applied: (gpui::WindowBackgroundAppearance, Option<f32>),
    focused_pane: Option<String>,
    /// The mod block holding the keyboard for directional navigation.
    focused_block: Option<String>,
    synced_model_pane: Option<String>,
    /// A terminal block in a window (an overlay's layout) holding the keyboard.
    /// `focused()` reports it like a layout terminal block; the focused pane stays.
    window_terminal: Option<String>,
    /// Whether the last sync showed the tab, to hand it the keyboard back when a stack shows it again.
    tab_shown: bool,
    pane_history: Vec<String>,
    window_active: bool,
    /// The system's appearance; a layout with a light and a dark theme follows it.
    system_dark: bool,
    /// The OS tells us when files change (`files.rs`); else the disk is polled.
    file_events: Option<crate::files::FileEvents>,
    polls: u64,
    /// The downloaded update the frame's pill offers, and the one closed for now.
    /// What's waiting, in words (`update_label`).
    update_ready: Option<String>,
    update_dismissed: Option<String>,
    core_update_error_dismissed: Option<String>,
    update_success: bool,
    update_status: String,
    focus: FocusHandle,
    _tasks: Vec<Task<()>>,
    /// Gives the keyboard back when what had it leaves the screen (`restore_focus`).
    _focus_lost: Option<Subscription>,
    /// Remembers where the window is (`place.rs`); the write waiting to settle.
    _place: Option<Subscription>,
    place_write: Option<Task<()>>,
    /// Tells mods when the window stops or starts being shown (`window().visible`).
    _visibility: Option<Subscription>,
    /// The quick terminal's `auto_hide` (quick.rs).
    _quick: Option<Subscription>,
    /// `window.see_through`: the quick terminal's `opacity` applies (else solid).
    see_through: bool,
}

impl AppWindow {
    pub fn new(
        core: Arc<Core>,
        requests: async_channel::Receiver<Request>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let file_events = crate::files::watch(
            &mods::app_dir(),
            #[cfg(test)]
            cx.background_executor().clone(),
        );
        Self::with_file_events(core, requests, file_events, window, cx)
    }

    fn with_file_events(
        core: Arc<Core>,
        requests: async_channel::Receiver<Request>,
        file_events: Option<crate::files::FileEvents>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let runtime = ShellRuntime::new(cx)
            .map_err(|e| tracing::error!("script runtime failed, mods are off: {e:#}"))
            .ok();
        if let (Some(runtime), Some(events)) = (&runtime, &file_events) {
            runtime.set_source_revision_provider(events.revision_provider());
        }
        mods::note_fonts(cx);
        let seen = std::fs::read_to_string(file("seen.json"))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        let mut w = AppWindow {
            core,
            runtime,
            restarting_mods: false,
            load_recovery: None,
            failed_loads: HashSet::new(),
            mod_stamps: RefCell::new(HashMap::new()),
            chrome: default_layout("main"),
            layout_name: "main".into(),
            agent: None,
            agent_focused: None,
            swapped: HashMap::new(),
            float_drag: None,
            pane_drag: None,
            pane_grip_hover: None,
            pane_grip_rows: RefCell::default(),
            win_drag: None,
            float_anims: HashMap::new(),
            float_reveal: HashMap::new(),
            float_hover: HashSet::new(),
            float_leave: HashMap::new(),
            divider_hover: HashSet::new(),
            divider_hover_epoch: 0,
            divider_window_hovered: true,
            model: Model::default(),
            terms: HashMap::new(),
            copies: HashMap::new(),
            overlays: Vec::new(),
            toast_scroll: ScrollHandle::new(),
            folders: mods::scan(&BTreeMap::new()),
            link_handlers: Rc::default(),
            failed_link_enrollments: HashSet::new(),
            link_errors: BTreeMap::new(),
            link_tasks: HashMap::new(),
            seen,
            bounds: Default::default(),
            hidden_fit: Default::default(),
            drag: None,
            written_layout: String::new(),
            file_chrome: default_layout("main"),
            option_projection: None,
            option_projection_dirty: false,
            written_state: String::new(),
            picked_theme: None,
            layout_file_ok: true,
            written_view: String::new(),
            person: settings::Person::default(),
            reply: None,
            written_where: HashMap::new(),
            written_seen: HashMap::new(),
            looked: HashMap::new(),
            watched: Watched::default(),
            live: HashMap::new(),
            listed_once: false,
            cwds: HashMap::new(),
            folders_checked: HashMap::new(),
            born: RefCell::new(HashMap::new()),
            core_generation: 0,
            checking_closed: false,
            documents_watching: false,
            draining: false,
            changing_terminals: HashSet::new(),
            closing_terminals: HashMap::new(),
            pending_terminals: Default::default(),
            documents: {
                let mut local = crate::mirror_sync::Slot::default();
                local.connection(true, None, None);
                [(String::new(), local)].into()
            },
            initial_view: std::fs::read_to_string(file("view.json"))
                .ok()
                .and_then(|s| serde_json::from_str(&s).ok()),
            pointer: Point::default(),
            drag_from: None,
            titlebar_applied: None,
            // Windows open opaque: leave the platform alone until a layout asks for blur.
            blur_applied: (gpui::WindowBackgroundAppearance::Opaque, None),
            focused_pane: None,
            focused_block: None,
            synced_model_pane: None,
            window_terminal: None,
            tab_shown: true,
            pane_history: Vec::new(),
            window_active: true,
            system_dark: is_dark(window.appearance()),
            file_events,
            polls: 0,
            update_ready: None,
            update_dismissed: None,
            core_update_error_dismissed: None,
            update_success: false,
            update_status: String::new(),
            focus: cx.focus_handle(),
            _tasks: Vec::new(),
            _focus_lost: None,
            _place: None,
            place_write: None,
            _visibility: None,
            _quick: None,
            see_through: true,
        };
        w._focus_lost =
            Some(cx.on_focus_lost(window, |this, window, cx| this.restore_focus(window, cx)));
        w._place = Some(cx.observe_window_bounds(window, |this, window, cx| {
            if let Some(t) = crate::place::changed(window, cx) {
                this.place_write = Some(t);
            } else if crate::quick::on() && crate::quick::resizing() {
                this.place_write = Some(this.save_quick_height(window, cx));
            }
        }));
        // A hidden window draws no frames, so publish here rather than in render:
        // a mod's timer can see it and stop work nobody can see.
        w._visibility = Some(cx.observe_window_visibility(window, |this, _, window, cx| {
            if mods::publish_window(this.window_json(window)) {
                this.refresh_snapshot_mods(cx);
            }
        }));
        if crate::quick::on() {
            crate::quick::install(window, cx);
            w._quick = Some(cx.observe_window_activation(window, |_, window, cx| {
                crate::quick::focus_changed(window.is_window_active(), cx)
            }));
        }
        let closing = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            // macOS: the red button hides the app instead, so alerts keep ringing;
            // the Dock icon or a new launch brings it back, Cmd+Q quits.
            if cfg!(target_os = "macos") {
                cx.hide();
                return false;
            }
            let _ = closing.update(cx, |this, cx| {
                this.drain_documents(window, cx);
                this.close_mods_now(
                    std::time::Instant::now() + Duration::from_millis(250),
                    window,
                    cx,
                );
            });
            crate::place::save(window, cx);
            true
        });
        settings::install_themes();
        crate::programs::install_icons();
        install_layouts();
        w.reload_config(window, cx);
        let name = mods::shared("layout")
            .and_then(|v| v.as_str().map(str::to_owned))
            .filter(|n| layout_path(n).exists());
        // A layout whose mods are gone (Zen, T4, ADE after the update took
        // theirs) starts on Herdr's instead of a wall of "did not load".
        let gone = name.as_deref().map(missing_mods).unwrap_or_default();
        w.load_layout(if gone.is_empty() {
            name.as_deref().unwrap_or("main")
        } else {
            "main"
        });
        #[cfg(target_os = "macos")]
        crate::macos::refresh_menus(cx);
        w.apply_look(window, cx);
        w.show_layout_notes(window, cx);
        if let (Some(n), false) = (&name, gone.is_empty()) {
            let note = json!({ "title": format!("{n} needs mods that aren't here"), "body": format!("Showing Herdr instead. Missing: {}. Your {n} layout file is still there.", gone.join(", ")), "level": "info", "timeout": 12000 });
            w.open_overlay(
                mods::new_overlay_id(),
                json!({ "kind": "toast", "notification": note }),
                window,
                cx,
            );
        }

        w._tasks.push(cx.spawn_in(window, async move |this, cx| {
            loop {
                if this
                    .update_in(cx, |this, window, cx| this.poll(window, cx))
                    .is_err()
                {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(400))
                    .await;
            }
        }));
        if let Some(events) = w.file_events.clone() {
            w._tasks.push(cx.spawn_in(window, async move |this, cx| {
                while let Ok(mut changed) = events.changes.recv().await {
                    // An editor's save is several events: take them together.
                    cx.background_executor()
                        .timer(Duration::from_millis(80))
                        .await;
                    while let Ok(more) = events.changes.try_recv() {
                        changed.extend(more);
                    }
                    if this
                        .update_in(cx, |this, window, cx| {
                            this.files_changed(changed, window, cx)
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            }));
        }
        w._tasks.push(cx.spawn_in(window, async move |this, cx| {
            while let Ok(req) = requests.recv().await {
                let req = match req {
                    Request::Control { cmd, reply } => {
                        if let Some(path) = cmd.get("shot").and_then(Value::as_str) {
                            if this.upgrade().is_none() {
                                break;
                            }
                            (**cx).update(crate::terminal::flush_output_clock);
                            let body = match crate::control::save_shot(
                                cx.window_handle(),
                                cx,
                                std::path::Path::new(path),
                            ) {
                                Ok(()) => json!({ "path": path }),
                                Err(error) => {
                                    json!({ "error": format!("cannot save screenshot: {error:#}") })
                                }
                            };
                            let _ = reply.send(body);
                            continue;
                        }
                        Request::Control { cmd, reply }
                    }
                    other => other,
                };
                if this
                    .update_in(cx, |this, window, cx| this.handle(req, window, cx))
                    .is_err()
                {
                    break;
                }
            }
        }));
        w._tasks.push(cx.spawn_in(window, async move |this, cx| {
            // The terminals come from the core's events (a snapshot, then each
            // change), not from listing them all every tick; machines, which
            // send no events, are asked now and then.
            let mut subscription = None;
            let mut subscribed_generation = u64::MAX;
            let mut event_lines = crate::hc::EventLines::default();
            let mut known_machines = Value::Null;
            let (mut tick, mut relist) = (0u64, false);
            loop {
                let Ok((core, generation)) =
                    this.update(cx, |this, _| (this.core.clone(), this.core_generation))
                else {
                    break;
                };
                if generation != subscribed_generation {
                    drop(subscription.take());
                    event_lines = crate::hc::EventLines::default();
                    subscribed_generation = generation;
                    let local_core = core.clone();
                    let (sub, result) = cx
                        .background_executor()
                        .spawn(async move {
                            let sub = local_core.subscribe().ok();
                            let result = crate::mirror_sync::round(
                                &local_core,
                                crate::mirror_sync::Work {
                                    machine: String::new(),
                                    version: 0,
                                    write: None,
                                },
                            );
                            (sub, result)
                        })
                        .await;
                    subscription = sub.map(|(channel, events, snapshot)| {
                        event_lines = crate::hc::EventLines::new(&snapshot);
                        (channel, events)
                    });
                    (tick, relist) = (0, true);
                    if this
                        .update_in(cx, |this, window, cx| {
                            if generation != this.core_generation {
                                return;
                            }
                            this.documents
                                .entry(String::new())
                                .or_default()
                                .connection(true, None, None);
                            this.documents_updated(None, vec![result], window, cx);
                            this.sync(window, cx);
                        })
                        .is_err()
                    {
                        break;
                    }
                }
                let ask_machines = tick.is_multiple_of(5);
                tick += 1;
                let relisting = std::mem::take(&mut relist);
                let (sub, machines, refresh, listed, lines, machine_names) = cx
                    .background_executor()
                    .spawn(async move {
                        // The local stream forwards remote doc events too.
                        let mut sub = subscription;
                        let (mut refresh, mut terminals) = (false, relisting);
                        if sub.is_none()
                            && let Ok((channel, events, snapshot)) = core.subscribe()
                        {
                            event_lines = crate::hc::EventLines::new(&snapshot);
                            sub = Some((channel, events));
                            (refresh, terminals) = (true, true);
                        }
                        let mut closed = false;
                        if let Some((channel, events)) = &sub {
                            while let Ok(event) = events.try_recv() {
                                if let crate::hc::Stream::Data(bytes) = event {
                                    let pushed = event_lines.push(&bytes);
                                    refresh |= pushed.docs;
                                    terminals |= pushed.terminals;
                                    core.credit(*channel, bytes.len());
                                } else {
                                    (refresh, closed) = (true, true);
                                }
                            }
                        }
                        // A stream that ended is subscribed to again, with a fresh snapshot.
                        if closed {
                            sub = None;
                        }
                        let machines = if ask_machines || terminals {
                            core.call("machine.list", json!({})).ok()
                        } else {
                            None
                        };
                        let machines_changed =
                            machines.as_ref().is_some_and(|m| m != &known_machines);
                        if let Some(m) = &machines {
                            known_machines = m.clone();
                        }
                        let listed = (terminals || machines_changed)
                            .then(|| event_lines.live_for(&core.hello, &known_machines));
                        (sub, machines, refresh, listed, event_lines, known_machines)
                    })
                    .await;
                let watching = sub.is_some();
                subscription = sub;
                event_lines = lines;
                known_machines = machine_names;
                let (seen, resynced) = event_lines.take_seen();
                if this
                    .update_in(cx, |this, window, cx| {
                        if generation != this.core_generation {
                            return;
                        }
                        // Our seen writes the core has applied (or, after a fresh
                        // snapshot, can't tell): its labels decide again.
                        if resynced {
                            this.written_seen.clear();
                        } else {
                            this.written_seen
                                .retain(|a, w| seen.get(a).is_none_or(|s| s < w));
                        }
                        this.documents_watching = watching;
                        if watching {
                            this.documents
                                .entry(String::new())
                                .or_default()
                                .connection(true, None, None);
                        }
                        let changed = this.documents_updated(machines, vec![], window, cx);
                        match listed {
                            Some(v) => this.terminals_listed(v, window, cx),
                            None => this.tend_terminals(false, window, cx),
                        }
                        if changed {
                            this.sync(window, cx);
                        }
                        this.fit_hidden_tabs(window, cx);
                        this.flush_documents(refresh, window, cx);
                    })
                    .is_err()
                {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(500))
                    .await;
            }
        }));
        w._tasks.push(cx.spawn_in(window, async move |this, cx| {
            // Cores restart (upgrades, crashes) and their programs survive: keep
            // the panes, reconnect, reattach the same terminals.
            loop {
                let Ok(core) = this.update(cx, |this, _| this.core.clone()) else {
                    break;
                };
                core.closed().await;
                tracing::warn!("lost the core; reconnecting");
                crate::telemetry::count("core_lost");
                let fresh = loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(1000))
                        .await;
                    if let Ok(core) = cx
                        .background_executor()
                        .spawn(async { Core::connect() })
                        .await
                    {
                        break core;
                    }
                };
                if this
                    .update(cx, |this, cx| this.reconnected(fresh, cx))
                    .is_err()
                {
                    break;
                }
            }
        }));
        Self::note_core(&w.core);
        w.sync(window, cx);
        w.restore_focus(window, cx);
        // The first time the app opens: the frame's welcome (it sets
        // "frame.welcomed" when you start or skip).
        cx.defer_in(window, |this, window, cx| {
            this.open_kept_windows(window, cx)
        });
        // 0.1.0 kept space colors under its own word.
        if mods::shared("space.colors").is_none()
            && let Some(c) = mods::shared("project.colors")
        {
            mods::set_shared("space.colors".into(), c);
        }
        let first_install = mods::shared("frame.welcomed").is_none();
        crate::update_notes::started(first_install);
        if first_install {
            cx.defer_in(window, |this, window, cx| this.open_welcome(window, cx));
        } else if !crate::update_notes::spotlights().is_empty() {
            cx.defer_in(window, |this, window, cx| {
                this.open_whats_new(false, window, cx)
            });
        } else {
            w.update_success = crate::update_notes::changed();
        }
        crate::telemetry::window_open();
        w
    }

    /// What telemetry.rs counts: how much is open, never what's in it.
    fn observe(&self) {
        if !crate::telemetry::collecting() {
            return;
        }
        let m = &self.model;
        let agents: Vec<&model::Agent> = m
            .agents
            .iter()
            .filter(|(a, _)| self.live.contains_key(*a) && m.status(a).is_some())
            .map(|(_, a)| a)
            .collect();
        crate::telemetry::observe(crate::telemetry::Observation {
            foreground: self.window_active,
            agents_working: agents
                .iter()
                .filter(|a| a.word.as_deref() == Some("working"))
                .count(),
            agents: agents.iter().map(|a| a.app.clone()).collect(),
            spaces: m.spaces.len(),
            tabs: m.spaces.iter().map(|p| p.tabs.len()).sum(),
            terminals: m
                .spaces
                .iter()
                .flat_map(|p| &p.tabs)
                .map(|c| model::addresses(&c.root).len())
                .sum(),
            layout: self.layout_name.clone(),
            mods: self.visible().1.into_iter().map(|(_, i)| i.name).collect(),
            theme: settings::get().theme.clone(),
            welcome: mods::shared("frame.welcomed").and_then(|v| v.as_str().map(str::to_owned)),
        });
    }

    /// After an update: unseen spotlights. Asked for: the pending range, or this version's notes.
    fn open_whats_new(&mut self, asked: bool, window: &mut Window, cx: &mut Context<Self>) {
        let notes = if asked {
            crate::update_notes::notes(crate::update::ready().as_deref())
        } else {
            crate::update_notes::spotlights()
        };
        if notes.is_empty() {
            self.run("app.settings", json!({ "section": "updates" }), window, cx);
            return;
        }
        let viewport = window.viewport_size();
        let width = 880.0_f32.min((f32::from(viewport.width) / settings::zoom() - 24.0).max(1.0));
        let height = 760.0_f32.min((f32::from(viewport.height) / settings::zoom() - 24.0).max(1.0));
        let spec = json!({ "mod": "frame-whatsnew", "kind": "window", "width": width, "height": height, "props": { "notes": notes } });
        self.open_overlay(mods::new_overlay_id(), spec, window, cx);
    }

    fn open_welcome(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A window over the live app (nothing dims), centered and movable:
        // each step changes what's behind it, and a click beside it doesn't end it.
        let spec = json!({ "mod": "frame-welcome", "kind": "window", "width": 660, "height": 600 });
        self.open_overlay(mods::new_overlay_id(), spec, window, cx);
    }

    /// Tells the updater which core this is and who owns it (off the UI thread).
    fn note_core(core: &Arc<Core>) {
        let core = core.clone();
        std::thread::spawn(move || {
            if let Ok(s) = core.call("server.status", json!({})) {
                let text = |k: &str| s.get(k).and_then(Value::as_str).map(str::to_owned);
                crate::update::set_core(
                    text("version").map(|v| v.trim_start_matches("hc ").to_owned()),
                    text("installed_by"),
                );
            }
        });
    }

    fn reconnected(&mut self, core: Arc<Core>, cx: &mut Context<Self>) {
        tracing::info!("reconnected to the core");
        self.core_generation += 1;
        self.documents_watching = false;
        for (machine, slot) in &mut self.documents {
            slot.available = false;
            slot.connected = machine.is_empty();
            slot.read_attempted = false;
            slot.pending = None;
            slot.blocked = false;
        }
        Self::note_core(&core);
        self.core = core.clone();
        self.publish(cx);
        for t in self.terms.values() {
            t.view.update(cx, |v, cx| v.reattach(core.clone(), cx));
        }
        cx.notify();
    }

    fn report(&self, what: &str, message: &str) {
        tracing::warn!("{what}.json not applied: {message}");
        let _ = std::fs::write(
            file(&format!("{what}.error")),
            format!("{what}.json was not applied: {message}\n"),
        );
    }

    // ---- config files ------------------------------------------------------

    /// Changes settings.json from inside the app (the zoom keys). If the file
    /// is broken mid-edit, the change applies for now without touching it.
    fn write_person(
        &mut self,
        change: impl FnOnce(&mut settings::Person),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let broken = settings::load_person().is_err();
        change(&mut self.person);
        if !broken {
            match settings::write_person(&self.person) {
                Ok(()) => {
                    self.watched.settings = None;
                    self.reload_config(window, cx);
                    return;
                }
                Err(e) => tracing::warn!("cannot write settings.json: {e}"),
            }
        }
        self.apply_look(window, cx);
    }

    /// The quick terminal moved or resized: once its edge is let go, a new height goes to settings.json (the task replaces the last one, which cancels it).
    fn save_quick_height(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(400))
                    .await;
                if !crate::quick::resizing() {
                    break;
                }
            }
            let _ = this.update_in(cx, |this, window, cx| {
                if let Some(height) = crate::quick::resized_height() {
                    this.write_person(
                        |p| p.quick_terminal.get_or_insert_default().height = height,
                        window,
                        cx,
                    );
                }
                // A drag on the top edge leaves the drop-down off the top of the screen.
                crate::quick::refit(cx);
            });
        })
    }

    fn shown_chrome(&self) -> &Node {
        self.option_projection
            .as_ref()
            .map_or(&self.chrome, |projection| &projection.tree)
    }

    fn chrome_mut(&mut self) -> &mut Node {
        self.option_projection_dirty = true;
        &mut self.chrome
    }

    fn refresh_option_projection(&mut self) -> bool {
        if !std::mem::take(&mut self.option_projection_dirty) {
            return false;
        }
        let next = self.chrome.project_options(
            &self.file_chrome,
            &self
                .chrome
                .resolve_options(&self.person.layouts[&self.layout_name]),
            |name| self.folders.get(name).is_some_and(|folder| folder.has_view),
        );
        let previous = self.option_projection.as_ref();
        let next_tree = next.as_ref();
        let effects_changed = crate::layout::Projection::effects_changed(previous, next_tree);
        let changed = effects_changed || next_tree.map(|p| &p.tree) != previous.map(|p| &p.tree);
        if effects_changed {
            // A terminal launched during sync must wait for the next measured context.
            let mut bounds = self.bounds.borrow_mut();
            for tree in [
                self.shown_chrome(),
                next.as_ref().map_or(&self.chrome, |p| &p.tree),
            ] {
                for node in tree
                    .walk()
                    .into_iter()
                    .filter(|node| matches!(node.content(), Some(Content::Context { .. })))
                {
                    bounds.remove(&node.id);
                }
            }
            self.hidden_fit = Default::default();
        }
        self.option_projection = next;
        changed
    }

    fn option_binds(&self, id: &str, field: &str) -> bool {
        self.option_projection
            .as_ref()
            .is_some_and(|projection| projection.binds(id, field))
    }

    /// Runs with the shown layout's look (its root node) at the person's zoom.
    fn apply_look(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.refresh_option_projection();
        // A layout's fonts arrive with its mod: added since the start, they load now.
        if settings::load_home_fonts(cx) {
            mods::note_fonts(cx);
        }
        let mut s =
            settings::Settings::compose(&self.person, &self.shown_chrome().look, self.system_dark);
        if crate::quick::on() && self.see_through {
            s = s.in_quick_terminal();
        }
        let mut problems = s.problems();
        if let Err(e) =
            crate::quick::set_key(s.quick_terminal.as_ref().and_then(|q| q.key.as_deref()))
        {
            problems.push(e);
        }
        if !problems.is_empty() {
            self.report_layout(&problems.join("; "));
        }
        let fit =
            |s: &settings::Settings| s.quick_terminal.as_ref().map(|q| (q.height, q.fullscreen));
        if crate::quick::on() && fit(&settings::get()) != fit(&s) {
            crate::quick::refit(cx);
        }
        if settings::set(s) {
            for term in self.terms.values() {
                term.view.read(cx).refresh_theme();
            }
            self.sync_terminal_padding(cx);
            mods::apply_theme(cx);
            self.refresh_mods(cx);
            window.refresh();
        }
    }

    fn reload_config(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let s_time = mtime(&settings::path());
        if s_time.is_none() || s_time != self.watched.settings {
            let loaded = settings::load_person();
            crate::telemetry::set_setting(settings::telemetry_setting(&loaded));
            match loaded {
                Ok(p) => {
                    self.option_projection_dirty = true;
                    self.person = p;
                    let _ = std::fs::remove_file(file("settings.error"));
                }
                Err(e) => self.report("settings", &e),
            }
            self.watched.settings = s_time;
            let changed = self.refresh_option_projection();
            self.apply_look(window, cx);
            if changed {
                self.reset_divider_interaction();
                self.sync(window, cx);
            } else if self.publish_layout_options() {
                self.refresh_snapshot_mods(cx);
            }
        }
        let k_time = mtime(&crate::keys::path());
        if k_time.is_none() || k_time != self.watched.keys {
            match crate::keys::load() {
                Ok(bindings) => {
                    crate::keys::install(bindings, cx);
                    let _ = std::fs::remove_file(file("keys.error"));
                }
                Err(e) => {
                    self.report("keys", &e);
                    if self.watched.keys.is_none() {
                        crate::keys::install(vec![], cx);
                    }
                }
            }
            self.watched.keys = mtime(&crate::keys::path());
        }
        let p_time = mtime(&crate::programs::path());
        if p_time != self.watched.programs {
            match crate::programs::load() {
                Ok(()) => {
                    let _ = std::fs::remove_file(file("programs.error"));
                }
                Err(e) => self.report("programs", &e),
            }
            self.watched.programs = p_time;
            self.publish(cx);
        }
    }

    fn reset_divider_interaction(&mut self) {
        self.drag = None;
        self.divider_hover.clear();
        // Recheck hover under a stationary pointer even if the new tree reuses node ids.
        self.divider_hover_epoch += 1;
    }

    /// Makes `name` the shown layout (its file, or its default if missing or
    /// broken), with the person's clicks on it.
    fn load_layout(&mut self, name: &str) {
        self.reset_divider_interaction();
        self.layout_name = name.to_owned();
        self.failed_link_enrollments.clear();
        self.written_layout.clear();
        let mut from_file = false;
        // A file that's there but broken or unreadable is shown as shipped for
        // now and never written to (nor its clicks) until it's fixed.
        self.layout_file_ok = true;
        let mut chrome = match std::fs::read_to_string(layout_path(name)) {
            Ok(text) => match serde_json::from_str::<Node>(&text) {
                Ok(n) => {
                    self.written_layout = text;
                    from_file = true;
                    self.report_skipped_layout_options(&n);
                    n
                }
                Err(e) => {
                    self.report_layout(&e.to_string());
                    self.layout_file_ok = false;
                    default_layout(name)
                }
            },
            Err(e) => {
                self.layout_file_ok = e.kind() == std::io::ErrorKind::NotFound;
                default_layout(name)
            }
        };
        if from_file {
            self.keep_ids(&mut chrome);
        } else {
            fill_ids(&mut chrome, &mut self.model);
        }
        self.file_chrome = chrome.clone();
        let mut state = read_state(name);
        if self.layout_file_ok {
            // Clicks on fields the file changed since (an edit while the app
            // was closed or another layout showed, an update) give way.
            state.forget_since_saved(&chrome);
        }
        self.picked_theme = state.theme.clone();
        state.apply(&mut chrome);
        *self.chrome_mut() = chrome;
        self.refresh_option_projection();
        self.written_state.clear();
        if self.layout_file_ok {
            self.write_state(&state);
        }
        mods::set_shared("layout".into(), json!(name));
    }

    fn report_skipped_layout_options(&self, layout: &Node) {
        let path = file("layout.error");
        let skipped: Vec<_> = layout.skipped_options().collect();
        if skipped.is_empty() {
            let _ = std::fs::remove_file(path);
        } else {
            let message = format!(
                "layouts/{}.json: {}\n",
                self.layout_name,
                skipped.join("; ")
            );
            tracing::warn!("{}", message.trim_end());
            let _ = std::fs::write(path, message);
        }
    }

    fn report_layout(&self, message: &str) {
        let name = &self.layout_name;
        tracing::warn!("layouts/{name}.json not applied: {message}");
        let _ = std::fs::write(
            file("layout.error"),
            format!("layouts/{name}.json was not applied: {message}\n"),
        );
    }

    /// Shows the layout `name`, or the next one after the current.
    fn switch_layout(&mut self, name: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        let names = layout_names();
        let next = match name {
            Some(n) if mods::valid_name(n) && layout_path(n).exists() => n.to_owned(),
            Some(n) => {
                tracing::warn!("no layout {n:?} in layouts/");
                return;
            }
            None => {
                let i = names
                    .iter()
                    .position(|n| *n == self.layout_name)
                    .map_or(0, |i| i + 1);
                match names.get(i % names.len().max(1)) {
                    Some(n) => n.clone(),
                    None => return,
                }
            }
        };
        self.save();
        self.float_drag = None;
        self.pane_drag = None;
        self.float_anims.clear();
        self.float_reveal.clear();
        self.float_hover.clear();
        let other = next != self.layout_name;
        if other {
            self.close_windows(window, cx);
            self.drop_layout_copies(window, cx);
        }
        self.load_layout(&next);
        // A window can't change its kind while it's open: Herdr reopens as the other kind, and the terminals stay in the core.
        if cfg!(target_os = "macos") && other && self.chrome.dropdown != crate::quick::on() {
            if crate::update::relaunch() {
                self.drain_documents(window, cx);
                cx.quit();
                return;
            }
            let title = if self.chrome.dropdown {
                "The drop-down starts with Herdr"
            } else {
                "Back to a normal window when Herdr restarts"
            };
            let note = json!({ "kind": "toast", "notification": { "title": title, "body": "A window can't change its kind while it's open: quit and reopen Herdr.", "level": "info", "timeout": 8000 } });
            self.open_overlay(mods::new_overlay_id(), note, window, cx);
        }
        #[cfg(target_os = "macos")]
        crate::macos::refresh_menus(cx);
        self.apply_look(window, cx);
        // Whatever the new layout shows takes the keyboard.
        self.focused_pane = None;
        self.agent_focused = None;
        self.sync(window, cx);
        if other {
            self.open_kept_windows(window, cx);
        }
    }

    fn check_layout_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(text) = std::fs::read_to_string(layout_path(&self.layout_name)) else {
            return;
        };
        if text == self.written_layout {
            return;
        }
        self.failed_link_enrollments.clear();
        match serde_json::from_str::<Node>(&text) {
            Ok(mut n) => {
                self.written_layout = text;
                let was_broken = !self.layout_file_ok;
                self.layout_file_ok = true;
                self.keep_ids(&mut n);
                // What the file now sets on purpose wins over a click on it.
                // Coming back from a broken file, the clicks are the saved ones
                // (what showed meanwhile was only the shipped stand-in).
                let state = if was_broken {
                    let mut s = read_state(&self.layout_name);
                    s.forget_since_saved(&n);
                    s
                } else {
                    let mut s = layout_sync::State::between(&self.file_chrome, &self.chrome);
                    s.theme = self.picked_theme.clone();
                    s.forget_edited(&self.file_chrome, &n);
                    s
                };
                self.reset_divider_interaction();
                self.file_chrome = n.clone();
                *self.chrome_mut() = n;
                self.picked_theme = state.theme.clone();
                state.apply(self.chrome_mut());
                self.write_state(&state);
                self.report_skipped_layout_options(&self.chrome);
                self.apply_look(window, cx);
                self.sync(window, cx);
            }
            Err(e) => {
                self.written_layout = text;
                self.layout_file_ok = false;
                self.report_layout(&e.to_string());
            }
        }
    }

    /// Live folders used for unnamed spaces; not restart state.
    fn note_pane_folders(&mut self) {
        let panes: Vec<(String, String)> = self
            .model
            .tabs()
            .flat_map(|c| c.root.terminals())
            .filter_map(|n| Some((n.id.clone(), n.terminal()?.to_owned())))
            .collect();
        self.model
            .pane_folders
            .retain(|p, _| panes.iter().any(|(id, _)| id == p));
        for (pane, addr) in panes {
            if let Some(cwd) = self.cwds.get(&addr) {
                self.model.pane_folders.insert(pane, cwd.clone());
            }
        }
    }

    /// Writes the clicks to the layout's state file and, only when something
    /// else changed (a mod docked, `layout.set`), the layout file.
    fn save(&mut self) {
        // Quitting (also the OS ending the session): programs may end in any
        // order now. Their panes aren't closing; the next start brings them back.
        if QUITTING.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        self.note_pane_folders();
        let mut state = layout_sync::State::between(&self.file_chrome, &self.chrome);
        state.theme = self.picked_theme.clone();
        if self.layout_file_ok {
            self.write_state(&state);
        }
        self.save_layout();
        self.save_view();
    }

    fn save_layout(&mut self) {
        let edited = layout_sync::without_clicks(&self.file_chrome, &self.chrome);
        if edited != self.file_chrome
            && self.layout_file_ok
            && !shipped_layouts().contains(&self.layout_name.as_str())
        {
            let path = layout_path(&self.layout_name);
            // Someone (an agent) changed the file since we read it: theirs
            // wins; the watcher loads it next.
            let on_disk = std::fs::read_to_string(&path).unwrap_or_default();
            if !self.written_layout.is_empty() && on_disk != self.written_layout {
                tracing::info!(
                    "layouts/{}.json changed meanwhile: not overwritten",
                    self.layout_name
                );
            } else {
                let layout = layout_sync::text_of(&edited);
                if write_atomic(&path, &layout) {
                    self.written_layout = layout;
                    self.file_chrome = edited;
                }
            }
        }
    }

    fn save_view(&mut self) {
        let mut view = crate::mirror::View::capture(&self.model);
        if let Some(saved) = &self.initial_view {
            view.preserve_unloaded(saved, |machine| {
                self.documents
                    .get(machine.unwrap_or(""))
                    .is_some_and(|s| s.document.is_some())
            });
        }
        let view = serde_json::to_string_pretty(&view).unwrap_or_default() + "\n";
        if self.documents.values().any(|s| s.document.is_some())
            && view != self.written_view
            && write_atomic(&file("view.json"), &view)
        {
            self.written_view = view;
        }
    }

    /// What installing layouts kept of the person's own, as toasts.
    fn show_layout_notes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for clone in mods::take_sync_notes() {
            let n = json!({ "title": format!("Your edits are in {clone}"), "body": "Herdr's own layouts and mods can't be changed: clone one to make it yours.", "level": "info", "timeout": 12000 });
            self.open_overlay(
                mods::new_overlay_id(),
                json!({ "kind": "toast", "notification": n }),
                window,
                cx,
            );
        }
    }

    /// Writes the clicks, with the file they were made on (so a later change
    /// to the file can win over them).
    fn write_state(&mut self, state: &layout_sync::State) {
        let mut state = state.clone();
        if !state.is_empty() {
            state.file = serde_json::to_value(&self.file_chrome).ok();
        }
        let text = state_text(&state);
        if text == self.written_state {
            return;
        }
        let path = state_path(&self.layout_name);
        let ok = if state.is_empty() {
            std::fs::remove_file(&path).is_ok() || !path.exists()
        } else {
            let _ = std::fs::create_dir_all(file("layouts/.state"));
            write_atomic(&path, &text)
        };
        if ok {
            self.written_state = text;
        }
    }

    /// Gives nodes without an id one and writes it into the file, so clicks
    /// on them (keyed by id) still find them next time.
    fn keep_ids(&mut self, n: &mut Node) {
        let before = n.clone();
        // Never one the tree (or yesterday's generated ids in it) already has.
        let taken: std::collections::HashSet<String> =
            n.walk().iter().map(|x| x.id.clone()).collect();
        let mut i = 0;
        n.fill_ids(&mut || loop {
            i += 1;
            let id = format!("node-{i}");
            if !taken.contains(&id) {
                break id;
            }
        });
        if *n != before {
            let text = layout_sync::text_of(n);
            if write_atomic(&layout_path(&self.layout_name), &text) {
                self.written_layout = text;
            }
        }
    }

    // ---- making the screen match the model ---------------------------------

    /// Visible slots: terminal blocks (id → address) and mod slots (key → instance).
    fn visible(&self) -> (Vec<(String, String)>, Vec<(String, Instance)>) {
        let mut terms = Vec::new();
        let mut mods = Vec::new();
        let visit = |n: &Node,
                     terms: &mut Vec<(String, String)>,
                     mods: &mut Vec<(String, Instance)>| match n.content() {
            Some(Content::Terminal { terminal }) => terms.push((n.id.clone(), terminal.clone())),
            Some(Content::Mod { name, props }) => mods.push((
                n.id.clone(),
                Instance {
                    name: name.clone(),
                    props: props.clone(),
                },
            )),
            _ => {}
        };
        let stacks = |root: &Node, mods: &mut Vec<(String, Instance)>| {
            for n in visible_nodes(root) {
                if let Kind::Stack {
                    header: Some(h), ..
                } = &n.kind
                    && let HeaderContent::Mod { name, props } = &h.content
                {
                    mods.push((
                        format!("{}#header", n.id),
                        Instance {
                            name: name.clone(),
                            props: props.clone(),
                        },
                    ));
                }
            }
        };
        for n in self.shown_chrome().visible_blocks() {
            visit(n, &mut terms, &mut mods);
            // An agent block with an agent outside every tab gets its own view.
            if matches!(n.content(), Some(Content::Agent { .. }))
                && let Some(addr) = self.shown_agent()
                && self.model.pane_of(&addr).is_none()
            {
                terms.push((n.id.clone(), addr));
            }
        }
        stacks(self.shown_chrome(), &mut mods);
        for n in visible_nodes(self.shown_chrome()) {
            for f in n.floating.iter().filter(|f| !f.hidden) {
                match &f.content {
                    Content::Mod { name, props } => mods.push(float_mod(&f.id, name, props)),
                    Content::Terminal { terminal } => {
                        terms.push((floats::slot(&f.id), terminal.clone()))
                    }
                    _ => {}
                }
            }
        }
        if self.shows_tab()
            && let Some(c) = self.model.active_tab()
        {
            let header = self
                .pane_frame()
                .and_then(|f| f.style.header.as_ref())
                .and_then(|h| match &h.content {
                    HeaderContent::Mod { name, props } => Some((name.clone(), props.clone())),
                    HeaderContent::Builtin(_) => None,
                });
            for n in c.shown().visible_blocks() {
                if let Some((name, props)) = &header
                    && n.is_pane()
                {
                    mods.push(pane_header_mod(n, name, props));
                }
                visit(n, &mut terms, &mut mods);
                if let Some(a) = self.swapped.get(&n.id) {
                    terms.push((format!("{}{SWAP}", n.id), a.clone()));
                }
            }
        }
        for o in &self.overlays {
            if let Some(c) = self.copies.get(&o.slot) {
                mods.push((o.slot.clone(), c.inst.clone()));
            }
            if let Some(l) = &o.layout {
                for n in l.visible_blocks() {
                    visit(n, &mut terms, &mut mods);
                }
            }
        }
        (terms, mods)
    }

    /// Mod slots whose copy may stay alive: every one in the layout (hidden
    /// nodes, inactive stack children, hidden floats), every pane mod of every
    /// tab (zoomed or not shown), and the overlays.
    fn owned_mods(&self) -> HashMap<String, Instance> {
        let mut out = HashMap::new();
        let inst = |name: &String, props: &Value| Instance {
            name: name.clone(),
            props: props.clone(),
        };
        for n in self.chrome.walk() {
            if let Some(Content::Mod { name, props }) = n.content() {
                out.insert(n.id.clone(), inst(name, props));
            }
            if let Kind::Stack {
                header: Some(h), ..
            } = &n.kind
                && let HeaderContent::Mod { name, props } = &h.content
            {
                out.insert(format!("{}#header", n.id), inst(name, props));
            }
            for f in &n.floating {
                if let Content::Mod { name, props } = &f.content {
                    let (slot, i) = float_mod(&f.id, name, props);
                    out.insert(slot, i);
                }
            }
        }
        // The layout's pane header, shown or not (`pane_frame` says what's drawn now).
        let header = self
            .chrome
            .walk()
            .into_iter()
            .find_map(|n| match n.content() {
                Some(Content::Context { pane: Some(f), .. }) => f.header.as_ref(),
                _ => None,
            })
            .and_then(|h| match &h.content {
                HeaderContent::Mod { name, props } => Some((name.clone(), props.clone())),
                HeaderContent::Builtin(_) => None,
            });
        for c in self.model.tabs() {
            for n in c.root.walk() {
                if let Some(Content::Mod { name, props }) = n.content() {
                    out.insert(n.id.clone(), inst(name, props));
                }
                if let Some((name, props)) = &header
                    && n.is_pane()
                {
                    let (slot, i) = pane_header_mod(n, name, props);
                    out.insert(slot, i);
                }
            }
        }
        for o in &self.overlays {
            if let Some(c) = self.copies.get(&o.slot) {
                out.insert(o.slot.clone(), c.inst.clone());
            }
            if let Some(l) = &o.layout {
                for n in l.visible_blocks() {
                    if let Some(Content::Mod { name, props }) = n.content() {
                        out.insert(n.id.clone(), inst(name, props));
                    }
                }
            }
        }
        out
    }

    /// Another layout: its mods start fresh. Pane mods (they belong to their
    /// tab) and overlays stay.
    fn drop_layout_copies(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let gone: Vec<_> = self
            .copies
            .keys()
            .filter(|s| {
                self.model.tab_of(s).is_none()
                    && !self.overlays.iter().any(|o| {
                        o.slot == **s || o.layout.as_ref().is_some_and(|l| l.find(s).is_some())
                    })
            })
            .cloned()
            .collect();
        for slot in gone {
            self.remove_copy(&slot, window, cx);
        }
    }

    fn remove_copy(&mut self, slot: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(copy) = self.copies.remove(slot)
            && let (Some(runtime), Some(root)) = (&self.runtime, copy.root)
        {
            runtime
                .close(
                    &root,
                    std::time::Instant::now() + Duration::from_millis(250),
                    window,
                    cx,
                )
                .detach();
        }
    }

    pub(crate) fn close_mods_now(
        &self,
        deadline: std::time::Instant,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(runtime) = &self.runtime else { return };
        mods::final_cleanup(self.core.clone(), deadline, || {
            for root in self.copies.values().filter_map(|copy| copy.root.as_ref()) {
                runtime.close_now(root, deadline, window, cx);
            }
        });
    }

    fn shows_tab(&self) -> bool {
        self.shown_chrome()
            .visible_blocks()
            .iter()
            .any(|n| matches!(n.content(), Some(Content::Context { .. })))
    }

    fn agent_block(&self) -> Option<String> {
        self.shown_chrome()
            .visible_blocks()
            .iter()
            .find(|n| matches!(n.content(), Some(Content::Agent { .. })))
            .map(|n| n.id.clone())
    }

    fn shows_agent(&self) -> bool {
        self.agent_block().is_some()
    }

    /// The mod listing agents chooses navigation order; model order is the fallback.
    fn agent_order(&self) -> Vec<String> {
        let m = &self.model;
        mods::agent_order(
            m.all_addresses()
                .into_iter()
                .filter(|a| m.status(a).is_some())
                .collect(),
        )
    }

    /// The agent an agent block shows: the chosen one while it lives, else the
    /// focused pane if it's an agent, else the first agent.
    fn shown_agent(&self) -> Option<String> {
        let focused = self
            .model
            .focused_pane()
            .and_then(|p| self.model.address_of(&p));
        self.agent
            .clone()
            .filter(|a| self.live.contains_key(a))
            .or_else(|| focused.filter(|a| self.model.status(a).is_some()))
            .or_else(|| self.agent_order().into_iter().next())
    }

    /// The terminal view showing `addr` in an agent block: its pane's, or the block's own.
    fn agent_view(&self, block: &str, addr: &str) -> Option<&Term> {
        self.model
            .pane_of(addr)
            .and_then(|p| self.terms.get(&p))
            .or_else(|| self.terms.get(block).filter(|t| t.address == addr))
    }

    /// What's on screen now, for done-vs-seen.
    fn visible_addresses(&self) -> Vec<String> {
        let (terms, _) = self.visible();
        // A swapped-in terminal is drawn instead of its pane's own.
        let covered: HashSet<&str> = terms
            .iter()
            .filter_map(|(slot, _)| slot.strip_suffix(SWAP))
            .collect();
        let mut out: Vec<String> = terms
            .iter()
            .filter(|(slot, _)| !covered.contains(slot.as_str()))
            .map(|(_, a)| a.clone())
            .collect();
        if self.shows_agent() {
            out.extend(self.shown_agent());
        }
        out
    }

    /// Makes `addr` the shown agent; a pane showing it also becomes the focused pane.
    fn focus_agent(&mut self, addr: &str) {
        if let Some(p) = self.model.pane_of(addr) {
            self.model.focus_pane(&p);
        }
        self.focused_pane = None;
        self.agent = Some(addr.to_owned());
    }

    /// The parent chain's top: the agent a sub-agent belongs to in the agent order.
    fn root_agent(&self, addr: &str) -> String {
        let mut cur = addr.to_owned();
        for _ in 0..32 {
            let parent = self
                .live
                .get(&cur)
                .and_then(|r| r.get("parent"))
                .and_then(Value::as_str);
            match parent {
                Some(p) if self.live.contains_key(p) => cur = p.to_owned(),
                _ => break,
            }
        }
        cur
    }

    fn unseen_link_handlers(&self) -> impl Iterator<Item = &String> {
        let eligible = self.runtime.is_some()
            && self.layout_file_ok
            && !shipped_layouts().contains(&self.layout_name.as_str());
        self.folders
            .iter()
            .filter(move |(id, found)| {
                eligible
                    && !found.link_rules.is_empty()
                    && !self.failed_link_enrollments.contains(*id)
                    && !self.seen.contains(&format!("links:{id}"))
            })
            .map(|(id, _)| id)
    }

    fn enroll_link_handlers(&mut self) {
        let pending: Vec<_> = self.unseen_link_handlers().cloned().collect();
        if pending.is_empty() || QUITTING.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        let added: Vec<_> = pending
            .iter()
            .filter(|id| !self.chrome.link_handlers.contains(id))
            .cloned()
            .collect();
        if !added.is_empty() {
            self.chrome_mut()
                .link_handlers
                .extend(added.iter().cloned());
            self.save_layout();
        }

        // A write can fail or lose to an external edit. Remove any unsaved
        // additions and retry those IDs when the layout changes or reopens.
        let persisted = std::fs::read_to_string(layout_path(&self.layout_name))
            .ok()
            .and_then(|text| serde_json::from_str::<Node>(&text).ok())
            .map(|layout| layout.link_handlers)
            .unwrap_or_default();
        self.chrome
            .link_handlers
            .retain(|id| !added.contains(id) || persisted.contains(id));
        let seen_before = self.seen.len();
        for id in pending {
            if persisted.contains(&id) {
                self.seen.insert(format!("links:{id}"));
            } else {
                self.failed_link_enrollments.insert(id);
            }
        }
        if self.seen.len() != seen_before {
            write_atomic(
                &file("seen.json"),
                &serde_json::to_string(&self.seen).unwrap_or_default(),
            );
        }
    }

    fn refresh_link_handlers(&self) {
        *self.link_handlers.borrow_mut() = self
            .chrome
            .link_handlers
            .iter()
            .filter_map(|id| {
                let rules = &self.folders.get(id)?.link_rules;
                (!rules.is_empty()).then(|| (id.clone(), rules.clone()))
            })
            .collect();
    }

    /// Creates what's visible, drops what isn't, publishes state, saves, focuses.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.enroll_link_handlers();
        if self.option_projection_dirty {
            let look = self.shown_chrome().look.clone();
            self.refresh_option_projection();
            if self.shown_chrome().look != look {
                self.apply_look(window, cx);
            }
        }
        let changed = self.publish_layout_options() | mods::publish_layout(&self.chrome);
        if changed {
            self.refresh_snapshot_mods(cx);
        }
        self.refresh_link_handlers();
        self.model.order_spaces();
        let (model, live) = (&self.model, &self.live);
        self.swapped
            .retain(|p, a| model.address_of(p).is_some() && live.contains_key(a));
        let (mut terms, mods_visible) = self.visible();
        let covered: HashSet<&str> = terms
            .iter()
            .filter_map(|(slot, _)| slot.strip_suffix(SWAP))
            .collect();
        let mut displayed: HashSet<String> = terms
            .iter()
            .filter(|(slot, _)| !covered.contains(slot.as_str()))
            .map(|(slot, _)| slot.clone())
            .collect();
        // Agent blocks reuse their agent's pane view even when its tab isn't shown.
        if self.shows_agent()
            && let Some(addr) = self.shown_agent()
            && let Some(pane) = self.model.pane_of(&addr)
        {
            displayed.insert(pane);
        }
        for (id, t) in &self.terms {
            if !displayed.contains(id) {
                t.view.update(cx, |v, _| v.blur());
            }
        }
        // Every tab's terminals stay attached (only visible ones are drawn): tab
        // switches are instant and kitty images survive, which a repaint can't bring back.
        for c in self.model.tabs() {
            for n in c.root.terminals() {
                if let Some(a) = n.terminal()
                    && !terms.iter().any(|(id, _)| *id == n.id)
                {
                    terms.push((n.id.clone(), a.to_owned()));
                }
            }
        }
        let want_terms: HashSet<String> = terms.iter().map(|(id, _)| id.clone()).collect();
        for (id, address) in terms {
            if self.terms.get(&id).is_some_and(|t| t.address == address) {
                continue;
            }
            let rec = self.live.get(&address);
            let dim = |k: &str, d: u64| {
                rec.and_then(|r| r.get(k))
                    .and_then(Value::as_u64)
                    .unwrap_or(d) as u16
            };
            let size_hint = (dim("cols", 120), dim("rows", 40));
            let view = cx
                .new(|cx| TerminalView::attach(self.core.clone(), address.clone(), size_hint, cx));
            self.tell_term(&view, &address, cx);
            mods::track_pane_view(id.clone(), &view);
            let (block, addr) = (id.clone(), address.clone());
            let sub = cx.subscribe_in(
                &view,
                window,
                move |this, _, ev: &TerminalEvent, window, cx| match ev {
                    TerminalEvent::Peek(address) => this.peek_terminal(address, window, cx),
                    TerminalEvent::Link(click) => {
                        this.handle_link(&block, &addr, click, window, cx)
                    }
                    TerminalEvent::TitleChanged => this.publish(cx),
                    TerminalEvent::ScrollChanged => {
                        mods::panes_scrolled();
                        this.refresh_snapshot_mods(cx);
                    }
                    TerminalEvent::SelectionChanged => this.publish_selection(&addr, window, cx),
                    TerminalEvent::Ended => this.terminal_ended(&block, window, cx),
                    TerminalEvent::ContextMenu(at) => this.open_menu(
                        "pane",
                        json!({ "pane": block.trim_end_matches(SWAP), "terminal": addr }),
                        Some(*at),
                        window,
                        cx,
                    ),
                    TerminalEvent::Notice { title, body } => {
                        this.error_notice(title, body, window, cx)
                    }
                },
            );
            let focus = view.read(cx).focus_handle().clone();
            if let Some(previous) = self.terms.insert(
                id,
                Term {
                    view,
                    address,
                    focus,
                    _sub: sub,
                },
            ) {
                self.publish_selection(&previous.address, window, cx);
            }
        }
        let gone: Vec<String> = self
            .terms
            .keys()
            .filter(|id| !want_terms.contains(*id))
            .cloned()
            .collect();
        for id in gone {
            if let Some(t) = self.terms.remove(&id) {
                mods::untrack_pane_view(&id);
                t.view.read(cx).detach();
                self.publish_selection(&t.address, window, cx);
            }
        }

        // A mod copy lives while its slot is in the layout, hidden or not (an
        // inactive stack child, a hidden column, a pane in another tab), so it
        // keeps its place; only shown slots start a copy. Gone or changed: dropped.
        let owned = self.owned_mods();
        let gone: Vec<_> = self
            .copies
            .iter()
            .filter(|(slot, copy)| owned.get(*slot).is_none_or(|inst| *inst != copy.inst))
            .map(|(slot, _)| slot.clone())
            .collect();
        for slot in gone {
            self.remove_copy(&slot, window, cx);
        }
        let want: HashMap<String, Instance> = mods_visible.into_iter().collect();
        for (slot, inst) in want {
            if !self.copies.contains_key(&slot) {
                let copy = self.load(inst, window, cx);
                if slot.starts_with("float:")
                    && let Some(root) = &copy.root
                {
                    root.update(cx, |r, cx| r.set_fit_content(true, cx));
                }
                self.copies.insert(slot, copy);
            }
        }
        self.publish_shown_copies();

        // Keyboard to the focused pane when it changes (never steal it from an open dialog).
        let model_pane = self.model.focused_pane();
        let block = terminal_block(self.shown_chrome(), self.focused_pane.as_deref());
        let focused = if block.is_some() && model_pane == self.synced_model_pane {
            self.focused_pane.clone()
        } else {
            model_pane.clone()
        };
        let pane_changed = focused != self.focused_pane;
        // A pane focused some other way, or the block leaving, ends it.
        if (pane_changed && self.focused_block != focused)
            || self
                .focused_block
                .as_ref()
                .is_some_and(|b| !self.mod_block_shown(b))
        {
            self.focused_block = None;
        }
        // Mod blocks too, so `pane.go` goes back to a mod it came from.
        self.pane_history.retain(|id| {
            self.copies.contains_key(id)
                || self
                    .model
                    .spaces
                    .iter()
                    .any(|s| s.tabs.iter().any(|t| t.root.find(id).is_some()))
        });
        if let Some(id) = self.focused_block.as_ref().or(model_pane.as_ref()) {
            remember_pane(&mut self.pane_history, id);
        }
        self.synced_model_pane = model_pane;
        self.focused_pane = focused.clone();
        let no_dialog = !self.overlays.iter().any(|o| o.kind.modal_keys());
        // The tab shown again (`layout.select` back from another stack child): its
        // focused pane gets the keyboard, which went to the window while it was hidden.
        let tab_shown = self.shows_tab();
        let revealed = tab_shown && !self.tab_shown;
        self.tab_shown = tab_shown;
        if terminal_block(self.shown_chrome(), focused.as_deref()).is_some() {
            if pane_changed
                && no_dialog
                && let Some(f) = focused.as_deref().and_then(|p| self.pane_focus(p, cx))
            {
                f.focus(window, cx);
            }
        } else if let Some(block) = self.agent_block() {
            let shown = self.shown_agent();
            if shown != self.agent_focused || pane_changed {
                self.agent_focused = shown.clone();
                if no_dialog && let Some(t) = shown.and_then(|a| self.agent_view(&block, &a)) {
                    t.focus.focus(window, cx);
                }
            }
        } else if pane_changed {
            // Outside an agent view, the agent shown later follows the focused pane.
            self.agent = None;
            // A mod pane takes the keyboard on a click; until then the window holds
            // it, so another tab's terminal can't keep it (and pull its tab back).
            if no_dialog {
                focused
                    .and_then(|p| self.pane_focus(&p, cx))
                    .unwrap_or_else(|| self.focus.clone())
                    .focus(window, cx);
            }
        } else if revealed {
            self.refocus_pane(window, cx);
        }
        if self.window_active {
            let visible = self.visible_addresses();
            self.model.mark_seen(&visible);
        }
        self.share_seen(cx);
        self.publish_model(cx);
        self.save();
        cx.notify();
    }

    /// Shares what the person looks at as `herdr.seen` (docs/labels.md): an
    /// agent on screen in the active window, once per turn while it stays
    /// there, so a phone marking it unread isn't undone by a screen nobody
    /// watches. Only ever raises it. True when a status changed.
    fn share_seen(&mut self, cx: &mut Context<Self>) -> bool {
        let looking: HashSet<String> = if self.window_active {
            self.visible_addresses().into_iter().collect()
        } else {
            HashSet::new()
        };
        self.looked.retain(|a, _| looking.contains(a));
        let mut changed = false;
        for addr in looking {
            let Some(a) = self.model.agents.get(&addr) else {
                continue;
            };
            let turn = a.turn;
            if a.word.is_none()
                || !self.live.contains_key(&addr)
                || self.looked.get(&addr) == Some(&turn)
            {
                continue;
            }
            self.looked.insert(addr.clone(), turn);
            if a.seen_turn.is_some_and(|s| s >= turn) {
                continue;
            }
            // Shown as seen now, not after the core's round trip.
            changed |= self.model.set_turn(&addr, turn, Some(turn));
            self.written_seen.insert(addr.clone(), turn);
            let core = self.core.clone();
            cx.spawn(async move |this, cx| {
                let params =
                    json!({ "terminal": addr, "labels": { "herdr.seen": turn.to_string() } });
                let Err(e) = cx
                    .background_executor()
                    .spawn(async move { core.call("terminal.label", params) })
                    .await
                else {
                    return;
                };
                tracing::warn!("seen label for {addr}: {e:#}");
                let _ = this.update(cx, |this, _| {
                    if this.written_seen.get(&addr) == Some(&turn) {
                        this.written_seen.remove(&addr);
                        this.looked.remove(&addr);
                    }
                });
            })
            .detach();
        }
        changed
    }

    /// The keyboard never ends up nowhere. When what had it leaves the screen (a
    /// mod hidden but kept alive, a closed pane, a hidden mod focusing itself on a
    /// reload), it goes to the top dialog, else the shown agent or focused pane,
    /// else the window, where the app's keys work.
    fn restore_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dialog = self
            .overlays
            .iter()
            .rev()
            .find(|o| o.kind.modal_keys())
            .map(|o| o.focus.clone());
        // A dialog whose mod already focused something inside it (its input) keeps that:
        // handing the keyboard to the frame would leave typing with nowhere to go.
        if dialog
            .as_ref()
            .is_some_and(|d| d.contains_focused(window, cx))
        {
            return;
        }
        // An explicit handoff ends the mod block's turn with the keyboard.
        if dialog.is_none() && window.focus_was_yielded() {
            self.focused_block = None;
        }
        // A mod block holding the keyboard gets it back (a popup over it closed).
        if dialog.is_none()
            && self
                .focused_block
                .as_ref()
                .is_some_and(|b| self.mod_block_shown(b))
        {
            self.focus.focus(window, cx);
            return self.hand_keyboard();
        }
        let shown = if terminal_block(self.shown_chrome(), self.focused_pane.as_deref()).is_some() {
            self.focused_pane
                .as_deref()
                .and_then(|p| self.pane_focus(p, cx))
        } else if let Some(block) = self.agent_block() {
            self.shown_agent()
                .and_then(|a| self.agent_view(&block, &a))
                .map(|t| t.focus.clone())
        } else if self.shows_tab() {
            self.model
                .focused_pane()
                .and_then(|p| self.pane_focus(&p, cx))
        } else {
            None
        };
        dialog
            .or(shown)
            .unwrap_or_else(|| self.focus.clone())
            .focus(window, cx);
    }

    /// The terminal view a pane shows: the swapped-in one, else its own.
    fn pane_term(&self, pane: &str) -> Option<&Term> {
        self.swapped
            .get(pane)
            .and_then(|_| self.terms.get(&format!("{pane}{SWAP}")))
            .or_else(|| self.terms.get(pane))
    }

    /// Key path for `terminal.copy`. Copies and clears when there is a selection.
    /// Returns whether it copied. False means the key should reach the program.
    fn copy_key(&mut self, window: &Window, cx: &mut Context<Self>) -> bool {
        let Some(t) = self.focused_terminal(window, cx) else {
            return true;
        };
        t.view.update(cx, |v, cx| {
            if !v.copy(cx) {
                return false;
            }
            v.clear_selection(cx);
            true
        })
    }

    /// Peeks, floats and swapped-in views own keyboard focus without changing the model pane.
    fn focused_terminal(&self, window: &Window, cx: &App) -> Option<&Term> {
        self.terms
            .values()
            .find(|t| t.view.read(cx).owns_keyboard_focus(window, cx))
            .or_else(|| self.focused_pane.as_deref().and_then(|p| self.pane_term(p)))
            .or_else(|| self.model.focused_pane().and_then(|p| self.pane_term(&p)))
    }

    fn shown_terminal_view(
        &self,
        address: &str,
        window: &Window,
        cx: &App,
    ) -> Result<Entity<TerminalView>, String> {
        if !self.live.contains_key(address) {
            return Err(format!("no running terminal {address:?}"));
        }

        let own_pane = self.model.pane_of(address);
        // The view the person sees wins over a hidden one, such as a peek over its own tab's pane.
        let best = self
            .terms
            .iter()
            .filter(|(_, t)| t.address == address)
            .max_by_key(|(pane, t)| {
                let view = t.view.read(cx);
                (
                    view.owns_keyboard_focus(window, cx),
                    view.on_screen_this_frame(),
                    own_pane.as_deref() == Some(pane.as_str()),
                )
            });
        best.map(|(_, t)| t.view.clone()).ok_or_else(|| {
            format!(
                "terminal {address:?} is running but not shown in this window, so it has no view"
            )
        })
    }

    fn publish_selection(&self, address: &str, window: &Window, cx: &mut Context<Self>) {
        let selection = self
            .shown_terminal_view(address, window, cx)
            .ok()
            .and_then(|view| view.read(cx).selection());
        let changed = mods::publish_selection(address, json!(selection));
        self.publish_focused_selection(window, cx);
        if changed {
            self.refresh_snapshot_mods(cx);
        }
    }

    fn publish_focused_selection(&self, window: &Window, cx: &mut Context<Self>) {
        let selection = self
            .focused_terminal(window, cx)
            .and_then(|t| t.view.read(cx).selection());
        if mods::publish_focused_selection(json!(selection)) {
            self.refresh_snapshot_mods(cx);
        }
    }

    fn scroll_terminal(
        &self,
        args: &Value,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let target = scroll_target(args)?;

        let view = match Self::owned(args, "terminal") {
            Some(address) => self.shown_terminal_view(&address, window, cx)?,
            None => self
                .focused_terminal(window, cx)
                .map(|t| t.view.clone())
                .ok_or("no focused terminal to scroll")?,
        };

        view.update(cx, |view, cx| view.scroll_history(target, cx));
        Ok(())
    }

    /// Gives the focused pane the keyboard, unless something other than the
    /// window holds it: a dialog, a mod block, an input.
    fn refocus_pane(&self, window: &mut Window, cx: &mut App) {
        let dialog = self.overlays.iter().any(|o| o.kind.modal_keys());
        let window_holds_keys = window.focused(cx).is_none() || self.focus.is_focused(window);
        if dialog || self.focused_block.is_some() || !window_holds_keys {
            return;
        }
        if let Some(f) = self
            .focused_pane
            .as_ref()
            .and_then(|p| self.pane_focus(p, cx))
        {
            f.focus(window, cx);
        }
    }

    fn pane_focus(&self, pane: &str, cx: &App) -> Option<FocusHandle> {
        self.pane_term(pane)
            .map(|t| t.view.read(cx).focus_target(cx))
    }

    fn view_mod(&self, name: &str) -> Option<&Found> {
        self.folders.get(name).filter(|folder| folder.has_view)
    }

    fn load(&self, inst: Instance, window: &mut Window, cx: &mut Context<Self>) -> Copy {
        let mut copy = Copy {
            inst,
            id: 0,
            root: None,
            _watch: None,
            error: None,
        };
        let (Some(runtime), Some(folder)) = (&self.runtime, self.view_mod(&copy.inst.name)) else {
            copy.error = Some(format!(
                "no mod folder ~/.config/herdr-app/mods/{}",
                copy.inst.name
            ));
            return copy;
        };
        copy.id = mods::prepare_load(&copy.inst);
        self.mod_stamps
            .borrow_mut()
            .entry(copy.inst.name.clone())
            .or_insert_with(|| crate::files::mod_stamp(&folder.dir));
        match runtime.try_load(&folder.dir, window, cx) {
            Ok(root) => {
                if self.file_events.is_none() {
                    copy._watch = runtime
                        .watch(&root, window, cx)
                        .map_err(|e| tracing::warn!("{}: no hot reload: {e:#}", copy.inst.name))
                        .ok();
                }
                copy.root = Some(root);
            }
            Err(e) => {
                tracing::warn!("mod {} failed to load: {e:#}", copy.inst.name);
                copy.error = Some(format!("{e:#}"));
                if !self.restarting_mods
                    && (out_of_memory(&e) || runtime.memory_share() >= RESTART_MODS_AT)
                {
                    // Finish mounting before retrying all copies. Other failures on
                    // this VM must not restart the replacement again.
                    let failed = Rc::downgrade(runtime);
                    let name = copy.inst.name.clone();
                    cx.defer_in(window, move |this, window, cx| {
                        if failed.upgrade().is_some_and(|failed| {
                            this.runtime
                                .as_ref()
                                .is_some_and(|current| Rc::ptr_eq(&failed, current))
                        }) {
                            this.recover_mods(&BTreeSet::from([name]), window, cx);
                        }
                    });
                }
            }
        }
        copy
    }

    fn refresh_mods(&self, cx: &mut Context<Self>) {
        self.refresh_mods_matching(|_| true, None, cx);
    }

    fn refresh_snapshot_mods(&self, cx: &mut Context<Self>) {
        self.refresh_mods_matching(mods::snapshot_changed, None, cx);
    }

    fn refresh_mods_matching(
        &self,
        changed: impl Fn(u64) -> bool,
        mut window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        if let Some(runtime) = &self.runtime {
            for c in self.copies.values() {
                if let Some(root) = &c.root
                    && changed(c.id)
                {
                    let _ = runtime.refresh(root, cx);
                    if let Some(window) = window.as_deref_mut() {
                        let view = root.read(cx).content().entity_id();
                        window.refresh_view_in_prepaint(view);
                        // A mod earlier in the frame may already have used the prior value.
                        cx.defer(move |cx| cx.notify(view));
                    }
                }
            }
        }
    }

    /// How a terminal shows (`program` for mods): its agent, else what it runs.
    fn program(&self, addr: &str) -> Value {
        let rec = self.live.get(addr).and_then(Value::as_object);
        program_of(
            rec.and_then(|r| r.get("report")).unwrap_or(&Value::Null),
            rec.and_then(running_argv),
        )
    }

    fn publish_layout_options(&self) -> bool {
        let values = self
            .chrome
            .resolve_options(&self.person.layouts[&self.layout_name]);
        let unavailable = self
            .option_projection
            .as_ref()
            .map_or_else(|| json!({}), |p| p.unavailable.clone());
        mods::publish_layout_options(values) | mods::publish_unavailable_layout_options(unavailable)
    }

    /// Tells mods what changed (they re-render only if something did).
    fn publish(&mut self, cx: &mut Context<Self>) {
        if mods::publish_layout(&self.chrome) {
            self.refresh_snapshot_mods(cx);
        }
        self.publish_model(cx);
    }

    fn publish_model(&mut self, cx: &mut Context<Self>) {
        self.sync_terminal_padding(cx);
        let m = &self.model;
        let home = home();
        let spaces: Vec<Value> = m
            .spaces
            .iter()
            .enumerate()
            .map(|(i, p)| {
                // The branch of the terminal the space shows first.
                let first = p
                    .active_tab()
                    .and_then(|c| c.focused_pane())
                    .and_then(|pane| m.address_of(&pane));
                let branch = first
                    .and_then(|a| m.folder_info.get(&a))
                    .and_then(|f| f.branch.clone());
                model::space_json(m, p, i, branch.as_deref(), &home)
            })
            .collect();
        // A window's terminal with the keyboard first, then a layout terminal block.
        let block = overlay_terminal_block(&self.overlays, self.window_terminal.as_deref())
            .or_else(|| terminal_block(self.shown_chrome(), self.focused_pane.as_deref()));
        let focused_pane = if block.is_some() {
            None
        } else {
            m.focused_pane()
        };
        let mut agents = Vec::new();
        let mut panes = Vec::new();
        for pr in &m.spaces {
            for (ci, ctx) in pr.tabs.iter().enumerate() {
                for p in ctx.root.panes() {
                    let focused = m.active.as_deref() == Some(pr.id.as_str())
                        && focused_pane.as_deref() == Some(p.id.as_str());
                    let zoomed = ctx.zoomed.as_deref() == Some(p.id.as_str());
                    // A mod pane: what it shows, no terminal.
                    if let Some(Content::Mod { name, .. }) = p.content() {
                        panes.push(json!({ "pane": p.id, "terminal": null, "mod": name, "tab": ctx.id, "title": name, "name": p.title, "focused": focused, "zoomed": zoomed, "movable": self.pane_movable(&p.id) }));
                        continue;
                    }
                    let Some(addr) = p.terminal() else { continue };
                    let a = m.agents.get(addr);
                    let title = self
                        .terms
                        .get(&p.id)
                        .map(|t| t.view.read(cx).title.clone())
                        .or_else(|| {
                            self.live
                                .get(addr)
                                .and_then(|r| r.get("title"))
                                .and_then(Value::as_str)
                                .map(str::to_owned)
                        });
                    panes.push(json!({
                        "pane": p.id, "terminal": addr, "tab": ctx.id, "title": title.clone().unwrap_or_default(), "name": p.title,
                        "cwd": self.cwds.get(addr), "branch": m.folder_info.get(addr).and_then(|f| f.branch.clone()),
                        "status": m.status(addr), "app": a.and_then(|a| a.app.clone()), "program": self.program(addr),
                        "focused": focused, "zoomed": zoomed, "movable": self.pane_movable(&p.id),
                    }));
                    let Some(status) = m.status(addr) else {
                        continue;
                    };
                    agents.push(json!({
                        "address": addr, "pane": p.id, "space": pr.id, "space_name": m.space_name(pr, &home),
                        "tab": ctx.id, "tab_index": ci + 1, "tab_name": Model::tab_name(pr, ctx), "pane_name": p.title,
                        "status": status, "app": a.and_then(|a| a.app.clone()), "program": self.program(addr), "title": title.unwrap_or_default(),
                        "seq": a.map(|a| a.seq).unwrap_or(0),
                        "since": self.live.get(addr).and_then(crate::hc::agent_since),
                        "pinned": self.live.get(addr).and_then(|r| r.pointer("/labels/herdr.pinned")).and_then(Value::as_str).is_some_and(|v| !v.is_empty()),
                        "focused": m.active.as_deref() == Some(pr.id.as_str()) && focused_pane.as_deref() == Some(p.id.as_str()),
                    }));
                }
            }
        }
        let focused = m.active_space().and_then(|p| {
            let ctx = p.active_tab()?;
            if let Some(block) = block {
                let address = block.terminal()?;
                return Some(json!({ "space": p.id, "tab": ctx.id, "pane": null, "terminal": address,
                    "shown": null, "agent": self.shown_agent(), "cwd": self.cwds.get(address) }));
            }
            let pane = ctx.focused_pane()?;
            let cwd = (if self.shows_agent() { self.shown_agent() } else { m.address_of(&pane) }).and_then(|a| self.cwds.get(&a).cloned());
            Some(json!({ "space": p.id, "tab": ctx.id, "terminal": m.address_of(&pane), "shown": self.swapped.get(&pane),
                "pane": pane, "agent": self.shown_agent(), "cwd": cwd }))
        });
        let machines = self
            .documents
            .iter()
            .map(|(name, slot)| {
                json!({
                    "name": (!name.is_empty()).then_some(name), "layout": slot.layout(),
                })
            })
            .collect();
        let mut changed = mods::publish_machines(Value::Array(machines));
        changed |= mods::publish_spaces(Value::Array(spaces));
        changed |= mods::publish_agents(Value::Array(agents));
        changed |= mods::publish_panes(Value::Array(panes));
        changed |= mods::publish_focused(focused.unwrap_or(Value::Null));
        changed |= mods::publish_floats(self.float_placements());
        if changed {
            self.refresh_snapshot_mods(cx);
        }
        self.write_where(cx);
    }

    /// Tells the core where each terminal lives, in words: the `where` label,
    /// `<space> / <tab>`, which hc shows in its picker and `ls`.
    /// Sub-agents get their parent's. The ids (`herdr.space`,
    /// `herdr.tab`) are what the app groups by; only this follows renames
    /// and moves. Written only when it changes.
    fn write_where(&mut self, cx: &mut Context<Self>) {
        let m = &self.model;
        let home = home();
        let mut want: HashMap<String, String> = HashMap::new();
        for p in &m.spaces {
            let name = m.space_name(p, &home);
            for c in &p.tabs {
                for a in model::addresses(&c.root) {
                    want.insert(a, format!("{name} / {}", Model::tab_name(p, c)));
                }
            }
        }
        for addr in self.live.keys() {
            if want.contains_key(addr) {
                continue;
            }
            let mut cur = addr.clone();
            for _ in 0..32 {
                let Some(p) = self
                    .live
                    .get(&cur)
                    .and_then(|r| r.get("parent"))
                    .and_then(Value::as_str)
                else {
                    break;
                };
                if let Some(place) = want.get(p).cloned() {
                    want.insert(addr.clone(), place);
                    break;
                }
                cur = p.to_owned();
            }
        }
        self.written_where.retain(|a, _| self.live.contains_key(a));
        for (addr, place) in want {
            if self.written_where.get(&addr) == Some(&place) || !self.live.contains_key(&addr) {
                continue;
            }
            // Off the UI thread (a terminal on a slow machine answers late); a
            // failed write is forgotten so the next publish tries again.
            self.written_where.insert(addr.clone(), place.clone());
            let core = self.core.clone();
            cx.spawn(async move |this, cx| {
                let params = json!({ "terminal": addr, "labels": { "where": place } });
                let Err(e) = cx
                    .background_executor()
                    .spawn(async move { core.call("terminal.label", params) })
                    .await
                else {
                    return;
                };
                tracing::warn!("where label for {addr}: {e:#}");
                let _ = this.update(cx, |this, _| {
                    if this.written_where.get(&addr) == Some(&place) {
                        this.written_where.remove(&addr);
                    }
                });
            })
            .detach();
        }
    }

    fn flush_documents(&mut self, refresh: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.draining || !self.documents_watching {
            return;
        }
        let generation = self.core_generation;
        for (machine, slot) in &mut self.documents {
            slot.dirty |= refresh;
            if !slot.ready() {
                continue;
            }
            let doc = crate::mirror::Document::capture(
                &self.model,
                (!machine.is_empty()).then_some(machine.as_str()),
            );
            let write =
                (self.drag.is_none() && slot.available && slot.document.as_ref() != Some(&doc))
                    .then_some(doc);
            if write.is_none() && slot.available && !slot.dirty {
                continue;
            }
            let (tx, rx) = std::sync::mpsc::channel();
            slot.pending = Some(rx);
            slot.dirty = false;
            let work = crate::mirror_sync::Work {
                machine: machine.clone(),
                version: slot.version,
                write,
            };
            let core = self.core.clone();
            // Quit can block the foreground before the continuation gets a turn.
            let job = cx.background_executor().spawn(async move {
                let (machine, outcome) = crate::mirror_sync::round(&core, work);
                let _ = tx.send(outcome);
                machine
            });
            cx.spawn_in(window, async move |this, cx| {
                let machine = job.await;
                let _ = this.update_in(cx, |this, window, cx| {
                    if generation != this.core_generation || this.draining {
                        return;
                    }
                    let result = this
                        .documents
                        .get_mut(&machine)
                        .and_then(|s| s.pending.take())
                        .and_then(|rx| rx.try_recv().ok());
                    if let Some(result) = result
                        && this.documents_updated(None, vec![(machine, result)], window, cx)
                    {
                        this.sync(window, cx);
                    }
                });
            })
            .detach();
        }
    }

    fn layout_notice(
        &mut self,
        title: &str,
        body: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let spec =
            json!({"kind":"toast", "notification":{"title":title,"body":body,"level":"info"}});
        self.open_overlay(mods::new_overlay_id(), spec, window, cx);
    }

    /// Finish the accepted edit and any newer projection before the window goes.
    pub fn drain_documents(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.draining {
            return;
        }
        self.save();
        self.draining = true;
        QUITTING.store(true, std::sync::atomic::Ordering::SeqCst);
        while let Some(address) = self.pending_terminals.keys().next().cloned() {
            let pending = self.pending_terminals.remove(&address).unwrap();
            let timeout = Duration::from_secs(if address.contains('/') { 2 } else { 10 });
            let result = pending.reply.recv_timeout(timeout).unwrap_or_else(|e| {
                Err(format!("terminal change did not finish before quit: {e}"))
            });
            self.apply_terminal_change(address, pending.change, result, window, cx);
        }
        let machines = self.documents.keys().cloned().collect::<Vec<_>>();
        for machine in machines {
            let timeout = Duration::from_secs(if machine.is_empty() { 10 } else { 2 });
            let deadline = Instant::now() + timeout;
            let pending = self
                .documents
                .get_mut(&machine)
                .and_then(|s| s.pending.take());
            if let Some(pending) = pending {
                match pending.recv_timeout(timeout) {
                    Ok(result) => {
                        self.documents_updated(None, vec![(machine.clone(), result)], window, cx);
                    }
                    Err(e) => {
                        tracing::error!(
                            "layout on {machine:?} could not finish saving before quit: {e}"
                        );
                        continue;
                    }
                }
            }
            let slot = &self.documents[&machine];
            let doc = crate::mirror::Document::capture(
                &self.model,
                (!machine.is_empty()).then_some(machine.as_str()),
            );
            if slot.document.as_ref() == Some(&doc) {
                continue;
            }
            if !slot.available {
                tracing::error!(
                    "layout on {machine:?} could not save before quit: {}",
                    slot.error.as_deref().unwrap_or("machine unavailable")
                );
                continue;
            }
            let work = crate::mirror_sync::Work {
                machine: machine.clone(),
                version: slot.version,
                write: Some(doc),
            };
            let result = crate::mirror_sync::round_timeout(
                &self.core,
                work,
                deadline.saturating_duration_since(Instant::now()),
            );
            self.documents_updated(None, vec![result], window, cx);
        }
        self.save_view();
    }

    fn documents_updated(
        &mut self,
        machines: Option<Value>,
        results: Vec<(String, crate::mirror_sync::Outcome)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        use crate::mirror_sync::Outcome;
        let mut changed = false;
        // The listing every 500 ms brings the machines alone: redraw only when
        // one's state moved, or the whole window draws twice a second for nothing.
        let shown = |d: &std::collections::BTreeMap<String, crate::mirror_sync::Slot>| {
            d.iter()
                .map(|(m, s)| {
                    (
                        m.clone(),
                        s.connected,
                        s.available,
                        s.blocked,
                        s.error.clone(),
                        s.layout(),
                    )
                })
                .collect::<Vec<_>>()
        };
        let (listing, was) = (results.is_empty(), shown(&self.documents));
        for (machine, result) in results {
            let Some(slot) = self.documents.get_mut(&machine) else {
                continue;
            };
            let first = slot.document.is_none();
            slot.read_attempted = true;
            let (document, version, replace, conflict) = match result {
                Outcome::Read(d, v) => {
                    let replace = !slot.available || slot.version != v || slot.document.is_none();
                    let projection = crate::mirror::Document::capture(
                        &self.model,
                        (!machine.is_empty()).then_some(machine.as_str()),
                    );
                    let unsent = slot.document.as_ref().is_some_and(|old| old != &projection);
                    let conflict = replace && unsent && projection != d;
                    (d, v, replace, conflict)
                }
                Outcome::Written(d, v) => (d, v, false, false),
                Outcome::Conflict(d, v) => {
                    let projection = crate::mirror::Document::capture(
                        &self.model,
                        (!machine.is_empty()).then_some(machine.as_str()),
                    );
                    let conflict = projection != d;
                    (d, v, true, conflict)
                }
                error @ (Outcome::Unavailable(_)
                | Outcome::Undecodable(_)
                | Outcome::Blocked(_)) => {
                    let blocked = !matches!(&error, Outcome::Unavailable(_));
                    let error = match error {
                        Outcome::Unavailable(e) | Outcome::Undecodable(e) | Outcome::Blocked(e) => {
                            e
                        }
                        _ => unreachable!(),
                    };
                    let notify =
                        slot.connected && blocked && slot.notified_error.as_ref() != Some(&error);
                    slot.available = false;
                    slot.blocked = blocked;
                    if slot.connected || slot.error.is_none() {
                        slot.error = Some(error.clone());
                    }
                    if notify {
                        tracing::warn!("layout on {machine:?} unavailable: {error}");
                        slot.notified_error = Some(error.clone());
                        self.layout_notice(
                            "Layout unavailable",
                            &format!(
                                "{}: {error}",
                                if machine.is_empty() {
                                    "This machine"
                                } else {
                                    &machine
                                }
                            ),
                            window,
                            cx,
                        );
                    }
                    continue;
                }
            };
            slot.version = version;
            slot.available = slot.connected;
            slot.blocked = false;
            if slot.connected {
                slot.error = None;
                slot.notified_error = None;
            }
            slot.document = Some(document.clone());
            if replace {
                let on = (!machine.is_empty()).then_some(machine.as_str());
                document.replace(&mut self.model, on);
                if first && let Some(view) = &self.initial_view {
                    view.apply_machine(&mut self.model, on);
                }
                changed = true;
            }
            if conflict {
                self.layout_notice(
                    "Layout changed elsewhere",
                    "The other screen's layout is shown.",
                    window,
                    cx,
                );
            }
        }
        if let Some(machines) = machines {
            // Temporary machines are agents' short-lived sandboxes: the app leaves them out.
            let kept = || {
                machines["machines"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|m| m["temporary"] != true)
            };
            let states = kept()
                .filter_map(|m| Some((m["name"].as_str()?, m["state"].as_str()?)))
                .collect::<HashMap<_, _>>();
            for machine in kept() {
                let Some(name) = machine["name"].as_str() else {
                    continue;
                };
                let state = machine["state"].as_str().unwrap_or("unavailable");
                let reason = (state != "connected").then(|| {
                    machine["why"]
                        .as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| match state {
                            "needs_update" => {
                                format!("{name} needs a core update; run hc machine update {name}")
                            }
                            "needs_login" => {
                                format!("{name} needs login; run hc machine login {name}")
                            }
                            _ => format!("{name} is {state}"),
                        })
                });
                let slot = self.documents.entry(name.to_owned()).or_default();
                slot.connection(state == "connected", machine["since_ms"].as_u64(), reason);
                slot.legacy_child_lifetime = crate::hc::legacy_child_lifetime(&machine["version"]);
            }
            if self.model.spaces.iter().any(|s| {
                s.machine
                    .as_deref()
                    .is_some_and(|m| !states.contains_key(m))
            }) {
                let mut view = crate::mirror::View::capture(&self.model);
                if let Some(saved) = &self.initial_view {
                    view.preserve_unloaded(saved, |m| {
                        self.documents
                            .get(m.unwrap_or(""))
                            .is_some_and(|s| s.document.is_some())
                    });
                }
                self.initial_view = Some(view);
            }
            self.documents
                .retain(|m, _| m.is_empty() || states.contains_key(m.as_str()));
            let before = self.model.spaces.len();
            self.model
                .spaces
                .retain(|s| s.machine.as_deref().is_none_or(|m| states.contains_key(m)));
            changed |= before != self.model.spaces.len();
        }
        if !listing || changed || shown(&self.documents) != was {
            self.publish(cx);
            cx.notify();
        }
        changed
    }

    // ---- core facts --------------------------------------------------------

    fn handle_link(
        &mut self,
        block: &str,
        address: &str,
        click: &crate::links::Click,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pane = block.strip_suffix(SWAP).unwrap_or(block);
        let tab = self.model.tab_of(pane);
        let space = self
            .model
            .space_of(pane)
            .or_else(|| self.model.active_space());
        let source = json!({
            "terminal": address,
            "machine": address.split_once('/').map(|(machine, _)| machine),
            "cwd": self.cwds.get(address),
            "pane": tab.map(|_| pane),
            "tab": tab.or_else(|| self.model.active_tab()).map(|t| &t.id),
            "space": space.map(|s| &s.id),
        });
        let handlers: Vec<_> = click
            .handlers
            .iter()
            .map(|(id, link)| {
                (
                    id.clone(),
                    (self.folders.get(id).map(|f| f.dir.clone()), link.clone()),
                )
            })
            .collect();
        let native = click.native.clone();
        let id = mods::new_overlay_id();
        let task_id = id.clone();
        let task = cx.spawn_in(window, async move |this, cx| {
            let result = crate::links::dispatch(handlers, |name, (dir, link)| {
                let call = this.update_in(cx, |this, window, cx| {
                    this.link_errors.remove(name);
                    let dir = dir.ok_or_else(|| anyhow::anyhow!("no mod folder {name:?}"))?;
                    let payload = json!({ "link": link, "source": source });
                    Ok::<_, anyhow::Error>(mods::handle_link(name, &dir, &payload, window, cx))
                });
                async move {
                    let call = call
                        .map_err(|e| e.to_string())?
                        .map_err(|e| format!("{e:#}"))?;
                    call.await.map_err(|e| format!("{e:#}"))
                }
            })
            .await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Some(task) = this.link_tasks.remove(&task_id) {
                    task.detach();
                }
                match result {
                    Ok(false) => {
                        if let Some(target) = native {
                            crate::links::open(&target);
                        }
                    }
                    Ok(true) => {}
                    Err((name, error)) => {
                        tracing::warn!(mod_name = %name, "link.js: {error}");
                        this.error_notice(
                            &format!("Link handler {name} failed"),
                            &error,
                            window,
                            cx,
                        );
                        this.link_errors.insert(name, error);
                    }
                }
            });
        });
        self.link_tasks.insert(id, task);
    }

    /// What a terminal view takes from the core's facts: its folder, where right-clicks go.
    fn tell_term(&self, view: &Entity<TerminalView>, addr: &str, cx: &mut Context<Self>) {
        let cwd = self.cwds.get(addr).map(std::path::PathBuf::from);
        let to_program = self
            .live
            .get(addr)
            .and_then(|r| r.pointer("/labels/herdr.right-click"))
            .and_then(Value::as_str)
            == Some("program");
        view.update(cx, |v, _| {
            v.cwd = cwd;
            v.link_handlers = self.link_handlers.clone();
            v.right_click_to_program = to_program;
        });
    }

    fn terminals_listed(&mut self, v: Value, window: &mut Window, cx: &mut Context<Self>) {
        let mut list = v.get("terminals").cloned().unwrap_or(Value::Array(vec![]));
        let mut live = HashMap::new();
        for t in list.as_array_mut().into_iter().flatten() {
            let Some(obj) = t.as_object_mut() else {
                continue;
            };
            let report = obj.remove("status").unwrap_or(Value::Null);
            let word = crate::hc::status_word(&report).clone();
            obj.insert("status".into(), word);
            obj.insert("program".into(), program_of(&report, running_argv(obj)));
            obj.insert("report".into(), report);
            // As the panes show it: a spinning title would change every listing.
            if let Some(title) = obj
                .get("title")
                .and_then(Value::as_str)
                .map(|t| crate::terminal::shown_title(t).into_owned())
            {
                obj.insert("title".into(), title.into());
            }
            if let Some(a) = obj.get("address").and_then(Value::as_str) {
                live.insert(a.to_owned(), Value::Object(obj.clone()));
            }
            obj.remove(crate::hc::AGENT_SINCE);
        }
        self.live = live;
        self.closing_terminals
            .retain(|addr, completed| !*completed || self.live.contains_key(addr));
        // A new sub-agent changes only this list; mods that show teams need to redraw.
        let terminals_changed = mods::publish_terminals(list);
        self.tend_terminals(true, window, cx);
        if terminals_changed {
            self.refresh_snapshot_mods(cx);
        }
    }

    /// Every tick, with or without news from the core: where the terminals go
    /// (a layout that arrived late can place one now), what they mean now (a
    /// finished agent you're looking at is no longer news), their folders, their
    /// streams. `listed`: the list itself changed.
    fn tend_terminals(&mut self, listed: bool, window: &mut Window, cx: &mut Context<Self>) {
        // Place newly labeled terminals first: one that is blocked on its first
        // listing is ours, and must ring.
        let mut changed = self.reconcile(window, cx);
        let visible: HashSet<String> = self.visible_addresses().into_iter().collect();
        let mut alerts = Vec::new();
        for (addr, rec) in &self.live {
            let word = rec.get("status").and_then(Value::as_str).map(str::to_owned);
            let app = rec
                .get("report")
                .and_then(|r| r.get("app"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let looking = visible.contains(addr) && self.window_active;
            let prev = self.model.agents.get(addr).and_then(|a| a.word.clone());
            let child = rec
                .get("parent")
                .and_then(Value::as_str)
                .is_some_and(|p| !p.is_empty());
            if let Some(alert) =
                self.model
                    .alert_for(addr, child, prev.as_deref(), word.as_deref(), looking)
            {
                alerts.push((addr.clone(), alert, looking));
            }
            changed |= self.model.set_word(addr, word, app, looking);
            let turn = rec.get("turn").and_then(Value::as_u64).unwrap_or(0);
            let label = rec
                .pointer("/labels/herdr.seen")
                .and_then(Value::as_str)
                .and_then(|s| s.parse::<u64>().ok());
            changed |=
                self.model
                    .set_turn(addr, turn, label.max(self.written_seen.get(addr).copied()));
        }
        self.written_seen.retain(|a, _| self.live.contains_key(a));
        changed |= self.share_seen(cx);
        // Changes already made before Herdr started aren't news.
        if self.listed_once {
            for (addr, alert, looking) in alerts {
                self.alert(&addr, alert, looking, window, cx);
            }
        }
        self.track_folders(cx);
        for t in self.terms.values() {
            if self
                .live
                .get(&t.address)
                .is_some_and(|r| r["pid"].as_u64().is_some())
            {
                t.view
                    .update(cx, |v, cx| v.reattach_if_needed(self.core.clone(), cx));
            }
            self.tell_term(&t.view, &t.address, cx);
        }
        self.listed_once = true;
        if changed {
            self.sync(window, cx);
        } else if listed {
            self.publish(cx);
        }
    }

    /// Tells the person an agent needs them or finished: Herdr's sounds, and a
    /// toast (drawn by the `toast` mod; click it to go there) unless they're
    /// looking at that agent.
    fn alert(
        &mut self,
        addr: &str,
        alert: model::Alert,
        looking: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if settings::get().sounds.enabled {
            crate::sound::play(if alert == model::Alert::Blocked {
                "blocked"
            } else {
                "done"
            });
        }
        // Needing the person brings a settled tab back.
        if let Some(ctx) = self
            .model
            .pane_of(&self.root_agent(addr))
            .and_then(|p| self.model.tab_of(&p))
            .map(|c| c.id.clone())
            && self.model.unsettle(&ctx)
        {
            self.save();
            self.publish(cx);
        }
        if looking {
            return;
        }
        let rec = self.live.get(addr);
        let app = self.model.agents.get(addr).and_then(|a| a.app.clone());
        let name = rec
            .and_then(|r| {
                r.get("name")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
            })
            .or_else(|| app.as_deref().map(crate::programs::name))
            .unwrap_or_else(|| "An agent".into());
        // A sub-agent lives where its top agent does.
        let home = self.root_agent(addr);
        let place = self.model.pane_of(&home).and_then(|pane| {
            let (p, c) = (self.model.space_of(&pane)?, self.model.tab_of(&pane)?);
            Some(format!(
                "{} / {}",
                self.model.space_name(p, &self::home()),
                Model::tab_name(p, c)
            ))
        });
        let (title, level) = match alert {
            model::Alert::Blocked => (format!("{name} needs you"), "error"),
            model::Alert::Done => (format!("{name} finished"), "info"),
        };
        let notification = json!({
            "title": title, "body": place, "level": level,
            "action": { "name": "agent.focus", "args": { "terminal": addr } },
        });
        self.open_overlay(
            mods::new_overlay_id(),
            json!({ "kind": "toast", "notification": notification }),
            window,
            cx,
        );
    }

    /// Keeps the model true to core, on every listing: drops panes whose terminal
    /// is gone (ended while hidden, or while the app was closed) and places
    /// terminals labeled `herdr.space` that aren't shown (started by an
    /// agent, a script, or before a restart). Returns whether anything changed.
    fn reconcile(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        // No fresh shells while quitting: the next start brings them back.
        if QUITTING.load(std::sync::atomic::Ordering::SeqCst) {
            return false;
        }
        let missing = self
            .model
            .tabs()
            .flat_map(|c| c.root.terminals())
            .chain(self.chrome.terminals())
            .filter_map(|n| {
                n.terminal()
                    .filter(|a| !self.live.contains_key(*a) && !self.just_born(a))
                    .map(|a| (n.id.clone(), a.to_owned()))
            })
            .collect::<Vec<_>>();
        if !missing.is_empty() && !self.checking_closed {
            self.check_closed(missing, window, cx);
        }
        let mut orphans = self
            .live
            .iter()
            .filter(|(a, _)| {
                self.model.pane_of(a).is_none()
                    && !self.changing_terminals.contains(*a)
                    && !self.closing_terminals.contains_key(*a)
            })
            .filter_map(|(a, r)| {
                let machine = a.split_once('/').map(|(m, _)| m);
                if !self
                    .documents
                    .get(machine.unwrap_or(""))
                    .is_some_and(|s| s.available)
                {
                    return None;
                }
                let labels = r.get("labels")?;
                let space = labels
                    .get("herdr.space")?
                    .as_str()
                    .filter(|s| !s.is_empty())?;
                let tab = labels
                    .get("herdr.tab")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty());
                Some((
                    a.clone(),
                    crate::mirror::qualify(space, machine),
                    tab.map(|t| crate::mirror::qualify(t, machine)),
                ))
            })
            .collect::<Vec<_>>();
        orphans.sort();
        for (addr, space, tab) in orphans {
            self.start_adoption(addr, space, tab, window, cx);
        }
        false
    }

    fn start_adoption(
        &mut self,
        addr: String,
        space: String,
        tab: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.changing_terminals.insert(addr.clone());
        let core = self.core.clone();
        let generation = self.core_generation;
        cx.spawn_in(window, async move |this, cx| {
            let (address, wanted_space, wanted_tab) = (addr.clone(), space.clone(), tab.clone());
            let ready = cx
                .background_executor()
                .spawn(async move {
                    let record = core.call("terminal.get", json!({"terminal":address}))?;
                    let machine = address.split_once('/').map(|(m, _)| m);
                    if !adoptable(&record, &wanted_space, wanted_tab.as_deref(), machine) {
                        return Ok(false);
                    }
                    if record["keep"].as_bool() != Some(true) {
                        core.call("terminal.keep", json!({"terminal":address,"keep":true}))?;
                    }
                    anyhow::Ok(true)
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.changing_terminals.remove(&addr);
                if generation != this.core_generation || this.draining {
                    return;
                }
                if matches!(ready, Ok(true))
                    && this.model.pane_of(&addr).is_none()
                    && this
                        .require_document(addr.split_once('/').map(|(m, _)| m))
                        .is_ok()
                {
                    this.adopt(&addr, &space, tab.as_deref());
                    this.sync(window, cx);
                    this.flush_documents(false, window, cx);
                }
            });
        })
        .detach();
    }

    /// Puts a live terminal where its labels say, without changing what's
    /// shown. A space or tab the app doesn't know is made under the label's
    /// id, unnamed (called Herdr's way).
    fn adopt(&mut self, addr: &str, space: &str, ctx: Option<&str>) {
        adopt_layout(&mut self.model, addr, space, ctx, || {
            // Its live folder may not be read yet: the core's record has it.
            let rec = self.live.get(addr);
            self.cwds
                .get(addr)
                .cloned()
                .or_else(|| {
                    rec.and_then(|r| {
                        r.get("foreground")
                            .and_then(|f| f.get("cwd"))
                            .or_else(|| r.get("cwd"))
                    })
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                })
                .unwrap_or_else(|| mods::home().to_string_lossy().into_owned())
        });
    }

    /// Reads each terminal's live folder, and its repo and branch for mods.
    fn track_folders(&mut self, cx: &mut Context<Self>) {
        let home = mods::home().to_string_lossy().into_owned();
        let mut todo: HashMap<(Option<String>, String), Vec<String>> = HashMap::new();
        let mut moved = false;
        for (addr, rec) in &self.live {
            // Core's live folder of what runs there (any machine), else the shell's (local).
            let cwd = rec
                .get("foreground")
                .and_then(|f| f.get("cwd"))
                .and_then(Value::as_str)
                .map(str::to_owned)
                // (a pid on another machine means nothing here)
                .or_else(|| {
                    rec.get("pid")
                        .and_then(Value::as_u64)
                        .filter(|_| !addr.contains('/'))
                        .and_then(crate::process_cwd::read)
                        .map(|p| p.to_string_lossy().into_owned())
                })
                .or_else(|| rec.get("cwd").and_then(Value::as_str).map(str::to_owned));
            let Some(cwd) = cwd else { continue };
            let busy = busy(rec);
            let last = self.folders_checked.get_mut(addr);
            if recheck(last.as_deref(), &cwd, busy, self.window_active) {
                moved |= self.cwds.get(addr) != Some(&cwd);
                self.cwds.insert(addr.clone(), cwd.clone());
                let repo = last.as_ref().is_none_or(|l| l.cwd != cwd || l.repo); // until git says otherwise
                self.folders_checked.insert(
                    addr.clone(),
                    FolderCheck {
                        at: Instant::now(),
                        cwd: cwd.clone(),
                        busy,
                        repo,
                    },
                );
                // Another machine's terminal (`vps/t7`): git runs there.
                todo.entry((addr.split_once('/').map(|(m, _)| m.to_owned()), cwd))
                    .or_insert_with(Vec::new)
                    .push(addr.clone());
            } else if let Some(last) = last {
                last.busy = busy;
            }
        }
        self.folders_checked
            .retain(|a, _| self.live.contains_key(a));
        // Refresh unnamed spaces when a terminal moves.
        if moved {
            self.save();
        }
        // Once per machine and folder, however many terminals are there.
        for ((on, cwd), addrs) in todo {
            let home = home.clone();
            cx.spawn(async move |this, cx| {
                let asked = cwd.clone();
                let (info, repo) = cx
                    .background_executor()
                    .spawn(async move { folder_info(&asked, &home, on.as_deref()) })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    let mut changed = false;
                    // Not one that moved on meanwhile: its own answer is coming.
                    for addr in addrs.into_iter().filter(|a| this.cwds.get(a) == Some(&cwd)) {
                        if let Some(check) = this.folders_checked.get_mut(&addr) {
                            check.repo = repo;
                        }
                        if this.model.folder_info.get(&addr) != Some(&info) {
                            this.model.folder_info.insert(addr, info.clone());
                            changed = true;
                        }
                    }
                    if changed {
                        this.publish(cx);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    fn terminal_ended(&mut self, block: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pane) = block.strip_suffix(SWAP) {
            self.swapped.remove(pane);
            self.focused_pane = None;
            return self.sync(window, cx);
        }
        if let Some(address) = self.model.address_of(block) {
            self.notify_launch_failure(&address, window, cx);
        }
        if let Some(o) = self
            .overlays
            .iter()
            .find(|o| o.layout.as_ref().is_some_and(|l| l.find(block).is_some()))
        {
            let id = o.id.clone();
            return self.close_overlay(&id, window, cx);
        }
        // How its stream ended, for `reconcile` (`hc run --rm` leaves no record).
        if let Some(t) = self.terms.get(block)
            && let Some(why) = t.view.read(cx).ended.clone()
        {
            // The program ended on its own (or was killed): its pane goes now. A
            // stream that just broke (the core died) says neither.
            let closed = matches!(why.as_str(), "exited" | "killed" | "finished");
            if closed
                && self.chrome.find(block).and_then(Node::terminal) == Some(t.address.as_str())
            {
                self.chrome_mut().remove_slot(block);
                return self.sync(window, cx);
            }
            if closed && self.model.address_of(block).as_deref() == Some(t.address.as_str()) {
                self.model.remove_pane(block);
                return self.sync(window, cx);
            }
        }
        // Otherwise the next listing checks closure; core owns lost terminals.
    }

    fn notify_launch_failure(
        &mut self,
        address: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.born.borrow_mut().remove(address).is_none() {
            return;
        }
        let core = self.core.clone();
        let address = address.to_owned();
        cx.spawn_in(window, async move |this, cx| {
            let failure = cx.background_executor().spawn(async move {
                let record = core.call("terminal.get", json!({"terminal": address})).ok()?;
                launch_failure(&record, "")?;
                let output = core.call("terminal.read", json!({"terminal": address, "lines": 5})).unwrap_or(Value::Null);
                launch_failure(&record, output["text"].as_str().unwrap_or_default())
            }).await;
            if let Some(body) = failure {
                let _ = this.update_in(cx, |this, window, cx| {
                    this.open_overlay(mods::new_overlay_id(), json!({"kind":"toast", "notification":{"title":"Terminal failed to start", "body":body, "level":"error"}}), window, cx);
                });
            }
        }).detach();
    }

    // ---- creating terminals ------------------------------------------------

    /// The folder new terminals in `space` start in: where its shown tab's focused
    /// pane is now (Herdr's "follow"), else the folder the space was made in.
    fn folder_for(&self, space: &str) -> String {
        let p = self.model.space(space);
        let here = p
            .and_then(|p| p.active_tab())
            .and_then(|c| c.focused_pane())
            .and_then(|f| self.model.address_of(&f))
            .and_then(|a| self.cwds.get(&a).cloned());
        here.or_else(|| p.map(|p| p.folder.clone()))
            .unwrap_or_else(home)
    }

    /// The machine a space's terminals run on, None for this one.
    fn require_document(&self, machine: Option<&str>) -> Result<(), String> {
        match self.documents.get(machine.unwrap_or("")) {
            Some(slot) if slot.available => Ok(()),
            Some(slot) => Err(slot.error.clone().unwrap_or_else(|| {
                "This machine's layout is unavailable. Try again when it reconnects.".into()
            })),
            None => Err(match machine {
                Some(m) => format!(
                    "Herdr has no machine called {m}. See hc machine ls; machines added with --temp stay out of Herdr."
                ),
                None => {
                    "This machine's layout is unavailable. Try again when it reconnects.".into()
                }
            }),
        }
    }

    fn machine_of(&self, space: &str) -> Option<String> {
        self.model.space(space).and_then(|p| p.machine.clone())
    }

    /// Starts a terminal for `space`, on `on` (another machine) or here. An
    /// empty `cwd`: the machine's home. With no argv, that machine's core
    /// picks its own shell.
    fn spawn(
        &mut self,
        argv: Option<Vec<String>>,
        cwd: String,
        follow: bool,
        space: &str,
        ctx: &str,
        on: Option<&str>,
        size: Option<(u16, u16)>,
        window: &Window,
    ) -> Result<(String, String), String> {
        let argv = argv.unwrap_or_default();
        self.require_document(on)?;
        let labels = json!({ "herdr.space": crate::mirror::local(space, on), "herdr.tab": crate::mirror::local(ctx, on), "herdr.seen": "0" });
        let (addr, cwd) = run_following_folder(cwd, follow, on, |cwd| {
            match self.core.run(
                argv.clone(),
                cwd.clone(),
                labels.clone(),
                on,
                size,
                crate::terminal::initial_display(window),
            ) {
                // An agent on a machine without `sh` (Windows): in its PowerShell instead.
                Err(e)
                    if on.is_some()
                        && argv.first().map(String::as_str) == Some("sh")
                        && format!("{e:#}").contains("not found") =>
                {
                    self.core.run(
                        Self::powershell_argv(&argv),
                        cwd,
                        labels.clone(),
                        on,
                        size,
                        crate::terminal::initial_display(window),
                    )
                }
                r => r,
            }
        })
        .map_err(|e| format!("cannot start a terminal: {e:#}"))?;
        self.born.borrow_mut().insert(addr.clone(), Instant::now());
        // Follow the launch folder until the first live folder report arrives.
        if !cwd.is_empty() {
            self.cwds.insert(addr.clone(), cwd.clone());
        }
        Ok((addr, cwd))
    }

    /// The PowerShell form of a remote agent start (`agent_argv`): the program,
    /// then a shell that stays.
    fn powershell_argv(sh: &[String]) -> Vec<String> {
        let cmd = sh.get(4..).unwrap_or_default();
        vec![
            "powershell.exe".into(),
            "-NoLogo".into(),
            "-NoExit".into(),
            "-Command".into(),
            crate::programs::powershell_line(cmd),
        ]
    }

    /// An agent with its first message, in a shell that stays when the agent exits
    /// (on another machine: that machine's shell).
    fn agent_argv(
        argv: Option<Vec<String>>,
        task: Option<&str>,
        on: Option<&str>,
    ) -> Option<Vec<String>> {
        let task = task.map(str::trim).filter(|t| !t.is_empty());
        argv.filter(|a| !a.is_empty()).map(|mut cmd| {
            cmd.extend(task.map(str::to_owned));
            if on.is_some() {
                return crate::remote_shell::launch(cmd);
            }
            let sh = shell();
            if cfg!(windows) {
                // PowerShell has no `-ic`: run it, then stay. `&` finds npm's `.cmd` shims too.
                return vec![
                    sh,
                    "-NoExit".into(),
                    "-Command".into(),
                    crate::programs::powershell_line(&cmd),
                ];
            }
            // macOS terminal sessions load login profiles (including Homebrew's PATH).
            unix_agent_argv(sh, cmd, cfg!(target_os = "macos"))
        })
    }

    /// A space with its first tab and terminal, shown at once unless focus is false.
    /// `machine`: another machine (`hc machine ls`). Without `folder`, it starts in the
    /// focused pane's folder when that pane is on the same machine, else in that machine's home.
    fn new_space(
        &mut self,
        name: &str,
        folder: Option<String>,
        ctx_name: Option<&str>,
        argv: Option<Vec<String>>,
        task: Option<&str>,
        machine: Option<String>,
        focus: bool,
        window: &Window,
    ) -> Result<Value, String> {
        let follow = folder.is_none();
        let on = machine.as_deref();
        // The focused pane's folder only means something on its own machine.
        let here = || {
            self.model
                .focused_pane()
                .and_then(|p| self.model.address_of(&p))
                .filter(|a| a.split_once('/').map(|(m, _)| m) == on)
                .and_then(|a| self.cwds.get(&a).cloned())
        };
        let folder = folder
            .or_else(here)
            .unwrap_or_else(|| if on.is_some() { String::new() } else { home() });
        let (space, ctx, pane) = (
            self.model.fresh_id_on("sp", on),
            self.model.fresh_id_on("tb", on),
            self.model.fresh_id_on("p", on),
        );
        let size = self.initial_size(&Tab::new(&ctx, "", &pane, "").root, &pane, window);
        let (addr, folder) = self.spawn(
            Self::agent_argv(argv.clone(), task, on).or(argv),
            folder,
            follow,
            &space,
            &ctx,
            on,
            size,
            window,
        )?;
        let ctx_name = ctx_name.map(str::trim).unwrap_or_default();
        let tab = Tab::new(&ctx, ctx_name, &pane, &addr);
        if focus {
            self.model.add_space(&space, name.trim(), &folder, tab)
        } else {
            self.model
                .add_space_unshown(&space, name.trim(), &folder, tab)
        }
        if let Some(p) = self.model.space_mut(&space) {
            p.machine = machine;
        }
        Ok(json!({ "space": space, "tab": ctx, "terminal": addr }))
    }

    /// A tab in a space (default: the shown one), shown at once unless focus is false.
    fn new_tab(
        &mut self,
        space: Option<String>,
        name: &str,
        folder: Option<String>,
        argv: Option<Vec<String>>,
        task: Option<&str>,
        focus: bool,
        window: &Window,
    ) -> Result<Value, String> {
        let space = space
            .or_else(|| self.model.active_space().map(|p| p.id.clone()))
            .ok_or("no space yet: make one first (space.new)")?;
        if self.model.space(&space).is_none() {
            return Err(format!("no space {space:?}"));
        }
        let follow = folder.is_none();
        let folder = folder.unwrap_or_else(|| self.folder_for(&space));
        let on = self.machine_of(&space);
        let (ctx, pane) = (
            self.model.fresh_id_on("tb", on.as_deref()),
            self.model.fresh_id_on("p", on.as_deref()),
        );
        let size = self.initial_size(&Tab::new(&ctx, "", &pane, "").root, &pane, window);
        let (addr, _) = self.spawn(
            Self::agent_argv(argv.clone(), task, on.as_deref()).or(argv),
            folder,
            follow,
            &space,
            &ctx,
            on.as_deref(),
            size,
            window,
        )?;
        self.add_new_tab(&space, Tab::new(&ctx, name.trim(), &pane, &addr), focus);
        Ok(json!({ "space": space, "tab": ctx, "terminal": addr }))
    }

    /// Adds a new tab to its space and shows it, or (focus false) leaves what is shown as it is.
    fn add_new_tab(&mut self, space: &str, tab: Tab, focus: bool) {
        if focus {
            self.model.add_tab(space, tab);
            self.model.active = Some(space.to_owned());
        } else {
            self.model.add_tab_unselected(space, tab);
        }
    }

    /// A tab whose only pane is a mod (a file, a board), shown at once unless focus is false.
    fn new_mod_tab(
        &mut self,
        space: Option<String>,
        name: &str,
        m: String,
        props: Value,
        focus: bool,
    ) -> Result<Value, String> {
        let space = space
            .or_else(|| self.model.active_space().map(|p| p.id.clone()))
            .ok_or("no space yet: make one first (space.new)")?;
        if self.model.space(&space).is_none() {
            return Err(format!("no space {space:?}"));
        }
        if self.view_mod(&m).is_none() {
            return Err(format!("no mod {m:?} in mods/"));
        }
        let machine = self.machine_of(&space);
        self.require_document(machine.as_deref())?;
        let (ctx, pane) = (
            self.model.fresh_id_on("tb", machine.as_deref()),
            self.model.fresh_id_on("p", machine.as_deref()),
        );
        self.add_new_tab(
            &space,
            Tab::with_pane(
                &ctx,
                name.trim(),
                Node::block(pane.clone(), Content::Mod { name: m, props }),
            ),
            focus,
        );
        Ok(json!({ "space": space, "tab": ctx, "pane": pane }))
    }

    fn split(
        &mut self,
        pane: Option<String>,
        axis: Axis,
        argv: Option<Vec<String>>,
        folder: Option<String>,
        window: &Window,
    ) -> Result<Value, String> {
        let target = pane
            .or_else(|| self.model.focused_pane())
            .ok_or("no pane to split")?;
        let (Some(p), Some(c)) = (self.model.space_of(&target), self.model.tab_of(&target)) else {
            return Err(format!("no pane {target:?}"));
        };
        let (space, ctx, fallback) = (p.id.clone(), c.id.clone(), p.folder.clone());
        let target_addr = self.model.address_of(&target);
        let follow = folder.is_none();
        let cwd = folder.unwrap_or_else(|| {
            target_addr
                .as_ref()
                .and_then(|a| self.cwds.get(a).cloned())
                .unwrap_or(fallback)
        });
        // A split stays on the machine of the pane it splits (else its space's).
        let on = target_addr
            .and_then(|a| a.split_once('/').map(|(m, _)| m.to_owned()))
            .or_else(|| self.machine_of(&space));
        let new = self.model.fresh_id_on("p", on.as_deref());
        let mut root = self.model.tab(&ctx).expect("target tab").root.clone();
        root.split(
            &target,
            axis,
            Node::block(
                new.clone(),
                Content::Terminal {
                    terminal: String::new(),
                },
            ),
            "initial-size".into(),
        );
        let size = self
            .model
            .active_tab()
            .filter(|tab| tab.id == ctx)
            .and_then(|_| self.initial_size(&root, &new, window));
        let (addr, _) = self.spawn(argv, cwd, follow, &space, &ctx, on.as_deref(), size, window)?;
        self.model.split(&target, axis, &new, &addr);
        Ok(json!({ "pane": new, "terminal": addr }))
    }

    /// A mod as a pane beside the target (a viewer next to the shell).
    fn split_mod(
        &mut self,
        pane: Option<String>,
        axis: Axis,
        name: String,
        props: Value,
    ) -> Result<Value, String> {
        let target = pane
            .or_else(|| self.model.focused_pane())
            .ok_or("no pane to split")?;
        if self.model.tab_of(&target).is_none() {
            return Err(format!("no pane {target:?}"));
        }
        if self.view_mod(&name).is_none() {
            return Err(format!("no mod {name:?} in mods/"));
        }
        let machine = self.model.space_of(&target).and_then(|s| s.machine.clone());
        self.require_document(machine.as_deref())?;
        let new = self.model.fresh_id_on("p", machine.as_deref());
        self.model.split_with(
            &target,
            axis,
            Node::block(new.clone(), Content::Mod { name, props }),
        );
        Ok(json!({ "pane": new }))
    }

    /// Ask only whether a missing terminal is closed. Core owns restarting it.
    fn check_closed(
        &mut self,
        missing: Vec<(String, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.checking_closed = true;
        let core = self.core.clone();
        let generation = self.core_generation;
        cx.spawn_in(window, async move |this, cx| {
            let checked = cx
                .background_executor()
                .spawn(async move {
                    missing
                        .into_iter()
                        .map(|(pane, addr)| {
                            let result = core.call("terminal.get", json!({"terminal":addr}));
                            (pane, addr, result)
                        })
                        .collect::<Vec<_>>()
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.checked_closed(generation, checked, window, cx)
            });
        })
        .detach();
    }

    fn checked_closed(
        &mut self,
        generation: u64,
        checked: Vec<(String, String, anyhow::Result<Value>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.checking_closed = false;
        if generation != self.core_generation {
            return;
        }
        let mut changed = false;
        for (pane, addr, result) in checked {
            if self.chrome.find(&pane).and_then(Node::terminal) == Some(addr.as_str()) {
                // A failed lookup is not evidence the program exited.
                if result.as_ref().is_ok_and(|v| v["state"] == "finished") {
                    self.chrome_mut().remove_slot(&pane);
                    changed = true;
                }
            } else if self.model.address_of(&pane).as_deref() == Some(&addr) {
                let closed = match result {
                    Ok(v) => matches!(v["reason"].as_str(), Some("exited" | "killed")),
                    Err(e) => crate::hc::error_kind(&e) == Some("not_found"),
                };
                if closed {
                    self.notify_launch_failure(&addr, window, cx);
                    self.model.remove_pane(&pane);
                    changed = true;
                }
            }
        }
        if changed {
            self.sync(window, cx);
        }
    }

    fn just_born(&self, addr: &str) -> bool {
        let mut born = self.born.borrow_mut();
        // Keep launch facts until hidden panes have passed through `check_closed`.
        born.retain(|_, t| t.elapsed() < Duration::from_secs(30));
        born.get(addr)
            .is_some_and(|t| t.elapsed() < Duration::from_secs(5))
    }

    /// Gives a running terminal without a pane (a sub-agent, say) one in the
    /// shown space and focuses it; already in a pane: focuses that.
    fn keep_terminal(
        &mut self,
        addr: &str,
        place: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Value, String> {
        if let Some(p) = self.model.pane_of(addr) {
            self.model.focus_pane(&p);
            return Ok(json!({ "pane": p }));
        }
        if !self.live.contains_key(addr) {
            return Err(format!("no running terminal {addr:?}"));
        }
        if self.changing_terminals.contains(addr) {
            return Err("This terminal already has a pane change in progress.".into());
        }
        let space = self
            .model
            .active_space()
            .map(|p| p.id.clone())
            .ok_or("no space to keep it in")?;
        let machine = self.machine_of(&space);
        if addr.split_once('/').map(|(m, _)| m) != machine.as_deref() {
            return Err("A terminal's pane must stay on its own machine.".into());
        }
        self.require_document(machine.as_deref())?;
        let target = matches!(place, "right" | "down")
            .then(|| self.model.focused_pane())
            .flatten();
        let ctx = target
            .as_deref()
            .and_then(|p| self.model.tab_of(p))
            .map(|t| t.id.clone())
            .unwrap_or_else(|| self.model.fresh_id_on("tb", machine.as_deref()));
        let pane = self.model.fresh_id_on("p", machine.as_deref());
        let name = self
            .live
            .get(addr)
            .and_then(|r| r["name"].as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .or_else(|| {
                self.model
                    .agents
                    .get(addr)
                    .and_then(|a| a.app.as_deref())
                    .map(crate::programs::name)
            })
            .unwrap_or_else(|| addr.to_owned());
        let (address, place) = (addr.to_owned(), place.to_owned());
        let reply = json!({"pending":true,"terminal":addr,"pane":pane,"tab":ctx});
        self.start_terminal_change(
            address,
            TerminalChange::Keep {
                space,
                tab: ctx,
                pane,
                name,
                target,
                axis: if place == "right" {
                    Axis::Row
                } else {
                    Axis::Column
                },
            },
            window,
            cx,
        );
        Ok(reply)
    }

    /// Moves the scratch space's terminals into a new tab in the shown space, and shows it.
    fn keep_scratch(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Value, String> {
        let space = self
            .model
            .active_space()
            .filter(|p| p.machine.is_none())
            .map(|p| p.id.clone())
            .ok_or("no space on this machine to keep it in")?;
        self.require_document(None)?;
        let terminals: Vec<String> = crate::scratch::take(cx)
            .into_iter()
            .filter(|a| self.live.contains_key(a) && !self.changing_terminals.contains(a))
            .collect();
        if terminals.is_empty() {
            return Err("the scratch space is empty".into());
        }
        let tab = self.model.fresh_id_on("tb", None);
        for address in terminals {
            let pane = self.model.fresh_id_on("p", None);
            self.start_terminal_change(
                address,
                TerminalChange::Keep {
                    space: space.clone(),
                    tab: tab.clone(),
                    pane,
                    name: String::new(),
                    target: None,
                    axis: Axis::Row,
                },
                window,
                cx,
            );
        }
        cx.activate(true);
        window.activate_window();
        Ok(json!({"pending":true,"tab":tab}))
    }

    /// Parking changes labels/keep in the background; only a successful reply removes the pane.
    fn park_terminal(
        &mut self,
        addr: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Value, String> {
        self.require_document(addr.split_once('/').map(|(m, _)| m))?;
        if self.changing_terminals.contains(addr) {
            return Err("This terminal already has a pane change in progress.".into());
        }
        self.start_terminal_change(addr.to_owned(), TerminalChange::Park, window, cx);
        Ok(json!({"pending":true,"terminal":addr}))
    }

    fn start_terminal_change(
        &mut self,
        address: String,
        change: TerminalChange,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let machine = address.split_once('/').map(|(m, _)| m);
        let (keep, labels) = match &change {
            TerminalChange::Keep { space, tab, .. } => (
                true,
                json!({
                    "herdr.space":crate::mirror::local(space, machine), "herdr.tab":crate::mirror::local(tab, machine),
                }),
            ),
            TerminalChange::Park => (false, json!({"herdr.space":"","herdr.tab":""})),
        };
        let (tx, rx) = std::sync::mpsc::channel();
        self.changing_terminals.insert(address.clone());
        self.pending_terminals
            .insert(address.clone(), PendingTerminalChange { change, reply: rx });
        let core = self.core.clone();
        let addr = address.clone();
        // The drain must not need the foreground continuation to start this work.
        let job = cx.background_executor().spawn(async move {
            let result = (|| {
                core.call("terminal.label", json!({"terminal":addr,"labels":labels}))?;
                core.call("terminal.keep", json!({"terminal":addr,"keep":keep}))?;
                anyhow::Ok(())
            })()
            .map_err(|e| format!("{e:#}"));
            let _ = tx.send(result);
        });
        cx.spawn_in(window, async move |this, cx| {
            job.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.draining {
                    return;
                }
                let Some(pending) = this.pending_terminals.remove(&address) else {
                    return;
                };
                let result = pending
                    .reply
                    .try_recv()
                    .unwrap_or_else(|e| Err(format!("terminal change reply missing: {e}")));
                this.apply_terminal_change(address, pending.change, result, window, cx);
            });
        })
        .detach();
    }

    fn apply_terminal_change(
        &mut self,
        address: String,
        change: TerminalChange,
        result: Result<(), String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.changing_terminals.remove(&address);
        if let Err(error) = result {
            tracing::error!("terminal change for {address} failed: {error}");
            if !self.draining {
                self.layout_notice("Could not change terminal pane", &error, window, cx);
            }
            return;
        }
        match change {
            TerminalChange::Keep {
                space,
                tab,
                pane,
                name,
                target,
                axis,
            } => {
                if !self.live.contains_key(&address) {
                    return;
                }
                if self.model.space(&space).is_none() {
                    if let Err(error) = self.park_terminal(&address, window, cx) {
                        tracing::error!("cannot undo pane placement into closed space: {error}");
                    }
                    return;
                }
                if self.model.pane_of(&address).is_none() {
                    let destination = target
                        .filter(|p| self.model.tab_of(p).is_some_and(|t| t.id == tab))
                        .or_else(|| {
                            self.model
                                .tab(&tab)
                                .and_then(|t| t.root.panes().first().map(|p| p.id.clone()))
                        });
                    if let Some(target) = destination {
                        self.model.split(&target, axis, &pane, &address);
                    } else {
                        self.model
                            .add_tab(&space, Tab::new(&tab, &name, &pane, &address));
                    }
                }
                if let Some(pane) = self.model.pane_of(&address) {
                    self.model.focus_pane(&pane);
                }
            }
            TerminalChange::Park => {
                if let Some(pane) = self.model.pane_of(&address) {
                    self.model.remove_pane(&pane);
                }
            }
        }
        if !self.draining {
            self.sync(window, cx);
            self.flush_documents(false, window, cx);
        }
    }

    /// An explicit terminal.kill follows sub-agents until it reaches one placed in the window.
    fn kill_tree(&mut self, address: &str, cx: &mut Context<Self>) {
        let doomed = kill_targets(vec![address.to_owned()], &self.model, &self.live, |_| true);
        self.kill(doomed, cx);
    }

    fn close_terminals(&mut self, addresses: Vec<String>, cx: &mut Context<Self>) {
        let legacy =
            |address: &str| legacy_terminal_core(address, &self.core.hello, &self.documents);
        let doomed = kill_targets(addresses, &self.model, &self.live, legacy);
        self.kill(doomed, cx);
    }

    fn kill(&mut self, addresses: Vec<String>, cx: &mut Context<Self>) {
        self.closing_terminals
            .extend(addresses.iter().cloned().map(|a| (a, false)));
        // Off the UI thread: a kill waits for the program to go, and for slow machines.
        let core = self.core.clone();
        cx.spawn(async move |this, cx| {
            for address in addresses {
                let core = core.clone();
                let addr = address.clone();
                let result = cx
                    .background_executor()
                    .spawn(async move { core.call("terminal.kill", json!({ "terminal": addr })) })
                    .await;
                let _ = this.update(cx, |this, _| {
                    if result.is_ok() && this.live.contains_key(&address) {
                        // The live snapshot may still predate the kill's reply.
                        this.closing_terminals.insert(address, true);
                    } else {
                        this.closing_terminals.remove(&address);
                    }
                });
            }
        })
        .detach();
    }

    // ---- commands ----------------------------------------------------------

    /// Runs a keys.json action string: `name`, `name:value` (the value fills
    /// the command's first argument), `send:<text>`, or `<mod>.<command>`.
    fn run_action(&mut self, action: &str, window: &mut Window, cx: &mut Context<Self>) {
        // `send:` is only meaningful in a terminal, which handles it before it gets here.
        if !action.starts_with("send:") {
            self.run_key(action, Value::Null, window, cx);
        }
    }

    fn run_key(&mut self, name: &str, args: Value, window: &mut Window, cx: &mut Context<Self>) {
        // Close the dialog holding the keyboard, not the terminal behind it.
        let implicit_close = match crate::keys::current(name).as_str() {
            "tab.close" => Self::arg(&args, "id").is_none(),
            "pane.close" => Self::arg(&args, "pane").is_none(),
            _ => false,
        };
        if implicit_close && self.overlays.iter().any(|o| o.kind.modal_keys()) {
            self.run("overlay.close", json!({}), window, cx);
        } else {
            self.run(name, args, window, cx);
        }
    }

    fn argv(args: &Value) -> Option<Vec<String>> {
        args.get("argv")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
    }

    fn arg<'a>(args: &'a Value, k: &str) -> Option<&'a str> {
        args.get(k).and_then(Value::as_str)
    }

    fn owned(args: &Value, k: &str) -> Option<String> {
        Self::arg(args, k).map(str::to_owned)
    }

    /// Whether a new space or tab is shown: `focus`, true when omitted; None when it isn't a boolean.
    fn focus(args: &Value) -> Option<bool> {
        match args.get("focus") {
            None | Some(Value::Null) => Some(true),
            Some(v) => v.as_bool(),
        }
    }

    fn answer(&mut self, r: Result<Value, String>) {
        if let Err(e) = &r {
            tracing::warn!("{e}");
        }
        self.reply = Some(r.unwrap_or_else(|e| json!({ "error": e })));
    }

    fn fail(&mut self, message: impl Into<String>) {
        self.answer(Err(message.into()));
    }

    /// Runs a command for the person (keys, clicks, menus, mods): a missing
    /// name is asked for.
    fn run(&mut self, name: &str, args: Value, window: &mut Window, cx: &mut Context<Self>) {
        // A click or key has nobody to read the reply: show why it failed.
        if let Some(error) = self
            .run_as(name, args, true, window, cx)
            .get("error")
            .and_then(Value::as_str)
        {
            self.command_error(name, error, window, cx);
        }
    }

    fn command_error(
        &mut self,
        name: &str,
        error: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let spec = json!({"kind":"toast", "notification":{"title":format!("{name} failed"),"body":error,"level":"error"}});
        self.open_overlay(mods::new_overlay_id(), spec, window, cx);
    }

    /// Runs a command and says what it made or why not. Scripts and agents
    /// (`person: false`) never get a dialog: a missing argument is an error.
    fn run_as(
        &mut self,
        name: &str,
        mut args: Value,
        person: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Value {
        // A mod someone edited under 0.1.0 still says project.* / context.*.
        let current = crate::keys::current(name);
        let name = current.as_str();
        // `name:value`, as in keys.json.
        if let Some((n, v)) = name.split_once(':')
            && let Some(c) = crate::commands::find(n)
        {
            if let Err(error) = crate::commands::validate_args(c, &args) {
                return json!({ "error": error });
            }
            if c.args.is_empty() {
                return json!({ "error": format!("{n}: unexpected shorthand argument; valid arguments: none") });
            }
            let mut short = crate::commands::shorthand(c, v);
            if let (Some(s), Some(extra)) = (short.as_object_mut(), args.as_object()) {
                s.extend(extra.clone());
            }
            args = short;
            return self.run_as(n, args, person, window, cx);
        }
        let Some(command) = crate::commands::find(name) else {
            // `<mod>.<command>` goes to that mod's nextCommand().
            if let Some((m, c)) = name.split_once('.')
                && mods::send_command(m, c)
            {
                return json!({ "ok": true });
            }
            tracing::warn!("unknown command {name:?}");
            return json!({ "error": format!("unknown command {name:?}: see `herdr-app commands`; a mod's are <mod>.<command> and need the mod loaded") });
        };
        if let Err(error) = crate::commands::validate_args(command, &args) {
            return json!({ "error": error });
        }
        // pane.go from a mod block starts at the block, not at the terminal block focused before it.
        if terminal_block(self.shown_chrome(), self.focused_pane.as_deref()).is_some()
            && needs_model_pane(name, &args)
            && !(name == "pane.go" && self.focused_block.is_some())
        {
            return json!({ "error": "a terminal layout block is focused, not a pane; focus a pane or pass an explicit pane id" });
        }
        if person && name.ends_with(".rename") && args.get("name").is_none_or(Value::is_null) {
            self.ask_name(name, args, window, cx);
            return json!({ "asked": "name" });
        }
        if let Some(arg) = crate::commands::missing(command, &args) {
            return json!({ "error": format!("{name} needs {arg}") });
        }
        if person {
            crate::telemetry::command(command.name);
        }
        if name == "space.new" {
            let machine = new_space_machine(&args, person, &self.model);
            if !args.is_object() {
                args = json!({});
            }
            args["machine"] = json!(machine);
        }
        if matches!(
            name,
            "space.new"
                | "space.close"
                | "space.rename"
                | "space.move"
                | "tab.new"
                | "tab.close"
                | "tab.rename"
                | "tab.move"
                | "pane.split"
                | "pane.close"
                | "pane.swap"
                | "pane.rename"
                | "pane.resize"
                | "terminal.keep"
                | "terminal.park"
        ) {
            let node = ["id", "space", "pane"]
                .into_iter()
                .find_map(|k| Self::arg(&args, k));
            let target = node
                .and_then(|id| self.model.space(id).or_else(|| self.model.space_of(id)))
                .or_else(|| self.model.active_space());
            let machine = if name == "space.new" {
                Self::arg(&args, "machine")
            } else if name == "terminal.park" {
                Self::arg(&args, "terminal").and_then(|a| a.split_once('/').map(|(m, _)| m))
            } else {
                target.and_then(|s| s.machine.as_deref())
            };
            if let Err(error) = self.require_document(machine) {
                return json!({"error":error});
            }
        }
        if name == "layout.resize"
            && let Some(space) = Self::arg(&args, "id").and_then(|id| self.model.space_of(id))
            && let Err(error) = self.require_document(space.machine.as_deref())
        {
            return json!({"error":error});
        }
        self.reply = None;
        self.dispatch(name, &args, person, window, cx);
        self.flush_documents(false, window, cx);
        self.reply.take().unwrap_or_else(|| json!({ "ok": true }))
    }

    /// Asks the person for a new name (space.rename, tab.rename, pane.rename), then runs it with it.
    /// The prompt starts with the name someone gave, empty for an automatic one.
    fn ask_name(
        &mut self,
        name: &str,
        mut args: Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !args.is_object() {
            args = json!({});
        }
        let (title, hint, current) = match name {
            "space.rename" => {
                let id = Self::owned(&args, "id").or_else(|| self.model.active.clone());
                let current = id
                    .as_deref()
                    .and_then(|i| self.model.space(i))
                    .map(|p| p.name.clone());
                args["id"] = json!(id);
                ("rename space", "empty: named after its folder", current)
            }
            "pane.rename" => {
                let id = Self::owned(&args, "pane").or_else(|| self.model.focused_pane());
                let current = id
                    .as_deref()
                    .and_then(|i| self.model.tab_of(i)?.root.find(i)?.title.clone());
                args["pane"] = json!(id);
                ("rename pane", "empty: unnamed", current)
            }
            _ => {
                let id = Self::owned(&args, "id")
                    .or_else(|| self.model.active_tab().map(|c| c.id.clone()));
                let current = id
                    .as_deref()
                    .and_then(|i| self.model.tab(i))
                    .map(|c| c.name.clone());
                args["id"] = json!(id);
                ("rename tab", "empty: its number", current)
            }
        };
        // Once: a second rename press closes the open prompt instead of stacking another.
        if self.overlays.iter().any(|o| o.id == "rename") {
            self.close_overlay("rename", window, cx);
            return;
        }
        let spec = json!({ "mod": "prompt", "kind": "dialog", "width": 380,
            "props": { "title": title, "value": current.as_deref().unwrap_or(""), "hint": hint, "command": { "name": name, "args": args } } });
        self.open_overlay("rename".into(), spec, window, cx);
    }

    fn dispatch(
        &mut self,
        name: &str,
        a: &Value,
        person: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let active_ctx = self.model.active_tab().map(|c| c.id.clone());
        match name {
            // ---- spaces
            "space.new" => {
                let Some(focus) = Self::focus(a) else {
                    return self.fail("space.new focus is true or false");
                };
                let name = Self::arg(a, "name").unwrap_or_default();
                let r = self.new_space(
                    name,
                    Self::owned(a, "folder"),
                    Self::arg(a, "tab"),
                    Self::argv(a),
                    Self::arg(a, "task"),
                    Self::owned(a, "machine").filter(|m| !m.is_empty()),
                    focus,
                    window,
                );
                self.answer(r);
            }
            "space.close" => {
                let Some(id) = Self::owned(a, "id").or_else(|| self.model.active.clone()) else {
                    return self.fail("no space to close");
                };
                let Some(p) = self.model.space(&id) else {
                    return self.fail(format!("no space {id:?}"));
                };
                if a.get("confirmed").and_then(Value::as_bool) != Some(true) {
                    if !person {
                        return self.fail("space.close ends its terminals: pass confirmed: true");
                    }
                    let panes: usize = p.tabs.iter().map(|c| c.root.panes().len()).sum();
                    let detail = format!(
                        "{} \u{2014} {} tabs, {} terminals",
                        self.model.space_name(p, &home()),
                        p.tabs.len(),
                        panes
                    );
                    self.confirm(
                        "Close space?",
                        &detail,
                        "space.close",
                        json!({ "id": id, "confirmed": true }),
                        window,
                        cx,
                    );
                    return;
                }
                let addrs = self.model.remove_space(&id);
                self.close_terminals(addrs, cx);
            }
            "space.rename" => {
                let Some(id) = Self::owned(a, "id").or_else(|| self.model.active.clone()) else {
                    return self.fail("no space to rename");
                };
                let Some(name) = Self::arg(a, "name") else {
                    return self.fail("space.rename needs name (empty: automatic)");
                };
                let Some(p) = self.model.space_mut(&id) else {
                    return self.fail(format!("no space {id:?}"));
                };
                p.name = name.trim().to_owned();
            }
            "space.move" => {
                let (Some(id), Some(i)) =
                    (Self::arg(a, "id"), a.get("index").and_then(Value::as_u64))
                else {
                    return self.fail("space.move needs id and index");
                };
                if !self.model.move_space(id, i as usize) {
                    return self.fail(format!("no space {id:?}"));
                }
            }
            "space.select" => {
                let id = Self::owned(a, "id").or_else(|| {
                    let i = a.get("index").and_then(Value::as_u64)? as usize;
                    self.model
                        .spaces
                        .get(i.checked_sub(1)?)
                        .map(|p| p.id.clone())
                });
                match id.filter(|id| self.model.space(id).is_some()) {
                    Some(id) => self.model.active = Some(id),
                    None => return self.fail("no such space"),
                }
            }
            "space.next" | "space.prev" => {
                let n = self.model.spaces.len();
                if let Some(i) = self.model.active_index().filter(|_| n > 0) {
                    let j = if name == "space.next" {
                        (i + 1) % n
                    } else {
                        (i + n - 1) % n
                    };
                    self.model.active = Some(self.model.spaces[j].id.clone());
                }
            }
            // ---- tabs
            "tab.new" => {
                let Some(focus) = Self::focus(a) else {
                    return self.fail("tab.new focus is true or false");
                };
                let name = Self::arg(a, "name").unwrap_or_default();
                let r = match Self::owned(a, "mod") {
                    Some(m) => self.new_mod_tab(
                        Self::owned(a, "space"),
                        name,
                        m,
                        a.get("props").cloned().unwrap_or(Value::Null),
                        focus,
                    ),
                    // A person's new tab with no space open starts one, as space.new does.
                    None if person
                        && a.get("space").is_none()
                        && self.model.active_space().is_none() =>
                    {
                        self.new_space(
                            "",
                            Self::owned(a, "folder"),
                            Some(name),
                            Self::argv(a),
                            Self::arg(a, "task"),
                            None,
                            focus,
                            window,
                        )
                    }
                    None => self.new_tab(
                        Self::owned(a, "space"),
                        name,
                        Self::owned(a, "folder"),
                        Self::argv(a),
                        Self::arg(a, "task"),
                        focus,
                        window,
                    ),
                };
                self.answer(r);
            }
            "tab.close" => {
                let Some(id) = Self::owned(a, "id").or(active_ctx) else {
                    return self.fail("no tab to close");
                };
                let Some(p) = self.model.space_of(&id) else {
                    return self.fail(format!("no tab {id:?}"));
                };
                // The last tab takes its space with it: ask like closing the space.
                if p.tabs.len() == 1 {
                    let mut args = json!({ "id": p.id });
                    args["confirmed"] = a.get("confirmed").cloned().unwrap_or(Value::Null);
                    return self.dispatch("space.close", &args, person, window, cx);
                }
                let (addrs, _) = self.model.remove_tab(&id);
                self.close_terminals(addrs, cx);
            }
            "tab.rename" => {
                let Some(id) = Self::owned(a, "id").or(active_ctx) else {
                    return self.fail("no tab to rename");
                };
                let Some(name) = Self::arg(a, "name") else {
                    return self.fail("tab.rename needs name (empty: its number)");
                };
                let Some(c) = self.model.tab_mut(&id) else {
                    return self.fail(format!("no tab {id:?}"));
                };
                c.name = name.trim().to_owned();
            }
            "tab.move" => {
                let Some(id) = Self::owned(a, "id").or(active_ctx) else {
                    return self.fail("no tab");
                };
                let moved = match (
                    a.get("index").and_then(Value::as_u64),
                    a.get("by").and_then(Value::as_i64),
                ) {
                    (Some(i), None) => self.model.move_tab(&id, i as usize),
                    (None, Some(by)) => self.model.shift_tab(&id, by),
                    _ => return self.fail("tab.move needs index or by"),
                };
                if !moved {
                    return self.fail(format!("no tab {id:?}"));
                }
            }
            "pane.rename" => {
                let Some(pane) = Self::owned(a, "pane").or_else(|| self.model.focused_pane())
                else {
                    return self.fail("no pane to rename");
                };
                let Some(name) = Self::arg(a, "name") else {
                    return self.fail("pane.rename needs name (empty: unnamed)");
                };
                let tab = self.model.tab_of(&pane).map(|c| c.id.clone());
                let Some(node) = tab
                    .and_then(|t| self.model.tab_mut(&t))
                    .and_then(|c| c.root.find_mut(&pane))
                    .filter(|n| n.is_pane())
                else {
                    return self.fail(format!("no pane {pane:?}"));
                };
                let name = name.trim();
                node.title = (!name.is_empty()).then(|| name.to_owned());
            }
            "tab.settle" | "tab.unsettle" => {
                let Some(id) = Self::owned(a, "id").or(active_ctx) else {
                    return self.fail("no tab");
                };
                let found = if name == "tab.settle" {
                    self.model.settle(&id, model::now_ms())
                } else {
                    self.model.tab(&id).is_some() && {
                        self.model.unsettle(&id);
                        true
                    }
                };
                if !found {
                    return self.fail(format!("no tab {id:?}"));
                }
            }
            "tab.select" => {
                // By position among the tabs the lists show (settled ones are put away).
                let id = Self::owned(a, "id").or_else(|| {
                    let i = a.get("index").and_then(Value::as_u64)? as usize;
                    self.model
                        .active_space()?
                        .tabs
                        .iter()
                        .filter(|c| c.settled.is_none())
                        .nth(i.checked_sub(1)?)
                        .map(|c| c.id.clone())
                });
                if !id.is_some_and(|id| self.model.select_tab(&id)) {
                    return self.fail("no such tab");
                }
            }
            "tab.next" | "tab.prev" => {
                if let Some(p) = self.model.active_space()
                    && let Some(i) = active_ctx
                        .as_ref()
                        .and_then(|c| p.tabs.iter().position(|x| x.id == *c))
                {
                    let n = p.tabs.len();
                    let step = |k: usize| {
                        if name == "tab.next" {
                            (i + k) % n
                        } else {
                            (i + n * k - k) % n
                        }
                    };
                    if let Some(id) = (1..n)
                        .map(|k| &p.tabs[step(k)])
                        .find(|c| c.settled.is_none())
                        .map(|c| c.id.clone())
                    {
                        self.model.select_tab(&id);
                    }
                }
            }
            // ---- panes
            "pane.split" => {
                let axis = match Self::arg(a, "direction") {
                    Some("right") => Axis::Row,
                    Some("down") => Axis::Column,
                    other => {
                        return self.fail(format!(
                            "pane.split direction is \"right\" or \"down\", not {other:?}"
                        ));
                    }
                };
                let r = match Self::owned(a, "mod") {
                    Some(name) => self.split_mod(
                        Self::owned(a, "pane"),
                        axis,
                        name,
                        a.get("props").cloned().unwrap_or(Value::Null),
                    ),
                    None => self.split(Self::owned(a, "pane"), axis, Self::argv(a), None, window),
                };
                self.answer(r);
            }
            "pane.close" => {
                let Some(pane) = Self::owned(a, "pane").or_else(|| self.model.focused_pane())
                else {
                    return self.fail("no pane to close");
                };
                let Some(c) = self.model.tab_of(&pane) else {
                    return self.fail(format!("no pane {pane:?}"));
                };
                if c.root.find(&pane).is_some_and(|n| !n.closable()) {
                    return;
                }
                if c.root.panes().len() == 1 {
                    let id = c.id.clone();
                    return self.dispatch("tab.close", &json!({ "id": id }), person, window, cx);
                }
                let addr = self.model.address_of(&pane);
                self.model.remove_pane(&pane);
                self.close_terminals(addr.into_iter().collect(), cx);
            }
            "pane.zoom" => {
                if let Some(pane) = Self::owned(a, "pane").or_else(|| self.model.focused_pane()) {
                    self.model.toggle_zoom(&pane);
                }
            }
            "pane.focus" => {
                if Self::arg(a, "pane").is_none()
                    && let Some(terminal) = Self::arg(a, "terminal")
                    && let Some(block) = self
                        .shown_chrome()
                        .visible_blocks()
                        .into_iter()
                        .find(|n| n.terminal() == Some(terminal))
                {
                    let id = block.id.clone();
                    self.focused_block = None;
                    self.focused_pane = Some(id.clone());
                    self.synced_model_pane = self.model.focused_pane();
                    if !self.overlays.iter().any(|o| o.kind.modal_keys())
                        && let Some(f) = self.pane_focus(&id, cx)
                    {
                        f.focus(window, cx);
                    }
                    self.publish(cx);
                    cx.notify();
                    return;
                }
                let pane = Self::owned(a, "pane")
                    .or_else(|| Self::arg(a, "terminal").and_then(|t| self.model.pane_of(t)));
                let Some(p) = pane.filter(|p| self.model.tab_of(p).is_some()) else {
                    return self.fail("no such pane");
                };
                self.focused_block = None;
                self.model.focus_pane(&p);
                self.focused_pane = None;
                self.agent = self.model.address_of(&p);
                self.swapped.remove(&p);
            }
            "pane.go" => {
                let dir = Self::arg(a, "direction").unwrap_or_default();
                if !matches!(dir, "left" | "right" | "up" | "down") {
                    return self.fail(format!(
                        "{name} direction is left, right, up or down, not {dir:?}"
                    ));
                }
                return self.go(dir, window, cx);
            }
            "pane.resize" => {
                let dir = Self::owned(a, "direction").unwrap_or_default();
                let amount = a.get("px").and_then(Value::as_f64).unwrap_or(40.0) as f32;
                let Some(pane) = Self::owned(a, "pane").or_else(|| self.model.focused_pane())
                else {
                    return self.fail("no pane to resize");
                };
                if let Err(e) = self.resize_pane(&pane, &dir, amount) {
                    return self.fail(e);
                }
                self.save();
            }
            "pane.swap" => {
                let by = match swap_by(a) {
                    Ok(by) => by,
                    Err(e) => return self.fail(e),
                };
                let explicit = Self::arg(a, "pane").is_some();
                let pane = Self::owned(a, "pane").or_else(|| self.model.focused_pane());
                let r = match (by, pane) {
                    (SwapBy::Direction(dir), Some(pane)) => self.swap_pane(&pane, explicit, dir),
                    (SwapBy::Direction(_), None) => Ok(()),
                    (SwapBy::Target(target), Some(pane)) => self.model.swap_panes(&pane, target),
                    (SwapBy::Target(_), None) => Err("no pane to swap".into()),
                };
                if let Err(e) = r {
                    return self.fail(e);
                }
            }
            // ---- terminals
            "terminal.open" => {
                let argv = Self::argv(a);
                let r = match Self::arg(a, "place").unwrap_or("tab") {
                    "right" => self.split(None, Axis::Row, argv, Self::owned(a, "folder"), window),
                    "down" => {
                        self.split(None, Axis::Column, argv, Self::owned(a, "folder"), window)
                    }
                    _ => {
                        let name = Self::owned(a, "name")
                            .or_else(|| {
                                argv.as_ref()
                                    .and_then(|v| v.first())
                                    .map(|p| p.rsplit('/').next().unwrap_or(p).to_owned())
                            })
                            .unwrap_or_else(|| "shell".into());
                        self.new_tab(
                            None,
                            &name,
                            Self::owned(a, "folder"),
                            argv,
                            None,
                            true,
                            window,
                        )
                    }
                };
                self.answer(r);
            }
            "scratch.keep" => {
                let r = self.keep_scratch(window, cx);
                self.answer(r);
            }
            "terminal.keep" => {
                let r = self.keep_terminal(
                    Self::arg(a, "terminal").unwrap_or_default(),
                    Self::arg(a, "place").unwrap_or("tab"),
                    window,
                    cx,
                );
                self.answer(r);
            }
            "terminal.park" => {
                let r =
                    self.park_terminal(Self::arg(a, "terminal").unwrap_or_default(), window, cx);
                self.answer(r);
            }
            "terminal.right_click" => {
                let to = match Self::arg(a, "to") {
                    Some("program") => "program",
                    Some("menu") => "",
                    other => {
                        return self.fail(format!(
                            "terminal.right_click to is \"program\" or \"menu\", not {other:?}"
                        ));
                    }
                };
                let t = Self::owned(a, "terminal")
                    .or_else(|| self.focused_terminal(window, cx).map(|t| t.address.clone()));
                let Some(t) = t.filter(|t| self.live.contains_key(t)) else {
                    return self.fail("no such running terminal");
                };
                // Off the UI thread: a terminal on a slow machine answers late.
                let core = self.core.clone();
                let params = json!({ "terminal": t, "labels": { "herdr.right-click": to } });
                cx.background_executor()
                    .spawn(async move {
                        if let Err(e) = core.call("terminal.label", params) {
                            tracing::warn!("right-click label: {e:#}");
                        }
                    })
                    .detach();
            }
            "terminal.pin" => {
                let Some(pinned) = a.get("pinned").and_then(Value::as_bool) else {
                    return self.fail("terminal.pin pinned is true or false");
                };
                let t = Self::arg(a, "terminal").unwrap_or_default().to_owned();
                if !self.live.contains_key(&t) {
                    return self.fail(format!("no running terminal {t:?}"));
                }
                let core = self.core.clone();
                let params = json!({ "terminal": t, "labels": { "herdr.pinned": if pinned { "1" } else { "" } } });
                cx.background_executor()
                    .spawn(async move {
                        if let Err(e) = core.call("terminal.label", params) {
                            tracing::warn!("pin label: {e:#}");
                        }
                    })
                    .detach();
            }
            "terminal.kill" => {
                let t = Self::arg(a, "terminal").unwrap_or_default();
                if !self.live.contains_key(t) {
                    return self.fail(format!("no running terminal {t:?}"));
                }
                self.kill_tree(t, cx);
            }
            "terminal.peek" => {
                let t = Self::arg(a, "terminal").unwrap_or_default();
                if !self.live.contains_key(t) {
                    return self.fail(format!("no running terminal {t:?}"));
                }
                self.peek_terminal(t, window, cx);
            }
            "terminal.show" => {
                let pane = Self::owned(a, "pane").or_else(|| self.model.focused_pane());
                let target = Self::arg(a, "terminal")
                    .filter(|t| self.live.contains_key(*t))
                    .map(str::to_owned);
                if let Some(p) = pane {
                    match target {
                        // One with a pane of its own is shown there.
                        Some(t) if let Some(own) = self.model.pane_of(&t) => {
                            self.swapped.remove(&p);
                            self.model.focus_pane(&own);
                        }
                        Some(t) => {
                            self.swapped.insert(p.clone(), t);
                            self.model.focus_pane(&p);
                        }
                        None => {
                            self.swapped.remove(&p);
                        }
                    }
                    self.focused_pane = None;
                }
            }
            "terminal.send_key" => {
                let Some(keys) = Self::arg(a, "keys") else {
                    return self.fail("terminal.send_key keys must be a string");
                };
                let view = match Self::arg(a, "terminal") {
                    Some(address) => self.shown_terminal_view(address, window, cx),
                    None => self
                        .focused_terminal(window, cx)
                        .map(|t| t.view.clone())
                        .ok_or_else(|| "no focused terminal to send a key to".into()),
                };
                if let Err(error) =
                    view.and_then(|view| view.update(cx, |view, cx| view.send_key(keys, cx)))
                {
                    self.fail(error);
                }
                return;
            }
            "terminal.search" => {
                let Some(t) = self.focused_terminal(window, cx) else {
                    return self.fail("no focused terminal to search");
                };
                t.view.update(cx, |view, cx| view.open_search(window, cx));
                return;
            }
            "terminal.copy" | "terminal.paste" | "terminal.paste_image" => {
                if let Some(t) = self.focused_terminal(window, cx) {
                    t.view.update(cx, |v, cx| match name {
                        "terminal.paste" => v.paste(cx),
                        "terminal.paste_image" => v.paste_image(cx),
                        // A command, not a key: copy and leave the selection.
                        _ => {
                            let _ = v.copy(cx);
                        }
                    });
                }
                return;
            }
            "terminal.select_all" => {
                let view = match Self::owned(a, "terminal") {
                    Some(address) => self.shown_terminal_view(&address, window, cx),
                    None => self
                        .focused_terminal(window, cx)
                        .map(|t| t.view.clone())
                        .ok_or_else(|| "no focused terminal to select".into()),
                };
                match view {
                    Ok(view) => view.update(cx, |view, cx| view.select_all(cx)),
                    Err(error) => self.fail(error),
                }
                return;
            }
            "terminal.select" | "terminal.adjust_selection" | "terminal.clear_selection" => {
                let view = match Self::owned(a, "terminal") {
                    Some(address) => self.shown_terminal_view(&address, window, cx),
                    None => self
                        .focused_terminal(window, cx)
                        .map(|t| t.view.clone())
                        .ok_or_else(|| "no focused terminal to select".into()),
                };
                let result = view.and_then(|view| {
                    view.update(cx, |view, cx| view.selection_command(name, a, cx))
                });
                if let Err(error) = result {
                    return self.fail(error);
                }
            }
            "terminal.scroll" => {
                if let Err(error) = self.scroll_terminal(a, window, cx) {
                    self.fail(error);
                }
            }
            // ---- agents
            "agent.focus" => {
                let t = Self::arg(a, "terminal").unwrap_or_default().to_owned();
                if !self.live.contains_key(&t) {
                    return self.fail(format!("no running terminal {t:?}"));
                }
                self.focus_agent(&t);
            }
            "agent.next" | "agent.prev" => {
                let order = self.agent_order();
                if order.is_empty() {
                    return;
                }
                let current = self.shown_agent().map(|a| self.root_agent(&a));
                let n = order.len();
                let next = match current.and_then(|c| order.iter().position(|a| *a == c)) {
                    Some(i) if name == "agent.next" => (i + 1) % n,
                    Some(i) => (i + n - 1) % n,
                    None if name == "agent.next" => 0,
                    None => n - 1,
                };
                let addr = order[next].clone();
                self.focus_agent(&addr);
            }
            "agent.select" => {
                let Some(index) = a
                    .get("index")
                    .and_then(Value::as_u64)
                    .and_then(|i| i.checked_sub(1))
                else {
                    return self.fail("agent.select needs an index (1 = first)");
                };
                let Some(addr) = usize::try_from(index)
                    .ok()
                    .and_then(|i| self.agent_order().into_iter().nth(i))
                else {
                    return self.fail("no such agent");
                };
                self.focus_agent(&addr);
            }
            // ---- layout
            "layout.switch" => {
                self.switch_layout(Self::arg(a, "name"), window, cx);
                return;
            }
            "layout.clone" => {
                self.save();
                let name = Self::owned(a, "name").unwrap_or_else(|| self.layout_name.clone());
                let home = mods::app_dir();
                let to = match clone_destination(
                    &home,
                    &name,
                    Self::owned(a, "as"),
                    &self.person.layouts,
                ) {
                    Ok(to) => to,
                    Err(e) => return self.fail(format!("cannot clone layout: {e}")),
                };
                let had_choices = self.person.layouts[&name]
                    .as_object()
                    .is_some_and(|saved| !saved.is_empty());
                let warning = match clone_layout(&home, &name, &to) {
                    Ok(warning) => warning,
                    Err(e) => return self.fail(format!("cannot clone layout: {e}")),
                };
                self.watched.settings = None;
                self.reload_config(window, cx);
                if warning.is_some()
                    && let Some(layouts) = self.person.layouts.as_object_mut()
                {
                    layouts.remove(&to);
                }
                self.switch_layout(Some(&to), window, cx);
                if let Some(warning) = warning
                    && warning.has_choices.unwrap_or(had_choices)
                {
                    tracing::warn!(
                        "cannot copy layout options from {name} to {to}: {}",
                        warning.error
                    );
                    self.layout_notice("Layout options weren’t copied", "The duplicate starts with default options because settings.json could not be used.", window, cx);
                }
                return;
            }
            "mod.clone" => {
                let name = Self::arg(a, "name").unwrap_or_default();
                let to = Self::owned(a, "as").unwrap_or_else(|| format!("{name}-copy"));
                if let Err(e) = mods::clone_mod(name, &to) {
                    return self.fail(format!("cannot clone mod: {e}"));
                }
                self.sync_folders(window, cx);
            }
            "layout.set" if shipped_layouts().contains(&self.layout_name.as_str()) => {
                let n = match serde_json::from_value::<Node>(
                    a.get("layout").cloned().unwrap_or_default(),
                ) {
                    Ok(n) => n,
                    Err(e) => return self.fail(format!("layout: {e}")),
                };
                if layout_sync::without_clicks(&self.chrome, &n) != self.chrome {
                    return self.fail("Only supported click/look fields can change on Herdr's own layouts: clone one for other changes");
                }
                let mut state = layout_sync::State::between(&self.file_chrome, &n);
                if n.look.theme == self.chrome.look.theme {
                    state.theme = self.picked_theme.clone();
                }
                self.reset_divider_interaction();
                *self.chrome_mut() = self.file_chrome.clone();
                state.apply(self.chrome_mut());
                self.picked_theme = state.theme;
                self.apply_look(window, cx);
            }
            // A deliberate edit: the file becomes this tree, clicks start over.
            "layout.set" => {
                match serde_json::from_value::<Node>(a.get("layout").cloned().unwrap_or_default()) {
                    Ok(mut n) => {
                        fill_ids(&mut n, &mut self.model);
                        let text = layout_sync::text_of(&n);
                        if !write_atomic(&layout_path(&self.layout_name), &text) {
                            return self
                                .fail(format!("cannot write layouts/{}.json", self.layout_name));
                        }
                        if text != self.written_layout {
                            self.failed_link_enrollments.clear();
                        }
                        self.written_layout = text;
                        self.layout_file_ok = true;
                        self.reset_divider_interaction();
                        self.report_skipped_layout_options(&n);
                        self.file_chrome = n.clone();
                        *self.chrome_mut() = n;
                        self.picked_theme = None;
                        self.write_state(&layout_sync::State::default());
                        self.apply_look(window, cx);
                    }
                    Err(e) => return self.fail(format!("layout: {e}")),
                }
            }
            "layout.toggle" | "layout.show" | "layout.hide" => {
                let id = Self::arg(a, "id").unwrap_or_default();
                if let Some(mod_name) = self
                    .option_projection
                    .as_ref()
                    .and_then(|p| p.missing_mod(id))
                {
                    return self.fail(format!("{id:?} needs the mod {mod_name}"));
                }
                if self.option_binds(id, "hidden") {
                    return self.fail(format!(
                        "{id:?} visibility is set by a layout option in Settings → Look"
                    ));
                }
                let Some(n) = self.chrome_mut().find_mut(id) else {
                    return self.fail(format!("no node {id:?} in the shown layout"));
                };
                n.hidden = match name {
                    "layout.toggle" => !n.hidden,
                    "layout.show" => false,
                    _ => true,
                };
            }
            "layout.resize" => {
                let id = Self::arg(a, "id").unwrap_or_default();
                if self.option_binds(id, "size") {
                    return self.fail(format!(
                        "{id:?} size is set by a layout option in Settings → Look"
                    ));
                }
                let Some(n) = self.find_node_mut(id) else {
                    return self.fail(format!("no node {id:?}"));
                };
                if let Some(px) = a.get("px").and_then(Value::as_f64) {
                    n.size = Some(Span::Px { px: px as f32 });
                } else if let Some(w) = a.get("weight").and_then(Value::as_f64) {
                    n.size = Some(Span::Weight { weight: w as f32 });
                }
            }
            "layout.reset" => {
                let name = Self::owned(a, "name").unwrap_or_else(|| self.layout_name.clone());
                let Some((_, text)) = LAYOUTS.iter().find(|(n, _)| *n == name) else {
                    return self.fail(format!("{name:?} isn't a layout Herdr ships"));
                };
                // Theirs is kept under a name nothing else has (never over an older one).
                if layout_path(&name).exists() {
                    if let Err(e) =
                        std::fs::rename(layout_path(&name), aside(&layout_path(&name), "old"))
                    {
                        return self.fail(format!("cannot set layouts/{name}.json aside: {e}"));
                    }
                }
                if !write_atomic(&layout_path(&name), text) {
                    return self.fail(format!("cannot write layouts/{name}.json"));
                }
                let _ = std::fs::remove_file(state_path(&name));
                if name == self.layout_name {
                    self.load_layout(&name);
                    self.apply_look(window, cx);
                }
            }
            "layout.select" => {
                let (s, ch) = (
                    Self::arg(a, "stack").unwrap_or_default(),
                    Self::arg(a, "child").unwrap_or_default(),
                );
                if !self.chrome_mut().select(s, ch) {
                    return self.fail(format!("no stack {s:?} with a child {ch:?}"));
                }
            }
            "mod.open" => {
                let name = Self::arg(a, "name").unwrap_or_default();
                let Some(f) = self.view_mod(name) else {
                    return self.fail(format!("no mod folder {name:?}"));
                };
                let mut spec = mod_overlay(&f.dir);
                spec["mod"] = json!(name);
                // One popup per mod: running mod.open again toggles it, like app.settings.
                let id = format!("mod-{name}");
                if self.overlays.iter().any(|o| o.id == id) {
                    self.close_overlay(&id, window, cx);
                } else {
                    self.open_overlay(id, spec, window, cx);
                }
            }
            "overlay.close" => {
                let id = Self::owned(a, "id").or_else(|| {
                    self.overlays
                        .iter()
                        .rev()
                        .find(|o| o.kind.modal_keys())
                        .map(|o| o.id.clone())
                });
                if let Some(id) = id {
                    self.close_overlay(&id, window, cx);
                }
                return;
            }
            // ---- the app
            "app.welcome" => {
                self.open_welcome(window, cx);
                return;
            }
            "app.whats_new" => {
                self.open_whats_new(true, window, cx);
                return;
            }
            "app.palette" => {
                // Once: a second press closes the palette instead of stacking another.
                if self.overlays.iter().any(|o| o.id == "palette") {
                    self.close_overlay("palette", window, cx);
                } else {
                    let spec = json!({ "mod": "frame-palette", "kind": "popup", "at": "top", "offset": 60, "width": 620, "height": 0.85 });
                    self.open_overlay("palette".into(), spec, window, cx);
                }
                return;
            }
            "app.feedback" => {
                let from = Self::owned(a, "from").unwrap_or_else(|| "person".into());
                if !matches!(from.as_str(), "person" | "agent") {
                    return self.fail("from must be person or agent");
                }
                // A window, not a dialog: the app stays usable behind it (copy an error, paste it in).
                let spec = json!({ "mod": "frame-feedback", "kind": "window", "key": "feedback", "width": 680,
                    "props": { "message": Self::owned(a, "message").unwrap_or_default(), "from": from, "layout": self.layout_name } });
                self.open_overlay(mods::new_overlay_id(), spec, window, cx);
                return;
            }
            "app.settings" => {
                // Once: a second press doesn't stack another; asking for a section opens it there.
                let section = Self::owned(a, "section");
                let open = self.overlays.iter().any(|o| o.id == "settings");
                if open && section.is_some() {
                    self.close_overlay("settings", window, cx);
                }
                if !open || section.is_some() {
                    let spec = json!({ "mod": "frame-settings", "kind": "dialog", "width": 880, "props": { "section": section } });
                    self.open_overlay("settings".into(), spec, window, cx);
                }
                return;
            }
            "app.check_updates" => crate::update::check_now(),
            "app.update_core" => {
                if crate::update::core().ready.is_none() && crate::update::core().error.is_none() {
                    return self.fail("herdr-core is up to date");
                }
                crate::update::update_core();
            }
            "app.help" => {
                if self.overlays.iter().any(|o| o.id == "help") {
                    self.close_overlay("help", window, cx);
                } else {
                    let spec =
                        json!({ "mod": "help", "kind": "dialog", "width": 640, "height": 520 });
                    self.open_overlay("help".into(), spec, window, cx);
                }
                return;
            }
            "app.reset" => self.reset(window, cx),
            "app.theme" => {
                let name = Self::arg(a, "name").unwrap_or_default().to_owned();
                if !settings::theme_exists(&name) {
                    return self.fail(format!("no theme {name:?}"));
                }
                // A layout is a look: the theme goes on the shown layout's root,
                // as its light or its dark half (the other half stays).
                let current = crate::layout::ThemeChoice::Pair {
                    light: settings::get().theme_light.clone(),
                    dark: settings::get().theme_dark.clone(),
                };
                self.chrome_mut().look.theme = Some(with_theme(Some(current), name));
                self.picked_theme = self.chrome.look.theme.clone();
                self.save();
                self.apply_look(window, cx);
            }
            "app.zoom_in" | "app.zoom_out" | "app.zoom_reset" => {
                let zoom = settings::next_zoom(match name {
                    "app.zoom_in" => 1,
                    "app.zoom_out" => -1,
                    _ => 0,
                });
                self.write_person(|p| p.zoom = zoom, window, cx);
            }
            "app.quit" => cx.quit(),
            "app.toggle" => return self.toggle(window, cx),
            "app.update" => {
                match crate::update::apply() {
                    Ok(true) => {}
                    Ok(false) => return self.fail("no update is ready yet"),
                    Err(error) => {
                        let reason = format!("Couldn't replace Herdr's files: {error}.");
                        return self.fail(if cfg!(windows) { format!("Close Herdr's terminals (or restart Windows) and try again. {reason}") } else { reason });
                    }
                }
                self.drain_documents(window, cx);
                let _ = crate::update::relaunch();
                cx.quit();
            }
            "window.close" | "window.minimize" | "window.maximize" => {
                return self.window_command(name, window, cx);
            }
            "window.see_through" => {
                self.see_through = !self.see_through;
                self.apply_look(window, cx);
            }
            // Hiding apps is macOS's (bound natively there).
            "app.hide" | "app.hide_others" | "app.show_all" => return,
            other => {
                tracing::warn!("command {other:?} is listed but not handled");
                return;
            }
        }
        self.sync(window, cx);
    }

    fn find_node_mut(&mut self, id: &str) -> Option<&mut Node> {
        if self.chrome.find(id).is_some() {
            return self.chrome_mut().find_mut(id);
        }
        self.model
            .spaces
            .iter_mut()
            .flat_map(|p| p.tabs.iter_mut())
            .find_map(|c| c.root.find_mut(id))
    }

    /// The nearest visible pane, also considering focusable mods for `pane.go`.
    fn neighbor(&self, from: &str, dir: &str, use_history: bool) -> Option<String> {
        let bounds = self.bounds.borrow();
        let cur = *bounds.get(from)?;
        let mut candidates: Vec<String> = self
            .model
            .active_tab()
            .into_iter()
            .flat_map(|c| {
                c.shown()
                    .visible_blocks()
                    .into_iter()
                    .filter(|n| n.is_pane())
                    .map(|n| n.id.clone())
            })
            .collect();
        if use_history {
            candidates.extend(
                self.shown_chrome()
                    .visible_blocks()
                    .into_iter()
                    .filter(|n| self.focusable(&n.id))
                    .map(|n| n.id.clone()),
            );
        }
        let candidates = candidates
            .into_iter()
            .filter(|id| id != from)
            .filter_map(|id| Some((id.clone(), *bounds.get(&id)?)));
        nearest(
            cur,
            dir,
            candidates,
            if use_history { &self.pane_history } else { &[] },
        )
    }

    /// `pane.go`: the nearest pane or focusable mod.
    fn go(&mut self, dir: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(from) = self
            .focused_block
            .clone()
            .or_else(|| self.model.focused_pane())
        else {
            return;
        };
        let to = self
            .model
            .active_tab()
            .filter(|tab| tab.zoomed.as_deref() == Some(from.as_str()))
            .and_then(|tab| self.unzoomed_neighbor(tab, &from, dir))
            .or_else(|| self.neighbor(&from, dir, true));
        let Some(to) = to else { return };
        if self.focusable(&to) {
            return self.focus_block(&to, window, cx);
        }
        self.focused_block = None;
        self.model.focus_pane(&to);
        self.focused_pane = None;
        self.sync(window, cx);
    }

    /// Until the mod takes the keyboard, the window holds the keys.
    fn focus_block(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.model.tab_of(id).is_some() {
            self.model.focus_pane(id);
            self.focused_pane = None;
        }
        self.focused_block = Some(id.to_owned());
        self.sync(window, cx);
        if !self.overlays.iter().any(|o| o.kind.modal_keys()) {
            self.focus.focus(window, cx);
            self.hand_keyboard();
        }
    }

    /// Its copy gets `focus` from `nextCommand()`.
    fn hand_keyboard(&self) {
        if let Some(copy) = self.focused_block.as_ref().and_then(|b| self.copies.get(b)) {
            mods::send_command_to(copy.id, "focus");
        }
    }

    /// A mod block on screen: in the layout, or a mod pane of the shown tab.
    fn mod_block_shown(&self, id: &str) -> bool {
        self.copies.contains_key(id)
            && (self
                .shown_chrome()
                .visible_blocks()
                .iter()
                .any(|n| n.id == id && matches!(n.content(), Some(Content::Mod { .. })))
                || self
                    .model
                    .active_tab()
                    .is_some_and(|t| t.shown().visible_blocks().iter().any(|n| n.id == id)))
    }

    /// Its mod.json says `"focusable": true` (`go` asks only of visible blocks).
    fn focusable(&self, id: &str) -> bool {
        self.copies
            .get(id)
            .and_then(|c| self.view_mod(&c.inst.name))
            .is_some_and(|f| f.hint.focusable)
    }

    /// Moves the divider nearest a pane along `dir`'s axis, as a mouse drag would.
    /// The border moves in `dir` whichever side of it the pane is on (like tmux).
    fn resize_pane(&mut self, pane: &str, dir: &str, amount: f32) -> Result<(), String> {
        let (axis, sign) = match dir {
            "left" => (Axis::Row, -1.0),
            "right" => (Axis::Row, 1.0),
            "up" => (Axis::Column, -1.0),
            "down" => (Axis::Column, 1.0),
            _ => {
                return Err(format!(
                    "direction must be left, right, up or down, not {dir:?}"
                ));
            }
        };
        let found = {
            let tab = self
                .model
                .tab_of(pane)
                .ok_or_else(|| format!("no pane {pane:?}"))?;
            // Measurements of a tab not drawn now are stale (or missing).
            if !self.shows_tab() || self.model.active_tab().map(|t| &t.id) != Some(&tab.id) {
                return Err("that pane isn't on screen".into());
            }
            if !tab
                .shown()
                .visible_blocks()
                .iter()
                .any(|node| node.id == pane && node.is_pane())
            {
                return Err("that pane isn't on screen".into());
            }
            if tab.zoomed.is_some() {
                return Ok(());
            }
            let root = &tab.root;
            let path = root
                .path_to(pane)
                .ok_or_else(|| format!("no pane {pane:?}"))?;
            let mut found = None;
            for i in (0..path.len().saturating_sub(1)).rev() {
                let Some(node) = root.find(&path[i]) else {
                    continue;
                };
                if node.axis() != Some(axis) || !node.resizable() {
                    continue;
                }
                let shown: Vec<&Node> = node.children().iter().filter(|c| !c.hidden).collect();
                if shown.len() < 2 {
                    continue;
                }
                let Some(idx) = shown.iter().position(|c| c.id == path[i + 1]) else {
                    continue;
                };
                let index = if sign > 0.0 {
                    if idx + 1 < shown.len() { idx } else { idx - 1 }
                } else if idx > 0 {
                    idx - 1
                } else {
                    idx
                };
                found = Some((node.id.clone(), index, shown[index].id.clone()));
                break;
            }
            found
        };
        // Nothing split that way: a no-op, like a keyboard resize in a terminal multiplexer.
        let Some((container, index, a_id)) = found else {
            return Ok(());
        };
        let b = self
            .bounds
            .borrow()
            .get(&a_id)
            .copied()
            .ok_or("that pane isn't on screen")?;
        let delta = px(sign * amount * settings::zoom());
        let pos = match axis {
            Axis::Row => point(b.right() + delta, b.top()),
            Axis::Column => point(b.left(), b.bottom() + delta),
        };
        self.drag = Some(Drag {
            container,
            index,
            axis,
        });
        self.drag_to(pos);
        self.drag = None;
        Ok(())
    }

    fn swap_pane(&mut self, from: &str, explicit: bool, dir: &str) -> Result<(), String> {
        let neighbor = self.neighbor(from, dir, false);
        swap_with_neighbor(&mut self.model, from, explicit, neighbor)
    }

    // ---- overlays ----------------------------------------------------------

    fn confirm(
        &mut self,
        title: &str,
        detail: &str,
        command: &str,
        args: Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let spec = json!({ "mod": "confirm", "kind": "dialog", "width": 380,
            "props": { "title": title, "detail": detail, "command": { "name": command, "args": args } } });
        self.open_overlay(mods::new_overlay_id(), spec, window, cx);
    }

    #[allow(clippy::too_many_arguments)]
    fn open_menu(
        &mut self,
        tab: &str,
        target: Value,
        at: Option<Point<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(p) = at {
            self.pointer = p;
        }
        let requested = self.chrome.terminal_menu.as_deref().unwrap_or("menu");
        let name = if self.view_mod(requested).is_some() {
            requested
        } else {
            tracing::warn!(
                mod_name = requested,
                "terminal menu mod not found; using menu"
            );
            "menu"
        };
        let defaults = self
            .view_mod(name)
            .map(|f| mod_overlay(&f.dir))
            .unwrap_or_else(|| json!({}));
        let spec = terminal_menu_spec(name, &defaults, tab, target);
        self.open_overlay(mods::new_overlay_id(), spec, window, cx);
    }

    /// The layout's notification mod (`"toast"` on the root), else the shipped `toast`.
    fn toast_mod(&self) -> &str {
        let requested = self.chrome.toast.as_deref().unwrap_or("toast");
        if self.view_mod(requested).is_some() {
            requested
        } else {
            tracing::warn!(mod_name = requested, "toast mod not found; using toast");
            "toast"
        }
    }

    fn error_notice(
        &mut self,
        title: &str,
        body: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let spec =
            json!({"kind":"toast", "notification":{"title":title, "body":body, "level":"error"}});
        self.open_overlay(mods::new_overlay_id(), spec, window, cx);
    }

    fn open_overlay(
        &mut self,
        id: String,
        spec: Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let kind = match spec.get("kind").and_then(Value::as_str) {
            Some("popup") => OverlayKind::Popup,
            Some("toast") => OverlayKind::Toast,
            Some("window") => OverlayKind::Window,
            _ => OverlayKind::Dialog,
        };
        let key = spec
            .get("key")
            .and_then(Value::as_str)
            .filter(|k| !k.is_empty() && kind == OverlayKind::Window)
            .map(str::to_owned);
        // One window per name: opening it again replaces it, in its place.
        let mut place = key.as_deref().and_then(movable::place_of);
        if let Some(k) = &key
            && let Some(old) = self
                .overlays
                .iter()
                .find(|o| o.key.as_ref() == Some(k))
                .map(|o| (o.id.clone(), o.place))
        {
            place = old.1.or(place);
            self.remove_overlay(&old.0, window, cx);
        }
        let layout = spec
            .get("layout")
            .filter(|_| kind != OverlayKind::Toast)
            .and_then(|l| match serde_json::from_value::<Node>(l.clone()) {
                Ok(n) => Some(overlay_layout(n, &id)),
                Err(e) => {
                    tracing::warn!("overlay layout: {e}");
                    None
                }
            });
        let (name, mut props) = if kind == OverlayKind::Toast {
            (
                self.toast_mod().to_owned(),
                spec.get("notification").cloned().unwrap_or(Value::Null),
            )
        } else {
            (
                spec.get("mod")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                spec.get("props").cloned().unwrap_or(json!({})),
            )
        };
        if !props.is_object() {
            props = json!({});
        }
        props["overlay"] = json!(id);
        let num = |k: &str, d: f32| spec.get(k).and_then(Value::as_f64).map_or(d, |v| v as f32);
        let bundled_toast = kind == OverlayKind::Toast && name == "toast";
        let fit_toast = bundled_toast && spec.get("height").and_then(Value::as_f64).is_none();
        if bundled_toast {
            props["fitHeight"] = json!(fit_toast);
        }
        let size = match kind {
            OverlayKind::Toast => size(340.0, if fit_toast { 0.85 } else { num("height", 72.0) }),
            // No size: as big as its content (0 = unset).
            OverlayKind::Window => size(num("width", 0.0), num("height", 0.0)),
            // No height: as tall as the content, up to most of the window.
            _ => size(num("width", 420.0), num("height", 0.85)),
        };
        let at = match spec.get("at") {
            Some(v) if v.get("x").is_some() => point(px(num_in(v, "x")), px(num_in(v, "y"))),
            _ => self.pointer,
        };
        let top =
            (spec.get("at").and_then(Value::as_str) == Some("top")).then(|| num("offset", 0.0));
        let fit = fit_toast
            || (layout.is_none()
                && (kind == OverlayKind::Popup
                    || (matches!(kind, OverlayKind::Dialog | OverlayKind::Window)
                        && spec.get("height").is_none())));
        if kind == OverlayKind::Window
            && place.is_none()
            && spec.get("at").is_some_and(|v| v.get("x").is_some())
        {
            place = Some(at);
        }
        let timeout = props.get("timeout").and_then(Value::as_f64).unwrap_or(
            match props.get("level").and_then(Value::as_str) {
                Some("error" | "warning") => 8000.0,
                _ => 5000.0,
            },
        );
        let slot = format!("overlay:{id}");
        // The frame takes the keyboard first, so a mod that focuses itself while loading wins.
        let focus = cx.focus_handle();
        if kind.modal_keys() {
            focus.focus(window, cx);
        }
        if layout.is_none() {
            let copy = self.load(Instance { name, props }, window, cx);
            // Popups (menus) are as tall as what's in them; `height` is the most.
            if fit && let Some(root) = &copy.root {
                root.update(cx, |r, cx| r.set_fit_content(true, cx));
            }
            self.copies.insert(slot.clone(), copy);
        }
        let first_term = layout.as_ref().and_then(|l| {
            l.visible_blocks()
                .into_iter()
                .find(|n| matches!(n.content(), Some(Content::Terminal { .. })))
                .map(|n| n.id.clone())
        });
        let has_layout = layout.is_some();
        self.overlays.push(Overlay {
            id,
            kind,
            slot,
            at,
            size,
            expires: (kind == OverlayKind::Toast)
                .then(|| Instant::now() + Duration::from_millis(timeout as u64)),
            focus,
            layout,
            top,
            fit,
            modal: spec.get("modal").and_then(Value::as_bool).unwrap_or(false),
            bare: spec.get("frame").and_then(Value::as_str) == Some("none"),
            place,
            key: key.clone(),
            frame: spec
                .get("mod")
                .and_then(Value::as_str)
                .is_some_and(|m| m.starts_with("frame-")),
        });
        if let Some(k) = &key {
            if spec.get("keep").and_then(Value::as_bool) == Some(true) {
                movable::keep(&self.layout_name, k, &spec);
            } else {
                movable::forget(&self.layout_name, k);
            }
        }
        if kind == OverlayKind::Toast {
            self.toast_scroll.set_offset(Point::default());
        }
        if has_layout {
            self.sync(window, cx);
            if kind.modal_keys()
                && let Some(t) = first_term.and_then(|b| self.terms.get(&b))
            {
                t.focus.focus(window, cx);
            }
        } else {
            self.publish_shown_copies();
        }
        cx.notify();
    }

    fn peek_terminal(&mut self, address: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.close_overlay("terminal-peek", window, cx);
        self.open_overlay("terminal-peek".into(), json!({
            "kind": "dialog",
            "width": 0.8,
            "height": 0.8,
            "layout": {
                "type": "column",
                "children": [
                    { "type": "block", "size": { "px": 34 }, "content": { "mod": "peek", "props": { "terminal": address } } },
                    { "type": "block", "content": { "terminal": address } }
                ]
            }
        }), window, cx);
    }

    /// Which copies are on screen, for `<mod>.<command>` (`mods::send_command`).
    fn publish_shown_copies(&self) {
        let (_, shown) = self.visible();
        mods::set_shown_copies(
            shown
                .iter()
                .filter_map(|(s, i)| self.copies.get(s).filter(|c| c.inst == *i))
                .map(|c| c.id)
                .collect(),
        );
    }

    /// Closes an overlay; a kept window stays closed on the next start too.
    fn close_overlay(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if id == "core-update-error" {
            self.core_update_error_dismissed = crate::update::core().error;
            cx.notify();
            return;
        }
        if let Some(k) = self
            .overlays
            .iter()
            .find(|o| o.id == id)
            .and_then(|o| o.key.clone())
        {
            movable::forget(&self.layout_name, &k);
        }
        self.remove_overlay(id, window, cx);
    }

    fn remove_overlay(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(i) = self.overlays.iter().position(|o| o.id == id) {
            let o = self.overlays.remove(i);
            if self.win_drag.as_ref().is_some_and(|d| d.id == o.id) {
                self.win_drag = None;
            }
            self.bounds.borrow_mut().remove(&o.slot);
            self.remove_copy(&o.slot, window, cx);
            if o.layout.is_some() {
                self.sync(window, cx);
            } else {
                self.publish_shown_copies();
            }
            // The keyboard never ends up nowhere: back to a dialog still open,
            // else the pane, else the window (where the app's keys work). A
            // window in the background had none to give back (one that had it:
            // `restore_focus` runs on its own when its focus goes).
            if o.kind.modal_keys() {
                self.restore_focus(window, cx);
            }
            cx.notify();
        }
    }

    /// The escape hatch: set the files aside and go back to the default screen.
    fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let layout = format!("layouts/{}.json", self.layout_name);
        for name in [layout.as_str(), "keys.json"] {
            if file(name).exists() {
                let _ = std::fs::rename(file(name), aside(&file(name), "reset"));
            }
        }
        let _ = std::fs::remove_file(state_path(&self.layout_name));
        tracing::warn!("escape hatch: {layout} and keys.json set aside as *.reset-<time>");
        self.watched.keys = None;
        install_layouts();
        self.drop_layout_copies(window, cx);
        self.load_layout("main");
        self.apply_look(window, cx);
        self.focused_pane = None;
        self.agent_focused = None;
        let ids: Vec<String> = self.overlays.iter().map(|o| o.id.clone()).collect();
        for id in ids {
            self.close_overlay(&id, window, cx);
        }
        self.show_layout_notes(window, cx);
        self.reload_config(window, cx);
    }

    fn handle(&mut self, req: Request, window: &mut Window, cx: &mut Context<Self>) {
        match req {
            Request::Run { name, args } => self.run(&name, args, window, cx),
            Request::OpenOverlay { id, spec } => self.open_overlay(id, spec, window, cx),
            Request::CloseOverlay { id } => self.close_overlay(&id, window, cx),
            Request::SetWindowTitle(title) => {
                window.set_window_title(title.as_deref().unwrap_or("Herdr"))
            }
            Request::SetBadge(text) => crate::badge::set(text.as_deref()),
            Request::Refresh => self.refresh_mods(cx),
            Request::Control { cmd, reply } => {
                let _ = reply.send(self.control(cmd, window, cx));
            }
        }
    }

    /// `app.toggle`: the quick terminal drops down or goes up; else the app
    /// hides or comes to the front.
    fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if crate::scratch::on() {
            crate::scratch::toggle(self.core.clone(), cx);
        } else if crate::quick::on() {
            crate::quick::toggle(cx);
        } else if window.is_window_active() {
            // Only macOS hides an app; elsewhere `hide` does nothing.
            if cfg!(target_os = "macos") {
                cx.hide();
            } else {
                window.minimize_window();
            }
        } else {
            cx.activate(true);
            window.activate_window();
        }
    }

    fn control(&mut self, cmd: Value, window: &mut Window, cx: &mut Context<Self>) -> Value {
        if let Some(name) = cmd.get("do").and_then(Value::as_str) {
            let args = cmd.get("args").cloned().unwrap_or(Value::Null);
            return self.run_as(name, args, false, window, cx);
        }
        if cmd.get("commands").is_some() {
            return crate::commands::listing();
        }
        // Herdr was launched again: this window comes to the front instead.
        if cmd.get("raise").is_some() {
            if crate::quick::on() {
                crate::quick::show(cx);
            } else {
                cx.activate(true);
                window.activate_window();
            }
            return json!({ "ok": true });
        }
        if cmd.get("ls").is_some() {
            return self.world();
        }
        if cmd.get("status").is_some() {
            let round = |v: f32| (v as f64 * 100.0).round() / 100.0;
            let errors: Vec<String> =
                ["settings", "keys", "layout", "programs"]
                    .iter()
                    .filter_map(|w| std::fs::read_to_string(file(&format!("{w}.error"))).ok())
                    .chain(self.copies.values().filter_map(|c| {
                        Some(format!("mod {}: {}", c.inst.name, c.error.as_ref()?))
                    }))
                    .chain(self.folders.iter().filter_map(|(id, f)| {
                        Some(format!("mod {id}: {}", f.manifest_error.as_ref()?))
                    }))
                    .chain(
                        self.link_errors
                            .iter()
                            .map(|(id, err)| format!("mod {id}: link.js: {err}")),
                    )
                    .chain(self.documents.iter().filter_map(|(m, s)| {
                        s.error.as_ref().map(|e| {
                            format!("layout {}: {e}", if m.is_empty() { "local" } else { m })
                        })
                    }))
                    .collect();
            return json!({
                "zoom": round(settings::zoom()),
                "font_size": round(settings::font_size()),
                "ui_font_size": round(settings::ui_font_size()),
                "space": self.model.active,
                "tab": self.model.active_tab().map(|c| c.id.clone()),
                "focused_pane": self.focused_pane,
                "layout": self.layout_name,
                "agent": self.shown_agent(),
                "floats": self.float_status(),
                "overlays": self.overlays.iter().map(|o| match &o.layout {
                    Some(_) => Some("layout".to_owned()),
                    None => self.copies.get(&o.slot).map(|c| c.inst.name.clone()),
                }).collect::<Vec<_>>(),
                "errors": errors,
            });
        }
        json!({ "error": "expected { do }, { ls }, { commands } or { status }" })
    }

    /// Spaces, their tabs and terminals, for `herdr-app ls`. Sub-agents are listed
    /// under the terminal that started them.
    fn world(&self) -> Value {
        let m = &self.model;
        let children = |addr: &str| -> Vec<String> {
            let mut out: Vec<String> = self
                .live
                .iter()
                .filter(|(_, r)| r.get("parent").and_then(Value::as_str) == Some(addr))
                .map(|(a, _)| a.clone())
                .collect();
            out.sort();
            out
        };
        let terminal = |pane: &str, addr: &str| {
            let rec = self.live.get(addr);
            json!({
                "terminal": addr, "pane": pane, "status": m.status(addr),
                "app": m.agents.get(addr).and_then(|a| a.app.clone()),
                "name": rec.and_then(|r| r.get("name")).cloned(),
                "sub_agents": children(addr),
            })
        };
        let spaces: Vec<Value> = m
            .spaces
            .iter()
            .map(|p| {
                let active = p.active_tab().map(|c| c.id.clone());
                let tabs: Vec<Value> = p
                    .tabs
                    .iter()
                    .map(|c| {
                        let terms: Vec<Value> = c.root.terminals().iter().filter_map(|n| Some(terminal(&n.id, n.terminal()?))).collect();
                        json!({ "id": c.id, "name": Model::tab_name(p, c), "active": Some(&c.id) == active.as_ref(), "settled": c.settled.is_some(), "terminals": terms })
                    })
                    .collect();
                json!({ "id": p.id, "name": m.space_name(p, &home()), "folder": p.folder, "machine": p.machine, "active": m.active.as_deref() == Some(&p.id), "tabs": tabs })
            })
            .collect();
        json!({ "spaces": spaces, "recent": m.recent })
    }

    // ---- mods on disk ----------------------------------------------------

    fn poll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.flush_documents(false, window, cx);
        let ready = Self::update_label();
        if ready != self.update_ready {
            self.update_ready = ready;
            cx.notify();
        }
        // The settings screen shows versions and progress: redraw mods when they move.
        let status = crate::update::status().to_string();
        if status != self.update_status {
            reconcile_core_update_error(
                &mut self.core_update_error_dismissed,
                &crate::update::core(),
            );
            self.update_status = status;
            self.refresh_mods(cx);
        }
        if let Some(r) = &self.runtime {
            crate::bench::note_mods(&r.read_metrics());
        }
        // With file events the disk is only checked now and then, in case one
        // was missed.
        self.polls += 1;
        if self.polls.is_multiple_of(25) {
            self.observe();
        }
        if self.file_events.is_none() || self.polls.is_multiple_of(25) {
            self.reload_config(window, cx);
            self.check_layout_file(window, cx);
            self.sync_folders(window, cx);
        }
        let now = Instant::now();
        let expired: Vec<String> = self
            .overlays
            .iter()
            .filter(|o| o.expires.is_some_and(|e| e <= now))
            .map(|o| o.id.clone())
            .collect();
        for id in expired {
            self.close_overlay(&id, window, cx);
        }
        let active = window.is_window_active();
        if active != self.window_active {
            self.window_active = active;
            if active {
                self.sync(window, cx);
            } else {
                self.looked.clear();
            }
            // Tell mods now: render publishes window() too, but a mod it refreshes
            // waits for another frame, which an idle window that just lost focus
            // may not draw for a long time.
            if mods::publish_window(self.window_json(window)) {
                self.refresh_snapshot_mods(cx);
            }
        }
        let dark = is_dark(window.appearance());
        if dark != self.system_dark {
            self.system_dark = dark;
            self.apply_look(window, cx);
        }
    }

    /// Files people or agents edited: apply what they change.
    fn files_changed(
        &mut self,
        changed: Vec<std::path::PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for path in changed_asset_paths(&mods::app_dir(), &changed) {
            invalidate_asset(&path, window, cx);
        }
        let top = |p: &std::path::PathBuf| {
            p.components()
                .next()
                .and_then(|c| c.as_os_str().to_str().map(str::to_owned))
                .unwrap_or_default()
        };
        if changed.iter().any(|p| {
            matches!(
                top(p).as_str(),
                "settings.json" | "keys.json" | "programs.json" | "themes"
            )
        }) {
            self.reload_config(window, cx);
        }
        // The theme showing may be the file that changed.
        if changed.iter().any(|p| top(p) == "themes") {
            self.apply_look(window, cx);
        }
        if changed.iter().any(|p| top(p) == "layouts") {
            self.check_layout_file(window, cx);
        }
        // The View menu lists the layouts (not their saved clicks in layouts/.state).
        #[cfg(target_os = "macos")]
        if changed
            .iter()
            .any(|p| p.parent() == Some(std::path::Path::new("layouts")))
        {
            crate::macos::refresh_menus(cx);
        }
        let changed_mods: BTreeSet<String> = changed
            .iter()
            .filter_map(|p| crate::files::mod_of(p))
            .collect();
        let edited: BTreeSet<String> = changed_mods
            .into_iter()
            .filter(|name| {
                let Some(folder) = self.folders.get(name) else {
                    return true;
                };
                let stamp = crate::files::mod_stamp(&folder.dir);
                // An incomplete scan cannot prove that the source is unchanged.
                stamp.is_none()
                    || self
                        .mod_stamps
                        .borrow_mut()
                        .insert(name.clone(), stamp.clone())
                        .as_ref()
                        != Some(&stamp)
            })
            .collect();
        if edited.is_empty() {
            return;
        }
        self.failed_loads.retain(|name| !edited.contains(name));
        // Copies that load now (a new folder, a fixed failed load) already run the
        // saved code: reloading them too would start them twice.
        let loaded: BTreeSet<u64> = self
            .copies
            .values()
            .filter(|c| c.root.is_some())
            .map(|c| c.id)
            .collect();
        let count = self.copies.len();
        self.copies
            .retain(|_, c| c.root.is_some() || !edited.contains(&c.inst.name));
        let retry = self.copies.len() != count;
        self.sync_folders(window, cx);
        if retry {
            self.sync(window, cx);
        }
        let Some(runtime) = self.runtime.clone() else {
            return;
        };
        // A reload keeps the code it replaces: QuickJS frees evaluated modules
        // only with the whole context. Before the window's VM runs out, start a
        // new one, which also loads the saved code.
        if runtime.memory_share() >= RESTART_MODS_AT
            && self
                .copies
                .values()
                .any(|c| edited.contains(&c.inst.name) && loaded.contains(&c.id))
        {
            if self
                .load_recovery
                .is_none_or(|last| last.elapsed() >= Duration::from_secs(60))
                && self.copies.values().all(|c| c.error.is_none())
            {
                self.restart_mods(window, cx);
                return;
            }
            if self.recover_mods(&edited, window, cx) {
                return;
            }
        }
        let mut exhausted = BTreeSet::new();
        for copy in self
            .copies
            .values_mut()
            .filter(|c| edited.contains(&c.inst.name) && loaded.contains(&c.id))
        {
            let Some(root) = &copy.root else { continue };
            let near_limit = runtime.memory_share() >= RESTART_MODS_AT;
            let error = runtime.reload_now(root, window, cx).err();
            if error.as_ref().is_some_and(|e| {
                near_limit || out_of_memory(e) || runtime.memory_share() >= RESTART_MODS_AT
            }) {
                exhausted.insert(copy.inst.name.clone());
            }
            let error = error.map(|e| format!("{e:#}"));
            if let Some(e) = &error {
                tracing::warn!("mod reload failed: {e}");
            }
            copy.error = error;
        }
        if !exhausted.is_empty() {
            self.recover_mods(&exhausted, window, cx);
        }
    }

    fn recover_mods(
        &mut self,
        names: &BTreeSet<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self
            .load_recovery
            .is_some_and(|last| last.elapsed() < Duration::from_secs(60))
            || names.iter().all(|name| self.failed_loads.contains(name))
        {
            return false;
        }
        if !self.restart_mods(window, cx) {
            return false;
        }
        self.load_recovery = Some(Instant::now());
        true
    }

    /// The window's mods on a new VM, as when the window opens: every copy
    /// closes on the old one and the shown ones load again, open popups,
    /// dialogs and windows too (toasts close). Hidden copies start fresh when
    /// shown. Terminals, the core and the layout stay.
    fn restart_mods(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let fresh = match ShellRuntime::replace_default(cx) {
            Ok(fresh) => fresh,
            Err(e) => {
                tracing::error!("could not start a new script runtime: {e:#}");
                return false;
            }
        };
        tracing::warn!("mod memory was nearly used up; restarting this window's mods");
        if let Some(events) = &self.file_events {
            fresh.set_source_revision_provider(events.revision_provider());
        }
        // A toast would show (or send) its notification again: it closes.
        let toasts: Vec<String> = self
            .overlays
            .iter()
            .filter(|o| o.kind == OverlayKind::Toast)
            .map(|o| o.id.clone())
            .collect();
        for id in toasts {
            self.remove_overlay(&id, window, cx);
        }
        // An overlay's own mod loads when it opens, not in `sync`: it loads
        // again here, in its frame.
        let reopen: Vec<(String, Instance, bool)> = self
            .overlays
            .iter()
            .filter(|o| o.layout.is_none())
            .filter_map(|o| {
                self.copies
                    .get(&o.slot)
                    .map(|c| (o.slot.clone(), c.inst.clone(), o.fit))
            })
            .collect();
        let slots: Vec<String> = self.copies.keys().cloned().collect();
        for slot in slots {
            self.remove_copy(&slot, window, cx);
        }
        self.runtime = Some(fresh);
        // A failure in the fresh VM gets reported, not retried forever.
        self.restarting_mods = true;
        // The frame takes the keyboard first, as when it opened.
        if let Some(focus) = self
            .overlays
            .iter()
            .rev()
            .find(|o| o.kind.modal_keys())
            .map(|o| o.focus.clone())
        {
            focus.focus(window, cx);
        }
        for (slot, inst, fit) in reopen {
            let copy = self.load(inst, window, cx);
            if fit && let Some(root) = &copy.root {
                root.update(cx, |r, cx| r.set_fit_content(true, cx));
            }
            self.copies.insert(slot, copy);
        }
        self.sync(window, cx);
        self.restarting_mods = false;
        if self.copies.values().any(|c| c.error.is_some()) {
            self.load_recovery = Some(Instant::now());
            self.failed_loads.extend(
                self.copies
                    .values()
                    .filter(|c| c.error.is_some())
                    .map(|c| c.inst.name.clone()),
            );
        }
        true
    }

    fn sync_folders(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.runtime.is_none() {
            return;
        }
        let found = mods::scan(&self.folders);
        let edited: BTreeSet<String> = found
            .iter()
            .filter_map(|(id, f)| {
                self.folders
                    .get(id)
                    .filter(|old| old.stamp != f.stamp || old.has_view != f.has_view)
                    .map(|_| id.clone())
            })
            .collect();
        let added = found.keys().any(|k| !self.folders.contains_key(k));
        let removed = self.folders.keys().any(|k| !found.contains_key(k));
        self.mod_stamps
            .borrow_mut()
            .retain(|name, _| found.contains_key(name));
        self.link_errors
            .retain(|name, _| found.contains_key(name) && !edited.contains(name));
        let view_changed = edited
            .iter()
            .any(|name| self.folders[name].has_view != found[name].has_view);
        self.folders = found;
        if added || removed || view_changed {
            self.option_projection_dirty = true;
        }

        // Copies that failed get another try when their folder changes; loaded ones hot-reload.
        let retry: Vec<String> = self
            .copies
            .iter()
            .filter(|(_, c)| c.root.is_none() && (edited.contains(&c.inst.name) || added))
            .map(|(s, _)| s.clone())
            .collect();
        for slot in &retry {
            self.copies.remove(slot);
        }
        // A mod seen for the first time goes where it asked (unless the layout already shows it).
        let seen_before = self.seen.len();
        let shipped = shipped_layouts().contains(&self.layout_name.as_str());
        let mut layout_changed = false;
        for (id, f) in &self.folders {
            let place = f.hint.place.as_deref().unwrap_or("right");
            if !f.has_view || (shipped && place != "none") || !self.seen.insert(id.clone()) {
                continue;
            }
            let shown = self
                .chrome
                .walk()
                .iter()
                .any(|n| matches!(n.content(), Some(Content::Mod { name, .. }) if name == id));
            if !shown && place != "none" {
                let mut block = Node::block(
                    self.model.fresh_id("b"),
                    Content::Mod {
                        name: id.clone(),
                        props: Value::Null,
                    },
                );
                block.size = Some(Span::Px {
                    px: f.hint.size.unwrap_or(320.0),
                });
                let wrapper = self.model.fresh_id("r");
                dock(&mut self.chrome, block, place, wrapper);
                layout_changed = true;
            }
        }
        if layout_changed {
            self.option_projection_dirty = true;
        }
        if self.seen.len() != seen_before {
            write_atomic(
                &file("seen.json"),
                &serde_json::to_string(&self.seen).unwrap_or_default(),
            );
        }
        if !retry.is_empty()
            || added
            || removed
            || view_changed
            || layout_changed
            || self.unseen_link_handlers().next().is_some()
        {
            self.sync(window, cx);
        } else {
            self.refresh_link_handlers();
            if !edited.is_empty() {
                cx.notify();
            }
        }
    }

    // ---- rendering ---------------------------------------------------------

    fn focused_path(&self, window: &Window, cx: &App) -> HashSet<String> {
        let mut out = HashSet::new();
        // A mod block in the layout holding the keyboard: its `focus` looks, not the pane's.
        if let Some(path) = self
            .focused_block
            .as_ref()
            .and_then(|b| self.shown_chrome().path_to(b))
        {
            out.extend(path);
            return out;
        }
        if let Some(p) = &self.focused_pane {
            // Pane selection survives an input, float or dialog taking the keyboard.
            if self
                .pane_term(p)
                .is_some_and(|t| !t.view.read(cx).owns_keyboard_focus(window, cx))
            {
                return out;
            }
            if let Some(c) = self.model.active_tab()
                && let Some(path) = c.root.path_to(p)
            {
                out.extend(path);
            }
            out.insert(p.clone());
        }
        out
    }

    fn pane_style(&self) -> Option<&PaneFrame> {
        self.shown_chrome()
            .visible_blocks()
            .into_iter()
            .find_map(|n| match n.content() {
                Some(Content::Context { pane, .. }) => pane.as_ref(),
                _ => None,
            })
    }

    /// The shown tab block's pane frame, if its panes are framed now: when
    /// the tab is split, or always with `lone`.
    fn pane_frame(&self) -> Option<pane_size::TabFrame<'_>> {
        pane_size::TabFrame::for_tab(self.pane_style()?, self.model.active_tab()?)
    }

    fn sync_terminal_padding(&self, cx: &mut Context<Self>) {
        let agent = self
            .agent_block()
            .and_then(|block| self.agent_view(&block, &self.shown_agent()?));
        // An agent block can show the same terminal with different framing.
        if let Some(agent) = agent {
            TerminalView::set_padding_extension(&agent.view, false, cx);
        }
        let mut backgrounds = HashMap::new();
        if let Some(tab) = self.model.active_tab().filter(|_| self.shows_tab()) {
            let frame = self.pane_frame();
            let square_frame = frame.is_some_and(|frame| frame.style.radius.unwrap_or(0.) == 0.);
            let paints_header = frame
                .and_then(|frame| frame.style.header.as_ref())
                .is_some_and(|header| header.program_background);
            for pane in tab
                .shown()
                .visible_blocks()
                .into_iter()
                .filter(|pane| pane.terminal().is_some())
            {
                if let Some(terminal) = self.pane_term(&pane.id) {
                    let extend = square_frame
                        && pane.radius.unwrap_or(0.) == 0.
                        && !agent.is_some_and(|agent| agent.view == terminal.view);
                    let color = TerminalView::set_padding_extension(&terminal.view, extend, cx);
                    if paints_header && let Some(color) = color {
                        backgrounds.insert(
                            pane.id.clone(),
                            Self::veiled_program_background(
                                color,
                                self.veil(frame.and_then(|f| f.style.veil), &pane.id),
                            ),
                        );
                    }
                }
            }
        }
        if mods::publish_program_backgrounds(backgrounds) {
            self.refresh_snapshot_mods(cx);
        }
    }

    fn veiled_program_background(color: crate::vt::Rgb, veil: Option<f32>) -> crate::vt::Rgb {
        let Some(veil) = veil else { return color };
        let theme = crate::vt::theme().bg;
        let tint =
            |base, theme| (f32::from(base) * (1. - veil) + f32::from(theme) * veil).round() as u8;
        crate::vt::Rgb(
            tint(color.0, theme.0),
            tint(color.1, theme.1),
            tint(color.2, theme.2),
        )
    }

    /// A pane in its frame: the look, and the header mod above or below it
    /// (on hover: drawn over the terminal, so it never resizes).
    fn frame_pane(
        &self,
        n: &Node,
        frame: pane_size::TabFrame<'_>,
        on: bool,
        inner: AnyElement,
        scope: corners::Scope<'_>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let own_cover = scope.pane_cover();
        let cover = own_cover.as_ref().or_else(|| scope.active());
        let line = frame.border(on);
        let f = frame.style;
        let group = SharedString::from(format!("pane-{}", n.id));
        let mut el = div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .overflow_hidden()
            .group(group.clone());
        if let Some(r) = f.radius {
            el = el.rounded(settings::z(r));
        }
        if let Some(bg) = &f.background {
            el = paint(el, bg);
        }
        if let Some(l) = line {
            el = el.border(settings::z(l.width)).border_color(c(&l.color));
        }
        if let Some(cover) = cover {
            el = cover.with_frame(el, f, line);
        }
        let finish = |el: Div| match own_cover {
            Some(cover) => cover.wrap(el),
            None => el.into_any_element(),
        };
        el = shadow(el, f.shadow.as_deref());
        let mut body = div().flex_1().min_h_0().flex().relative().child(inner);
        let veil = self.veil(f.veil, &n.id);
        // No listeners, so no hitbox: clicks still reach the terminal below.
        // Use the terminal's opaque theme color even for transparent layouts.
        let veil_layer = |v| {
            div()
                .absolute()
                .inset_0()
                .bg(crate::terminal::hsla(crate::vt::theme().bg).opacity(v))
        };
        if let Some(v) = veil {
            body = body.child(veil_layer(v));
        }
        let Some(h) = &f.header else {
            return finish(el.child(body));
        };
        let mut head = div()
            .flex_none()
            .h(settings::z(pane_size::header_height(h)))
            .w_full()
            .flex();
        if h.program_background
            && f.radius.unwrap_or(0.) == 0.
            && n.radius.unwrap_or(0.) == 0.
            && let Some(term) = self.pane_term(&n.id)
        {
            let terminal = term.view.clone();
            let app = cx.entity().downgrade();
            let pane = n.id.clone();
            let body_view = terminal.clone();
            body = body.on_children_prepainted(move |_, window, cx| {
                let color = body_view
                    .read(cx)
                    .program_background()
                    .map(|color| Self::veiled_program_background(color, veil));
                if mods::publish_pane_program_background(&pane, color) {
                    let _ = app.update(cx, |this, cx| {
                        this.refresh_mods_matching(mods::snapshot_changed, Some(window), cx)
                    });
                }
            });
            head = head.relative().child(
                canvas(
                    move |_, _, cx| terminal.read(cx).program_background(),
                    move |bounds, color, window, _| {
                        if let Some(color) = color {
                            use crate::terminal::hsla;
                            window.paint_quad(gpui::fill(bounds, hsla(color)));
                            if let Some(v) = veil {
                                window.paint_quad(gpui::fill(
                                    bounds,
                                    hsla(crate::vt::theme().bg).opacity(v),
                                ));
                            }
                        }
                    },
                )
                .absolute()
                .inset_0(),
            );
            if !h.bottom() && !h.hover() {
                // Only the prepaint order changes: the body sizes its terminal
                // before the header needs the background for that frame.
                let image = matches!(f.background, Some(Paint::Image { .. }));
                el = el.with_dynamic_prepaint_order(move |_, _| {
                    if image {
                        smallvec::smallvec![0, 2, 1]
                    } else {
                        smallvec::smallvec![1, 0]
                    }
                });
            }
        }
        let head = head.child(self.render_slot(&format!("{}#frame", n.id), cx));
        if h.hover() {
            let head = head
                .absolute()
                .left_0()
                .right_0()
                .opacity(0.)
                .group_hover(group, |s| s.opacity(1.));
            let head = if h.bottom() {
                head.bottom_0()
            } else {
                head.top_0()
            };
            return finish(el.child(body).child(head));
        }
        finish(if h.bottom() {
            el.child(body).child(head)
        } else {
            el.child(head).child(body)
        })
    }

    /// How much a frame's `veil` fades this pane: the shown tab's panes but
    /// its selected one, none while it is zoomed.
    fn veil(&self, veil: Option<f32>, pane: &str) -> Option<f32> {
        let v = veil?;
        let tab = self.model.active_tab()?;
        (tab.zoomed.is_none() && tab.focused_pane().as_deref() != Some(pane))
            .then_some(v.clamp(0., 1.))
    }

    /// `frame`: how panes are wrapped here (inside a framed tab), else None.
    fn render_node(
        &self,
        n: &Node,
        focused: &HashSet<String>,
        frame: Option<pane_size::TabFrame<'_>>,
        scope: corners::Scope<'_>,
        rendered_dividers: &mut HashSet<(String, usize)>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let own_cover = corners::Cover::new(n, scope);
        let scope = own_cover
            .as_ref()
            .map_or_else(|| scope.below(n), corners::Scope::Active);
        let mut el = div().relative().overflow_hidden().size_full().flex();
        let bounds_map = self.bounds.clone();
        let id = n.id.clone();
        el = el.child(
            canvas(
                move |b, _, _| {
                    bounds_map.borrow_mut().insert(id, b);
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full(),
        );
        el = apply_look(el, n, focused.contains(&n.id));
        if let Some(cover) = scope.active()
            && corners::conflicting_look(n)
        {
            el = cover.with_conflict(el);
        }
        if n.window_drag {
            el = self.window_drag(el, cx);
        }
        let el = match &n.kind {
            Kind::Block { content } => {
                let inner = self.render_block(n, content, focused, scope, rendered_dividers, cx);
                if n.is_pane() {
                    match frame {
                        Some(f) => el.child(self.frame_pane(
                            n,
                            f,
                            focused.contains(&n.id),
                            inner,
                            scope,
                            cx,
                        )),
                        None => el.child(match scope.pane_cover() {
                            Some(cover) => cover.wrap(inner),
                            None => inner,
                        }),
                    }
                } else {
                    el.child(inner)
                }
            }
            Kind::Row { children } | Kind::Column { children } => {
                let axis = n.axis().unwrap();
                el = if axis == Axis::Row {
                    el.flex_row()
                } else {
                    el.flex_col()
                };
                let shown: Vec<&Node> = children.iter().filter(|c| !c.hidden).collect();
                let gap = pane_size::gap(n, frame.map(|f| f.style));
                // Weights are shares of what the fixed-size siblings leave, so they always fill it.
                let total: f32 = shown
                    .iter()
                    .map(|c| pane_size::weight(c))
                    .sum::<f32>()
                    .max(f32::EPSILON);
                for (i, child) in shown.iter().enumerate() {
                    if i > 0 {
                        el = el.child(self.separator(n, axis, gap, i - 1, rendered_dividers, cx));
                    }
                    // No clipping here: a child's shadow may fall outside it (the child clips itself).
                    let mut slot = div().relative().flex().min_w_0().min_h_0();
                    slot = sized(slot, child, axis, total);
                    el = el.child(slot.child(self.render_node(
                        child,
                        focused,
                        frame,
                        scope,
                        rendered_dividers,
                        cx,
                    )));
                }
                el
            }
            Kind::Stack { header, .. } => {
                el = el.flex_col();
                let head = header.as_ref().map(|h| {
                    let height = pane_size::header_height(h);
                    let head: AnyElement = match &h.content {
                        HeaderContent::Mod { .. } => {
                            self.render_slot(&format!("{}#header", n.id), cx)
                        }
                        HeaderContent::Builtin(_) => self.builtin_tabs(n, cx),
                    };
                    (
                        h.bottom(),
                        div()
                            .flex_none()
                            .h(settings::z(height))
                            .w_full()
                            .flex()
                            .child(head),
                    )
                });
                let body = match n.active_child() {
                    Some(child) => {
                        self.render_node(child, focused, frame, scope, rendered_dividers, cx)
                    }
                    None => div().into_any_element(),
                };
                let body = div().flex_1().min_h_0().flex().child(body);
                match head {
                    Some((true, head)) => el.child(body).child(head),
                    Some((false, head)) => el.child(head).child(body),
                    None => el.child(body),
                }
            }
        };
        let row = frame
            .and_then(|f| f.style.header.as_ref())
            .filter(|h| !h.bottom() && !h.hover())
            .map(pane_size::header_height);
        let el = el
            .children(self.render_floats(n, cx))
            .children(self.pane_grip(&n.id, row, cx));
        match own_cover {
            Some(cover) => cover.wrap(el),
            None => el.into_any_element(),
        }
    }

    fn render_block(
        &self,
        n: &Node,
        content: &Content,
        focused: &HashSet<String>,
        scope: corners::Scope<'_>,
        rendered_dividers: &mut HashSet<(String, usize)>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match content {
            Content::Terminal { .. } => match self.pane_term(&n.id) {
                Some(t) => {
                    let id = n.id.clone();
                    div()
                        .size_full()
                        .on_any_mouse_down(cx.listener(move |this, _, _, cx| {
                            // Overlay terminals keep their own focus; chrome blocks share the pane focus API.
                            if this.focused_pane.as_deref() != Some(id.as_str())
                                && (this.model.tab_of(&id).is_some()
                                    || terminal_block(this.shown_chrome(), Some(&id)).is_some())
                            {
                                this.model.focus_pane(&id);
                                this.focused_pane = Some(id.clone());
                                this.synced_model_pane = this.model.focused_pane();
                                this.publish(cx);
                                this.save();
                                cx.notify();
                            }
                        }))
                        .child(shown_terminal(&t.view, cx))
                        .into_any_element()
                }
                None => div().into_any_element(),
            },
            Content::Mod { .. } => self.render_slot(&n.id, cx),
            Content::Agent { .. } => match self.shown_agent() {
                Some(addr) => match self.agent_view(&n.id, &addr) {
                    Some(t) => div()
                        .size_full()
                        .child(shown_terminal(&t.view, cx))
                        .into_any_element(),
                    None => div().into_any_element(),
                },
                None => div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(c("dim"))
                    .child("no agents yet. start claude, codex or pi in a terminal")
                    .into_any_element(),
            },
            Content::Context { pane, .. } => {
                let body = match self.model.active_tab() {
                    Some(tab) => {
                        let style = self.pane_style();
                        let frame =
                            style.and_then(|style| pane_size::TabFrame::for_tab(style, tab));
                        let tab_scope = match (pane.as_ref(), style) {
                            (Some(pane), Some(style)) if std::ptr::eq(pane, style) => {
                                scope.for_tab(n, &tab.root, style)
                            }
                            _ => scope,
                        };
                        self.render_node(
                            tab.shown(),
                            focused,
                            frame,
                            tab_scope,
                            rendered_dividers,
                            cx,
                        )
                    }
                    None if self
                        .documents
                        .get("")
                        .is_some_and(|s| s.layout() == "loading") =>
                    {
                        div().size_full().into_any_element()
                    }
                    None => {
                        let key = crate::keys::listing()
                            .into_iter()
                            .find(|(_, _, a)| a == "space.new")
                            .map(|(_, k, _)| format!(" ({k})"));
                        div()
                            .size_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(c("dim"))
                            .child(format!(
                                "No space open. Make one{}.",
                                key.unwrap_or_default()
                            ))
                            .into_any_element()
                    }
                };
                if let Some(cover) = scope.active()
                    && let Some(style) = self.pane_style()
                {
                    // Check the tab area's content box even when no frame is drawn.
                    cover
                        .with_frame(div().size_full().flex().child(body), style, None)
                        .into_any_element()
                } else {
                    body
                }
            }
        }
    }

    fn render_slot(&self, slot: &str, cx: &mut Context<Self>) -> AnyElement {
        let in_overlay = slot.starts_with("overlay:")
            || self
                .overlays
                .iter()
                .any(|o| o.layout.as_ref().is_some_and(|l| l.find(slot).is_some()));
        // A mod that is a pane in a tab: a click makes it the focused pane, and the
        // keyboard is its own (an editor, a board), like a terminal's.
        let in_pane = self.model.tab_of(slot).is_some();
        match self.copies.get(slot) {
            Some(Copy {
                root: Some(root),
                inst,
                ..
            }) => div()
                .size_full()
                .key_context(key_context("Mod", "mod", &inst.name))
                .when(in_pane, |d| {
                    let id = slot.to_owned();
                    d.on_any_mouse_down(cx.listener(move |this, _, _, cx| {
                        if this.focused_pane.as_deref() != Some(id.as_str()) {
                            this.model.focus_pane(&id);
                            this.focused_pane = Some(id.clone());
                            this.publish(cx);
                            this.save();
                            cx.notify();
                        }
                    }))
                })
                // Bare layout clicks leave the keyboard with the pane, but an input
                // or other focusable control owns the keyboard once it takes focus.
                .when(!in_overlay && !in_pane, |d| {
                    d.capture_any_mouse_down(cx.listener(|_, _, window, cx| {
                        cx.defer_in(window, |this, window, cx| this.refocus_pane(window, cx));
                    }))
                })
                // Popups size to their content, up to the window: a column, so a mod
                // root with `min_h(0)` can shrink and scroll. Layout mods fill their block.
                // Not cached here: ShellRoot caches the mod's view itself and draws its
                // spinners over it, waking only itself (GPUI rebuilds all under a cached
                // view that changed, so a spinner step would rebuild the mod).
                .map(|d| {
                    if in_overlay {
                        d.h_auto().min_h_0().flex().flex_col().child(root.clone())
                    } else {
                        d.child(root.clone())
                    }
                })
                .into_any_element(),
            Some(Copy { error, inst, .. }) => div()
                .id(SharedString::from(format!("err-{slot}")))
                .size_full()
                .p_2()
                .text_xs()
                .text_color(c("blocked"))
                .overflow_y_scroll()
                .child(format!(
                    "{} did not load:\n\n{}\n\nFix the files; Herdr retries on save.",
                    inst.name,
                    error.as_deref().unwrap_or("?")
                ))
                .into_any_element(),
            None => div().into_any_element(),
        }
    }

    /// Plain fallback for `"header": { "content": "tabs" }`.
    fn builtin_tabs(&self, n: &Node, cx: &mut Context<Self>) -> AnyElement {
        let active = n.active_child().map(|c| c.id.clone());
        let stack = n.id.clone();
        let mut row = div()
            .size_full()
            .flex()
            .flex_row()
            .bg(c("surface"))
            .text_xs();
        for (i, ch) in n.children().iter().enumerate() {
            let (s, id) = (stack.clone(), ch.id.clone());
            let on = active.as_deref() == Some(ch.id.as_str());
            row = row.child(
                div()
                    .id(SharedString::from(format!("tab-{}", ch.id)))
                    .px_3()
                    .flex()
                    .items_center()
                    .text_color(if on { c("foreground") } else { c("muted") })
                    .when(on, |d| d.bg(c("raised")))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.run("layout.select", json!({ "stack": s, "child": id }), w, cx)
                    }))
                    .child(ch.title.clone().unwrap_or_else(|| (i + 1).to_string())),
            );
        }
        row.into_any_element()
    }

    fn separator(
        &self,
        n: &Node,
        axis: Axis,
        gap: f32,
        index: usize,
        rendered_dividers: &mut HashSet<(String, usize)>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let row = axis == Axis::Row;
        let zoom = settings::zoom();
        let resizable = self.resizable_divider(n, index).is_some();
        let hover_key = (resizable && n.divider.as_ref().is_some_and(|d| d.hover.is_some()))
            .then(|| (n.id.clone(), index));
        let hovered = self.divider_window_hovered
            && self.drag.is_none()
            && hover_key
                .as_ref()
                .is_some_and(|key| self.divider_hover.contains(key));
        let dragging = resizable
            && self
                .drag
                .as_ref()
                .is_some_and(|d| d.container == n.id && d.index == index && d.axis == axis);
        let line = n
            .divider
            .as_ref()
            .map(|d| (d.width * zoom, c(d.color_for(hovered, dragging))));
        let width = pane_size::separator_width(n, gap) * zoom;
        let mut sep = div()
            .flex_none()
            .relative()
            .flex()
            .items_center()
            .justify_center();
        sep = if row {
            sep.w(px(width)).h_full()
        } else {
            sep.h(px(width)).w_full()
        };
        if let Some((w, color)) = line {
            let top =
                traffic_light_divider_inset(n, axis, index, cfg!(target_os = "macos"), zoom) * zoom;
            if top > 0.0
                && let Some(Paint::Color(background)) = n
                    .children()
                    .iter()
                    .filter(|child| !child.hidden)
                    .nth(index)
                    .and_then(|child| child.background.as_ref())
            {
                sep = sep.bg(layout_color(background));
            }
            sep = sep.child(separator_line(row, w, color, top));
        }
        if resizable {
            let container = n.id.clone();
            let hit = HANDLE.max(width);
            let tracks_drag_color = n
                .divider
                .as_ref()
                .is_some_and(|d| d.hover.is_some() || d.active.is_some());
            let handle = div()
                .absolute()
                .when(row, |d| {
                    d.top_0()
                        .bottom_0()
                        .left(px((width - hit) / 2.0))
                        .w(px(hit))
                        .cursor_col_resize()
                })
                .when(!row, |d| {
                    d.left_0()
                        .right_0()
                        .top(px((width - hit) / 2.0))
                        .h(px(hit))
                        .cursor_row_resize()
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        if let Some(space) = this.model.space_of(&container)
                            && this.require_document(space.machine.as_deref()).is_err()
                        {
                            return;
                        }
                        this.drag = Some(Drag {
                            container: container.clone(),
                            index,
                            axis,
                        });
                        cx.stop_propagation();
                        if tracks_drag_color {
                            cx.notify();
                        }
                    }),
                );
            if let Some(key) = hover_key {
                let epoch = self.divider_hover_epoch;
                let id = SharedString::from(format!("divider-{epoch}-{}-{index}", n.id));
                rendered_dividers.insert(key.clone());
                sep = sep.child(handle.id(id).on_hover(cx.listener(
                    move |this, over: &bool, _, cx| {
                        if this.divider_hover_epoch != epoch {
                            return;
                        }
                        let changed = if *over {
                            this.divider_hover.insert(key.clone())
                        } else {
                            this.divider_hover.remove(&key)
                        };
                        if changed {
                            cx.notify();
                        }
                    },
                )));
            } else {
                sep = sep.child(handle);
            }
        }
        sep.into_any_element()
    }

    fn finish_divider_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.drag.take().is_some() {
            self.save();
            // Mods see the new sizes (the sidebar picks its rail by width).
            self.publish(cx);
            self.flush_documents(false, window, cx);
            cx.notify();
        }
    }

    fn resizable_divider<'a>(
        &self,
        node: &'a Node,
        index: usize,
    ) -> Option<(&'a Node, &'a Node, DividerResize)> {
        if !node.resizable() {
            return None;
        }
        let mut visible = node.children().iter().filter(|child| !child.hidden);
        let a = visible.nth(index)?;
        let b = visible.next()?;
        let resize = match (a.size, b.size) {
            (Some(Span::Px { .. }), _) => DividerResize::Before,
            (_, Some(Span::Px { .. })) => DividerResize::After,
            _ => DividerResize::Both,
        };
        let bound = match resize {
            DividerResize::Before => self.option_binds(&a.id, "size"),
            DividerResize::After => self.option_binds(&b.id, "size"),
            DividerResize::Both => {
                self.option_binds(&a.id, "size") || self.option_binds(&b.id, "size")
            }
        };
        (!bound).then_some((a, b, resize))
    }

    fn drag_to(&mut self, pos: Point<Pixels>) {
        let Some(d) = &self.drag else { return };
        let (container, index, axis) = (d.container.clone(), d.index, d.axis);
        let node = self
            .shown_chrome()
            .find(&container)
            .or_else(|| self.model.tabs().find_map(|tab| tab.root.find(&container)));
        let Some(node) = node else { return };
        let Some((a, b, resize)) = self.resizable_divider(node, index) else {
            return;
        };
        let bounds = self.bounds.borrow();
        let (Some(ba), Some(bb)) = (bounds.get(&a.id).copied(), bounds.get(&b.id).copied()) else {
            return;
        };
        drop(bounds);
        let (start, p) = match axis {
            Axis::Row => (f32::from(ba.left()), f32::from(pos.x)),
            Axis::Column => (f32::from(ba.top()), f32::from(pos.y)),
        };
        let (la, lb) = match axis {
            Axis::Row => (f32::from(ba.size.width), f32::from(bb.size.width)),
            Axis::Column => (f32::from(ba.size.height), f32::from(bb.size.height)),
        };
        // Measured on screen; sizes are stored as designed (unzoomed).
        let zoom = settings::zoom();
        let (la, lb, start, p) = (la / zoom, lb / zoom, start / zoom, p / zoom);
        let total = la + lb;
        // Squeezed and zero-size siblings cannot both keep the drag minimum.
        if total <= 48.0 {
            return;
        }
        let mut new_a = (p - start).clamp(24.0, total - 24.0);
        if let Some(min) = a.min {
            new_a = new_a.max(min);
        }
        if let Some(max) = a.max {
            new_a = new_a.min(max);
        }
        let new_a = new_a.min(total - 24.0);
        let (sa, sb) = (a.size, b.size);
        let (a_size, b_size) = match resize {
            DividerResize::Before => (Some(Span::Px { px: new_a.round() }), None),
            DividerResize::After => (
                None,
                Some(Span::Px {
                    px: (total - new_a).round(),
                }),
            ),
            DividerResize::Both => {
                let wa = match sa {
                    Some(Span::Weight { weight }) => weight,
                    _ => 1.0,
                };
                let wb = match sb {
                    Some(Span::Weight { weight }) => weight,
                    _ => 1.0,
                };
                let sum = wa + wb;
                (
                    Some(Span::Weight {
                        weight: sum * new_a / total,
                    }),
                    Some(Span::Weight {
                        weight: sum * (total - new_a) / total,
                    }),
                )
            }
        };
        let (a_id, b_id) = (a.id.clone(), b.id.clone());
        let resize = |parent: &mut Node| {
            if let Some(children) = parent.children_mut() {
                for (id, size) in [(&a_id, a_size), (&b_id, b_size)] {
                    if let Some(size) = size
                        && let Some(child) = children.iter_mut().find(|child| &child.id == id)
                    {
                        child.size = Some(size);
                    }
                }
            }
        };
        if let Some(parent) = self.chrome.find_mut(&container) {
            // The divider already excluded controlled sizes. Keep both trees
            // current without reapplying options between mouse events.
            resize(parent);
            if let Some(parent) = self
                .option_projection
                .as_mut()
                .and_then(|p| p.tree.find_mut(&container))
            {
                resize(parent);
            }
        } else if let Some(parent) = self.find_node_mut(&container) {
            resize(parent);
        }
    }

    fn render_overlays(
        &self,
        viewport: Size<Pixels>,
        rendered_dividers: &mut HashSet<(String, usize)>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut windows = Vec::new();
        let mut overlays = Vec::new();
        let mut toasts = Vec::new();
        let inset = settings::z(16.0);
        let gap = settings::z(8.0);
        for o in &self.overlays {
            let id = o.id.clone();
            // Up to 1: a share of the window (terminals in overlays want room, not px).
            let span = |v: f32, full: Pixels| if v <= 1.0 { full * v } else { settings::z(v) };
            let (w, h) = (
                span(o.size.width, viewport.width),
                span(o.size.height, viewport.height),
            );
            let sized = |v: f32| v > 0.0 || o.kind != OverlayKind::Window;
            let content = match &o.layout {
                Some(l) => self.render_node(
                    l,
                    &HashSet::new(),
                    None,
                    corners::Scope::Disabled,
                    rendered_dividers,
                    cx,
                ),
                None => self.render_slot(&o.slot, cx),
            };
            let fit_toast = o.kind == OverlayKind::Toast && o.fit;
            let body = div()
                .id(SharedString::from(format!("ov-{}", o.id)))
                .track_focus(&o.focus)
                // Esc stays with terminals (agents use it to interrupt) and windows.
                .when(o.layout.is_none() && o.kind.modal_keys(), |d| {
                    d.key_context("Overlay")
                })
                .when(sized(o.size.width), |d| d.w(w))
                .when(sized(o.size.height), |d| {
                    if o.fit { d.max_h(h) } else { d.h(h) }
                })
                .when(!o.bare, |d| {
                    d.bg(c("popover"))
                        .border_1()
                        .border_color(c("border"))
                        .rounded(settings::z(8.0))
                        .shadow_lg()
                })
                .overflow_hidden()
                .when(o.kind == OverlayKind::Toast && !fit_toast, |d| {
                    d.flex_none()
                })
                .when(fit_toast, |d| {
                    d.min_h(settings::z(72.0).min(h))
                        .max_w((viewport.width - inset * 2.0).max(px(1.0)))
                        .overflow_y_scroll()
                })
                .when(!fit_toast, |d| d.flex())
                .occlude()
                // The dialog may sit between a card and the stack's scroll area.
                .when(o.kind == OverlayKind::Toast, |d| {
                    d.on_scroll_wheel(cx.listener(|this, event: &ScrollWheelEvent, window, cx| {
                        let delta = event.delta.pixel_delta(window.line_height());
                        let dy = if delta.y.is_zero() { delta.x } else { delta.y };
                        let scroll = &this.toast_scroll;
                        let offset = scroll.offset();
                        let y = (offset.y + dy).clamp(-scroll.max_offset().y, px(0.0));
                        if y != offset.y {
                            scroll.set_offset(point(offset.x, y));
                            cx.notify();
                        }
                        cx.stop_propagation();
                    }))
                })
                .when(o.kind != OverlayKind::Window, |d| {
                    d.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                })
                .child(content);
            match o.kind {
                OverlayKind::Window => windows.push(self.render_window(o, body, viewport, cx)),
                OverlayKind::Dialog => overlays.push(
                    div()
                        .absolute()
                        .inset_0()
                        .bg(hsla(0.0, 0.0, 0.0, 0.35))
                        .occlude()
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(!o.modal, |d| {
                            d.on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, w, cx| this.close_overlay(&id, w, cx)),
                            )
                        })
                        .child(body)
                        .into_any_element(),
                ),
                OverlayKind::Popup => {
                    let at = match o.top {
                        // Centered, hanging from `offset` px below the top (a drop-down from a bar).
                        Some(off) => point((viewport.width - w) / 2.0, settings::z(off)),
                        None => o.at,
                    };
                    overlays.push(
                        div()
                            .absolute()
                            .inset_0()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, w, cx| this.close_overlay(&id, w, cx)),
                            )
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener({
                                    let id = o.id.clone();
                                    move |this, _, w, cx| this.close_overlay(&id, w, cx)
                                }),
                            )
                            .child(position_popup(at, body))
                            .into_any_element(),
                    );
                }
                OverlayKind::Toast => {
                    let (slot, card) = OverlaySlot::new(body, Some(TOAST_STACK_ID));
                    toasts.push(slot);
                    overlays.push(card);
                }
            }
        }
        let core = crate::update::core();
        let update_error = core
            .error
            .filter(|error| {
                core.managed.is_none() && self.core_update_error_dismissed.as_ref() != Some(error)
            })
            .map(|error| {
                div()
                    .flex_none()
                    .max_w(settings::z(540.0))
                    .p(settings::z(12.0))
                    .rounded_lg()
                    .bg(c("popover"))
                    .border_1()
                    .border_color(c("border"))
                    .text_size(settings::z(13.0))
                    .text_color(c("foreground"))
                    .occlude()
                    .flex()
                    .items_center()
                    .gap(settings::z(8.0))
                    .child(
                        div()
                            .id("core-update-error")
                            .flex_1()
                            .min_w_0()
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, w, cx| {
                                this.run("app.settings", json!({ "section": "updates" }), w, cx)
                            }))
                            .child(format!("herdr-core update failed: {error} · Open Updates")),
                    )
                    .child(
                        div()
                            .id("core-update-error-dismiss")
                            .size(settings::z(24.0))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .cursor_pointer()
                            .text_color(c("dim"))
                            .hover(|s| s.bg(c("raised")).text_color(c("foreground")))
                            .child("×")
                            .on_click(cx.listener(|this, _, w, cx| {
                                this.close_overlay("core-update-error", w, cx)
                            })),
                    )
            });
        let (update_error_slot, update_error) = update_error
            .map(|body| OverlaySlot::new(body, None))
            .unzip();
        let (update_pill_slot, update_pill) = self
            .render_update_pill(cx)
            .map(|body| OverlaySlot::new(body, None))
            .unzip();
        // The padding gives the cards' shadows room while keeping their positions.
        let shadow = px(16.0);
        windows.push(
            div()
                .absolute()
                .right(inset)
                .bottom(inset)
                .max_h((viewport.height - inset * 2.0).max(px(0.0)))
                .flex()
                .flex_col()
                .items_end()
                .gap(gap)
                .children(update_error_slot)
                .when(!toasts.is_empty(), |layer| {
                    layer.child(
                        div()
                            .id(TOAST_STACK_ID)
                            .p(shadow)
                            .m(-shadow)
                            .min_h_0()
                            .overflow_y_scroll()
                            .track_scroll(&self.toast_scroll)
                            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                            .flex()
                            .flex_col()
                            .items_end()
                            .gap(gap)
                            .children(toasts.into_iter().rev()),
                    )
                })
                .children(update_pill_slot)
                .into_any_element(),
        );
        windows.extend(overlays);
        windows.extend(update_error);
        windows.extend(update_pill);
        windows
    }
}

const TOAST_STACK_ID: &str = "toast-stack";

// Measure cards in the scrollable stack, then draw and hit-test each card in
// opening order with the other overlays.
struct OverlaySlot(Rc<RefCell<Option<StackedOverlay>>>);

struct StackedOverlay {
    element: AnyElement,
    offset: Point<Pixels>,
    clip: Option<ContentMask<Pixels>>,
}

impl OverlaySlot {
    fn new(element: impl IntoElement, namespace: Option<&'static str>) -> (Self, AnyElement) {
        let slot = Self(Rc::new(RefCell::new(Some(StackedOverlay {
            element: element.into_any_element(),
            offset: Point::default(),
            clip: None,
        }))));
        let card = slot.0.clone();
        let draw = canvas(
            move |_, window, cx| {
                let mut card = card.borrow_mut().take().unwrap();
                Self::in_stack(window, namespace, card.clip, |window| {
                    card.element.prepaint_at(card.offset, window, cx);
                });
                card
            },
            move |_, mut card, window, cx| {
                Self::in_stack(window, namespace, card.clip, |window| {
                    card.element.paint(window, cx)
                });
            },
        )
        .absolute()
        .into_any_element();
        (slot, draw)
    }

    fn in_stack(
        window: &mut Window,
        namespace: Option<&'static str>,
        clip: Option<ContentMask<Pixels>>,
        draw: impl FnOnce(&mut Window),
    ) {
        window.with_content_mask(clip, |window| match namespace {
            Some(id) => window.with_element_namespace(id, draw),
            None => draw(window),
        });
    }
}

impl IntoElement for OverlaySlot {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl Element for OverlaySlot {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (
            self.0
                .borrow_mut()
                .as_mut()
                .unwrap()
                .element
                .request_layout(window, cx),
            (),
        )
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        _: &mut App,
    ) {
        let mut slot = self.0.borrow_mut();
        let card = slot.as_mut().unwrap();
        card.offset = window.element_offset();
        card.clip = Some(window.content_mask());
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        _: &mut Window,
        _: &mut App,
    ) {
    }
}

const UPDATE_PILL_HEIGHT: f32 = 34.0;

impl AppWindow {
    /// "Herdr 0.2.0 is ready · Restart": the frame's, so no layout or mod can hide it.
    /// What's waiting, in words: the pill shows it until clicked or dismissed.
    fn update_label() -> Option<String> {
        let core = crate::update::core();
        let core = core
            .ready
            .filter(|_| !core.updating && core.managed.is_none());
        match (crate::update::ready(), core) {
            (Some(a), Some(c)) => Some(format!("Herdr {a} and herdr-core {c} are ready")),
            (Some(a), None) => Some(format!("Herdr {a} is ready")),
            (None, Some(c)) => Some(format!("herdr-core {c} is ready")),
            (None, None) => None,
        }
    }

    fn render_update_pill(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let app_version = crate::update::ready();
        let app_ready = app_version.is_some();
        let success = self.update_ready.is_none() && self.update_success;
        let label = self
            .update_ready
            .clone()
            .or_else(|| success.then(|| format!("Updated to {}", env!("CARGO_PKG_VERSION"))))?;
        let dismissal = app_version
            .map(|v| format!("app:{v}"))
            .unwrap_or_else(|| label.clone());
        if self.update_dismissed.as_ref() == Some(&dismissal) {
            return None;
        }
        let pill = div()
            .flex_none()
            .h(settings::z(UPDATE_PILL_HEIGHT))
            .pl(settings::z(14.0))
            .pr(settings::z(6.0))
            .flex()
            .items_center()
            .gap(settings::z(10.0))
            .bg(c("popover"))
            .border_1()
            .border_color(c("border"))
            .rounded_full()
            .shadow_lg()
            .occlude()
            .text_size(settings::z(13.0))
            .child(div().text_color(c("foreground")).child(label.clone()))
            .when(app_ready, |pill| {
                pill.child(
                    div()
                        .id("update-restart")
                        .h(settings::z(24.0))
                        .px(settings::z(10.0))
                        .flex()
                        .items_center()
                        .rounded_full()
                        .cursor_pointer()
                        .bg(c("accent"))
                        .text_color(c("accent_foreground"))
                        .font_weight(FontWeight::SEMIBOLD)
                        .hover(|s| s.opacity(0.9))
                        .child("Restart")
                        .on_click(
                            cx.listener(|this, _, w, cx| this.run("app.update", json!({}), w, cx)),
                        ),
                )
            })
            .child(
                div()
                    .id("update-notes")
                    .px(settings::z(6.0))
                    .cursor_pointer()
                    .text_color(c("accent"))
                    .child(if app_ready || success {
                        "What changed"
                    } else {
                        "Open Updates"
                    })
                    .on_click(cx.listener(move |this, _, w, cx| {
                        if success {
                            this.update_success = false;
                        }
                        this.run("app.settings", json!({ "section": "updates" }), w, cx);
                    })),
            )
            .child(
                div()
                    .id("update-dismiss")
                    .size(settings::z(24.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .cursor_pointer()
                    .text_color(c("dim"))
                    .hover(|s| s.bg(c("raised")).text_color(c("foreground")))
                    .child("×")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.update_dismissed = Some(dismissal.clone());
                        cx.notify();
                    })),
            );
        Some(pill.into_any_element())
    }
}

/// A view drawn again only when it changed: a terminal's output then
/// redraws that terminal, not every mod and pane in the window.
pub(crate) fn cached<V: Render>(view: &Entity<V>) -> AnyElement {
    view.clone()
        .cached(StyleRefinement::default().size_full())
        .into_any_element()
}

pub(crate) fn shown_terminal(view: &Entity<TerminalView>, cx: &App) -> AnyElement {
    view.read(cx).mark_shown();
    cached(view)
}

fn remember_pane(history: &mut Vec<String>, id: &str) {
    if history.last().is_some_and(|last| last == id) {
        return;
    }
    history.retain(|pane| pane != id);
    history.push(id.to_owned());
}

/// Prefer the most recently focused pane along the nearest edge. Unvisited
/// panes fall back to overlap and layout order, ignoring subpixel split noise.
fn nearest(
    cur: Bounds<Pixels>,
    dir: &str,
    candidates: impl IntoIterator<Item = (String, Bounds<Pixels>)>,
    history: &[String],
) -> Option<String> {
    let overlap = |a0: Pixels, a1: Pixels, b0: Pixels, b1: Pixels| {
        f32::from(a1.min(b1) - a0.max(b0)).max(0.0)
    };
    let cmp = |a: f32, b: f32| {
        if (a - b).abs() < 1.0 {
            std::cmp::Ordering::Equal
        } else {
            a.total_cmp(&b)
        }
    };
    candidates
        .into_iter()
        .filter_map(|(id, r)| {
            let (gap, ov) = match dir {
                "left" => (
                    f32::from(cur.left() - r.right()),
                    overlap(cur.top(), cur.bottom(), r.top(), r.bottom()),
                ),
                "right" => (
                    f32::from(r.left() - cur.right()),
                    overlap(cur.top(), cur.bottom(), r.top(), r.bottom()),
                ),
                "up" => (
                    f32::from(cur.top() - r.bottom()),
                    overlap(cur.left(), cur.right(), r.left(), r.right()),
                ),
                _ => (
                    f32::from(r.top() - cur.bottom()),
                    overlap(cur.left(), cur.right(), r.left(), r.right()),
                ),
            };
            let recent = history.iter().position(|pane| pane == &id);
            (gap > -2.0 && ov > 0.0).then_some((gap, recent, ov, id))
        })
        .reduce(|best, next| {
            if cmp(next.0, best.0)
                .then(best.1.cmp(&next.1))
                .then(cmp(best.2, next.2))
                .is_lt()
            {
                next
            } else {
                best
            }
        })
        .map(|(_, _, _, id)| id)
}

fn position_popup(at: Point<Pixels>, body: Stateful<Div>) -> Anchored {
    anchored()
        .position(point(at.x.max(px(8.0)), at.y.max(px(8.0))))
        .snap_to_window_with_margin(px(8.0))
        .child(body)
}

/// An overlay's blocks get ids of their own (`<overlay>/<id>`), and its mods learn the overlay.
fn overlay_layout(mut n: Node, overlay: &str) -> Node {
    fn walk(n: &mut Node, overlay: &str, seq: &mut usize) {
        *seq += 1;
        n.id = if n.id.is_empty() {
            format!("ov{overlay}/{seq}")
        } else {
            format!("ov{overlay}/{}", n.id)
        };
        if let Kind::Block {
            content: Content::Mod { props, .. },
        } = &mut n.kind
        {
            if !props.is_object() {
                *props = json!({});
            }
            props["overlay"] = json!(overlay);
        }
        for c in n.children_mut().into_iter().flatten() {
            walk(c, overlay, seq);
        }
    }
    walk(&mut n, overlay, &mut 0);
    n
}

/// What a terminal's folder last said about its repo, and what ran there then.
struct FolderCheck {
    at: Instant,
    cwd: String,
    busy: bool,
    /// A repo, or git couldn't say (a machine unreachable): worth a look again.
    repo: bool,
}

/// Changes made outside Herdr (a commit in another app): looked for this often,
/// in repos, while the window is in front.
const FOLDER_FALLBACK: Duration = Duration::from_secs(60);

/// An agent working, or a program other than the shell in front (an agent
/// between turns isn't, even started from a shell).
fn busy(rec: &Value) -> bool {
    let program = |k: &str| rec["program"][k].as_bool() == Some(true);
    rec["status"] == "working" || !(program("shell") || program("agent"))
}

/// Whether to ask a terminal's folder for its repo and branch again: only when
/// the answer could have changed. It moved, a command or an agent's turn just
/// ended there (a checkout, a commit), or a repo's fallback is due.
fn recheck(last: Option<&FolderCheck>, cwd: &str, busy: bool, active: bool) -> bool {
    let Some(last) = last else { return true };
    last.cwd != cwd
        || (last.busy && !busy)
        || (active && last.repo && last.at.elapsed() > FOLDER_FALLBACK)
}

/// Set once the app starts quitting, the OS ending the session included: the
/// saved layout stays as it was.
pub static QUITTING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The repo a folder is in (a worktree counts as its main checkout's), else the
/// folder itself, and the branch; and whether it is a repo (or git couldn't say).
fn folder_info(cwd: &str, home: &str, on: Option<&str>) -> (model::FolderInfo, bool) {
    let none = model::FolderInfo {
        top: cwd.into(),
        branch: None,
    };
    if on.is_none() && cwd == home {
        return (none, false);
    }
    let args = [
        "-C",
        cwd,
        "rev-parse",
        "--show-toplevel",
        "--abbrev-ref",
        "HEAD",
    ]
    .map(str::to_owned);
    let ran = match on {
        Some(m) => mods::run_remote(m, "git", &args, None)
            .ok()
            .map(|(code, out, err)| (code == 0, out, err)),
        None => crate::spawn::command("git")
            .args(&args)
            .output()
            .ok()
            .map(|o| (o.status.success(), o.stdout, o.stderr)),
    };
    let Some((true, out, _)) = ran else {
        // Only git's own "no" means no repo; a failed run, a repo without commits
        // or one git won't read are asked again.
        let no = ran.is_some_and(|(_, _, err)| {
            String::from_utf8_lossy(&err)
                .to_lowercase()
                .contains("not a git repository")
        });
        return (none, !no);
    };
    let out: Vec<String> = String::from_utf8_lossy(&out)
        .lines()
        .map(str::to_owned)
        .collect();
    let [top, head] = out.as_slice() else {
        return (none, true);
    };
    let branch = (head != "HEAD").then(|| head.clone());
    (
        model::FolderInfo {
            top: top.clone(),
            branch,
        },
        true,
    )
}

fn terminal_block<'a>(chrome: &'a Node, focused: Option<&str>) -> Option<&'a Node> {
    let id = focused?;
    chrome
        .visible_blocks()
        .into_iter()
        .find(|n| n.id == id && n.terminal().is_some())
}

/// The terminal block `id` in a window's layout (an overlay with blocks).
fn overlay_terminal_block<'a>(overlays: &'a [Overlay], id: Option<&str>) -> Option<&'a Node> {
    let id = id?;
    overlays
        .iter()
        .filter_map(|o| o.layout.as_ref())
        .find_map(|l| {
            l.visible_blocks()
                .into_iter()
                .find(|n| n.id == id && n.terminal().is_some())
        })
}

#[derive(Debug, PartialEq)]
enum SwapBy<'a> {
    Direction(&'a str),
    Target(&'a str),
}

fn swap_with_neighbor(
    model: &mut Model,
    from: &str,
    explicit: bool,
    neighbor: Option<String>,
) -> Result<(), String> {
    if explicit
        && model
            .tab_of(from)
            .and_then(|c| c.root.find(from))
            .is_none_or(|n| !n.is_pane())
    {
        return Err(format!("no pane {from:?}"));
    }
    let shown = model
        .active_tab()
        .is_some_and(|c| c.shown().visible_blocks().iter().any(|n| n.id == from));
    if explicit && !shown {
        return Err(format!(
            "pane.swap direction needs a pane in the shown tab, not {from:?}"
        ));
    }
    if let Some(to) = neighbor
        && let Some(ctx) = model.tab_of(from).map(|c| c.id.clone())
        && let Some(c) = model.tab_mut(&ctx)
    {
        c.root.swap(from, &to);
    }
    Ok(())
}

fn swap_by(args: &Value) -> Result<SwapBy<'_>, String> {
    if args
        .get("direction")
        .is_some_and(|d| !d.is_string() && !d.is_null())
    {
        return Err("pane.swap direction must be a string (or null to omit it)".into());
    }
    match (
        AppWindow::arg(args, "direction"),
        AppWindow::arg(args, "target"),
    ) {
        (Some(_), Some(_)) => Err("pane.swap takes direction or target, not both".into()),
        (None, None) => Err("pane.swap needs direction or target".into()),
        (None, Some(target)) => Ok(SwapBy::Target(target)),
        (Some(dir @ ("left" | "right" | "up" | "down")), None) => Ok(SwapBy::Direction(dir)),
        (Some(dir), None) => Err(format!(
            "pane.swap direction is left, right, up or down, not {dir:?}"
        )),
    }
}

fn needs_model_pane(name: &str, args: &Value) -> bool {
    match name {
        "pane.split" | "pane.close" | "pane.zoom" | "pane.swap" | "pane.rename" | "pane.resize"
        | "terminal.show" => AppWindow::arg(args, "pane").is_none(),
        "pane.go" => true,
        "terminal.open" | "terminal.keep" => {
            matches!(AppWindow::arg(args, "place"), Some("right" | "down"))
        }
        _ => false,
    }
}

/// A failed implicit folder gets one retry in the machine's home, without local probes.
fn run_following_folder(
    mut folder: String,
    follow: bool,
    on: Option<&str>,
    mut run: impl FnMut(Option<String>) -> anyhow::Result<String>,
) -> anyhow::Result<(String, String)> {
    let result = run(Some(folder.clone()).filter(|f| !f.is_empty()));
    let address = match result {
        // A missing folder and a missing program both report spawn_failed. The holder's
        // timeout may still create a terminal, so never retry that ambiguous outcome.
        Err(e)
            if follow
                && !folder.is_empty()
                && crate::hc::error_kind(&e) == Some("spawn_failed")
                && !format!("{e:#}").contains("the holder did not answer") =>
        {
            folder = if on.is_some() { String::new() } else { home() };
            run(Some(folder.clone()).filter(|f| !f.is_empty()))?
        }
        result => result?,
    };
    Ok((address, folder))
}

fn new_space_machine(args: &Value, person: bool, model: &Model) -> Option<String> {
    args.get("machine")
        .and_then(Value::as_str)
        .or_else(|| {
            if person {
                model.active_space().and_then(|s| s.machine.as_deref())
            } else {
                None
            }
        })
        .filter(|m| !m.is_empty())
        .map(str::to_owned)
}

fn home() -> String {
    mods::home().to_string_lossy().into_owned()
}

fn mod_overlay(dir: &std::path::Path) -> Value {
    let meta: Value = std::fs::read_to_string(dir.join("mod.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    meta.get("overlay")
        .cloned()
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}))
}

fn terminal_menu_spec(name: &str, defaults: &Value, tab: &str, target: Value) -> Value {
    json!({ "mod": name, "kind": "popup",
        "width": defaults.get("width").and_then(Value::as_f64).unwrap_or(220.0),
        "height": defaults.get("height").and_then(Value::as_f64).unwrap_or(260.0),
        "props": { "tab": tab, "target": target } })
}

fn num_in(v: &Value, k: &str) -> f32 {
    v.get(k).and_then(Value::as_f64).unwrap_or(0.0) as f32
}

/// A floating mod's slot and copy (it's told its float id). `visible` and
/// `owned_mods` must build the same, or a kept copy is dropped.
fn float_mod(id: &str, name: &str, props: &Value) -> (String, Instance) {
    let mut props = if props.is_object() {
        props.clone()
    } else {
        json!({})
    };
    props["float"] = json!(id);
    (
        floats::slot(id),
        Instance {
            name: name.to_owned(),
            props,
        },
    )
}

/// A pane header's slot and copy, told which pane it sits on (a mod pane has no terminal).
fn pane_header_mod(n: &Node, name: &str, props: &Value) -> (String, Instance) {
    let mut props = if props.is_object() {
        props.clone()
    } else {
        json!({})
    };
    props["pane"] = json!(n.id);
    props["terminal"] = json!(n.terminal());
    (
        format!("{}#frame", n.id),
        Instance {
            name: name.to_owned(),
            props,
        },
    )
}

/// Every node shown on screen (hidden ones and inactive stack children skipped).
fn visible_nodes(n: &Node) -> Vec<&Node> {
    if n.hidden {
        return vec![];
    }
    let mut out = vec![n];
    match &n.kind {
        Kind::Stack { .. } => {
            if let Some(c) = n.active_child() {
                out.extend(visible_nodes(c));
            }
        }
        _ => {
            for c in n.children() {
                out.extend(visible_nodes(c));
            }
        }
    }
    out
}

fn fill_ids(n: &mut Node, m: &mut Model) {
    n.fill_ids(&mut || m.fresh_id("n"));
}

/// Puts a block along one side of the chrome.
fn dock(root: &mut Node, block: Node, place: &str, wrapper_id: String) {
    let axis = if matches!(place, "top" | "bottom") {
        Axis::Column
    } else {
        Axis::Row
    };
    let first = matches!(place, "left" | "top");
    if root.axis() == Some(axis) {
        let c = root.children_mut().unwrap();
        if first {
            c.insert(0, block)
        } else {
            c.push(block)
        }
        return;
    }
    let mut old = std::mem::replace(root, Node::new("", Kind::Row { children: vec![] }));
    let toast = old.toast.take();
    let terminal_menu = old.terminal_menu.take();
    let link_handlers = std::mem::take(&mut old.link_handlers);
    let options = old.options.take();
    let children = if first {
        vec![block, old]
    } else {
        vec![old, block]
    };
    let mut wrapper = Node::container(wrapper_id, axis, children);
    wrapper.options = options;
    wrapper.toast = toast;
    wrapper.terminal_menu = terminal_menu;
    wrapper.link_handlers = link_handlers;
    wrapper.divider = Some(Divider {
        width: 1.0,
        color: "border".into(),
        hover: None,
        active: None,
    });
    *root = wrapper;
}

fn sized(slot: Div, n: &Node, axis: Axis, total_weight: f32) -> Div {
    let mut slot = slot;
    let row = axis == Axis::Row;
    match n.size {
        Some(Span::Px { px: v }) => {
            slot = slot.flex_none();
            slot = if row {
                slot.w(settings::z(v)).h_full()
            } else {
                slot.h(settings::z(v)).w_full()
            };
        }
        _ => {
            let w = pane_size::weight(n);
            let s = slot.style();
            s.flex_grow = Some(w / total_weight);
            s.flex_shrink = Some(1.0);
            s.flex_basis = Some(relative(0.).into());
            slot = if row { slot.h_full() } else { slot.w_full() };
        }
    }
    if let Some(min) = n.min {
        slot = if row {
            slot.min_w(settings::z(min))
        } else {
            slot.min_h(settings::z(min))
        };
    }
    if let Some(max) = n.max {
        slot = if row {
            slot.max_w(settings::z(max))
        } else {
            slot.max_h(settings::z(max))
        };
    }
    slot
}

/// What a terminal runs now (core's `foreground`), else what it started with.
fn legacy_terminal_core(
    address: &str,
    hello: &Value,
    documents: &BTreeMap<String, crate::mirror_sync::Slot>,
) -> bool {
    match address.split_once('/') {
        Some((machine, _)) => documents
            .get(machine)
            .is_some_and(|slot| slot.legacy_child_lifetime),
        None => crate::hc::legacy_child_lifetime(&hello["version"]),
    }
}

fn kill_targets(
    mut doomed: Vec<String>,
    model: &Model,
    live: &HashMap<String, Value>,
    walk: impl Fn(&str) -> bool,
) -> Vec<String> {
    let mut i = 0;
    while i < doomed.len() {
        let parent = doomed[i].clone();
        i += 1;
        if !walk(&parent) {
            continue;
        }
        for (addr, rec) in live {
            if rec["parent"].as_str() == Some(parent.as_str())
                && walk(addr)
                && !doomed.contains(addr)
                && model.pane_of(addr).is_none()
                && !rec
                    .pointer("/labels/herdr.space")
                    .and_then(Value::as_str)
                    .is_some_and(|space| !space.is_empty())
            {
                doomed.push(addr.clone());
            }
        }
    }
    doomed
}

fn running_argv(rec: &serde_json::Map<String, Value>) -> Option<&Value> {
    rec.get("foreground")
        .and_then(|f| f.get("argv"))
        .filter(|a| a.as_array().is_some_and(|a| !a.is_empty()))
        .or_else(|| rec.get("argv"))
}

// Automatic adoption must produce the same document on every screen.
fn adoption_id(model: &Model, prefix: &str, address: &str) -> String {
    let machine = address.split_once('/').map(|(m, _)| m);
    let terminal = crate::mirror::local(address, machine);
    let base = crate::mirror::qualify(&format!("adopt:{prefix}:{terminal}"), machine);
    let occupied = |id: &str| {
        model.space(id).is_some()
            || model.tab(id).is_some()
            || model.tabs().any(|tab| tab.root.find(id).is_some())
    };
    let mut id = base.clone();
    let mut suffix = 1;
    while occupied(&id) {
        id = format!("{base}:{suffix}");
        suffix += 1;
    }
    id
}

fn adopt_layout(
    model: &mut Model,
    addr: &str,
    space: &str,
    ctx: Option<&str>,
    folder: impl FnOnce() -> String,
) {
    if model.pane_of(addr).is_some() {
        return;
    }

    let pane = adoption_id(model, "p", addr);
    let ctx_id = ctx
        .map(str::to_owned)
        .unwrap_or_else(|| adoption_id(model, "tb", addr));
    if model.space(space).is_none() {
        let active = model.active.clone();
        model.add_space(space, "", &folder(), Tab::new(&ctx_id, "", &pane, addr));
        model.space_mut(space).unwrap().machine = addr.split_once('/').map(|(m, _)| m.to_owned());
        model.active = active.or_else(|| Some(space.to_owned()));
    } else if let Some(target) = model
        .tab(&ctx_id)
        .and_then(|tab| tab.root.panes().last().map(|pane| pane.id.clone()))
    {
        let container = adoption_id(model, "s", addr);
        model.tab_mut(&ctx_id).unwrap().root.split(
            &target,
            Axis::Row,
            model::pane(&pane, addr),
            container,
        );
    } else {
        model.add_tab_unselected(space, Tab::new(&ctx_id, "", &pane, addr));
    }
}

/// Whether the core's record still puts a terminal in this space and tab and
/// it still runs. A listing taken just before it ended still shows it running,
/// and labels outlive the program: putting it back would show a dead pane.
fn adoptable(record: &Value, space: &str, tab: Option<&str>, machine: Option<&str>) -> bool {
    let label = record
        .pointer("/labels/herdr.space")
        .and_then(Value::as_str);
    let labeled_tab = record
        .pointer("/labels/herdr.tab")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    record["state"] == "live"
        && label == Some(crate::mirror::local(space, machine))
        && labeled_tab == tab.map(|t| crate::mirror::local(t, machine))
}

fn program_of(report: &Value, argv: Option<&Value>) -> Value {
    let app = report.get("app").and_then(Value::as_str);
    let argv: Vec<String> = argv
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|a| a.as_str().map(str::to_owned))
        .collect();
    crate::programs::of(app, &argv)
}

fn apply_look(el: Div, n: &Node, focused: bool) -> Div {
    let mut el = el;
    let focus = n.focus.as_ref().filter(|_| focused);
    if let Some(bg) = focus.and_then(|f| f.background.as_ref()) {
        el = el.bg(layout_color(bg));
    } else if let Some(bg) = &n.background {
        el = paint(el, bg);
    }
    if let Some(line) = pane_size::node_border(n, focused) {
        el = el
            .border(settings::z(line.width))
            .border_color(c(&line.color));
    }
    if let Some(r) = n.radius {
        el = el.rounded(settings::z(r));
    }
    if n.padding.is_some() {
        let (y, x) = pane_size::padding(n);
        el = el.py(settings::z(y)).px(settings::z(x));
    }
    shadow(el, n.shadow.as_deref())
}

/// A color or gradient paints the element; an image is a layer behind
/// whatever comes after it (call before adding content).
fn paint(el: Div, bg: &Paint) -> Div {
    match bg {
        Paint::Color(name) => el.bg(layout_color(name)),
        Paint::Gradient {
            gradient: [a, b],
            angle,
        } => el.bg(linear_gradient(
            *angle,
            linear_color_stop(c(a), 0.),
            linear_color_stop(c(b), 1.),
        )),
        Paint::Image { image, fit } => {
            let fit = match fit {
                Fit::Cover => ObjectFit::Cover,
                Fit::Contain => ObjectFit::Contain,
            };
            el.child(
                img(mods::app_dir().join(image))
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .object_fit(fit),
            )
        }
    }
}

fn shadow(el: Div, s: Option<&str>) -> Div {
    match s {
        Some("sm") => el.shadow_sm(),
        Some("md") => el.shadow_md(),
        Some("lg") => el.shadow_lg(),
        _ => el,
    }
}

impl Render for AppWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::bench::count(&crate::bench::WINDOW);
        let _timed = crate::bench::timed(&crate::bench::WINDOW_US);
        crate::bench::frame_start();
        crate::terminal::next_frame(window.window_handle().window_id());
        window.set_rem_size(px(settings::ui_font_size()));
        // A terminal the person clicked into becomes the focused pane.
        let clicked = self
            .terms
            .iter()
            .find(|(_, t)| t.focus.is_focused(window))
            .map(|(id, _)| id.clone());
        if clicked.is_some() && self.focused_block.take().is_some() {
            self.publish(cx);
        }
        // A window's terminal with the keyboard is what focused() reports; the pane under it stays.
        let in_window =
            overlay_terminal_block(&self.overlays, clicked.as_deref()).map(|n| n.id.clone());
        if in_window != self.window_terminal {
            self.window_terminal = in_window;
            self.publish(cx);
        }
        if let Some(id) = clicked
            && self.focused_pane.as_deref() != Some(id.as_str())
            && (self.model.tab_of(&id).is_some()
                || terminal_block(self.shown_chrome(), Some(&id)).is_some())
        {
            self.model.focus_pane(&id);
            self.focused_pane = Some(id);
            self.synced_model_pane = self.model.focused_pane();
            self.publish(cx);
        }
        self.publish_focused_selection(window, cx);
        self.tick_floats(window);
        self.apply_titlebar(window);
        self.apply_blur(window, cx);
        if mods::publish_window(self.window_json(window)) {
            self.refresh_snapshot_mods(cx);
        }
        // On these platforms GPUI keeps the last in-window position after pointer exit.
        // On macOS is_window_hovered reports keyboard focus.
        self.divider_window_hovered = !cfg!(any(
            target_os = "linux",
            target_os = "windows",
            target_os = "freebsd"
        )) || window.is_window_hovered();
        // Mods can reorder agents without a window command.
        if self.shows_agent() {
            self.sync_terminal_padding(cx);
        }
        let focused = self.focused_path(window, cx);
        let mut rendered_dividers = HashSet::new();
        let background = layout_color("background");
        let scope = corners::Scope::root(self.chrome.window_blur, background);
        let tree = self.render_node(
            self.shown_chrome(),
            &focused,
            None,
            scope,
            &mut rendered_dividers,
            cx,
        );
        let tree = self.window_frame(tree, window, cx);
        let overlays = self.render_overlays(window.viewport_size(), &mut rendered_dividers, cx);
        // GPUI drops a removed handle without sending its hover-leave callback.
        self.divider_hover
            .retain(|key| rendered_dividers.contains(key));
        let tracker = self.float_tracker(cx);
        let win_tracker = self.window_tracker(cx);
        let pane_drag = self.pane_drag_layer(cx);
        div()
            .id("herdr")
            .track_focus(&self.focus)
            // `layout:<name>` key sections apply while that layout shows.
            .key_context(key_context("Herdr", "layout", &self.layout_name))
            .size_full()
            .relative()
            .bg(background)
            .text_color(c("foreground"))
            .font_family(settings::get().ui_font_family.clone())
            .on_action(cx.listener(|this, a: &ShellAction, w, cx| {
                #[cfg(any(target_os = "macos", test))]
                if matches!(a.id(), "terminal.copy" | "terminal.paste")
                    && crate::macos::dispatch_edit(
                        a,
                        this.terms
                            .values()
                            .any(|t| t.view.read(cx).owns_keyboard_focus(w, cx)),
                        w,
                        cx,
                    )
                {
                    return;
                }
                // Nothing selected: the copy chord goes to the program (#216).
                if a.id() == "terminal.copy" {
                    if !this.copy_key(w, cx) {
                        cx.propagate();
                    }
                    return;
                }
                this.run_action(a.id(), w, cx);
            }))
            .on_action(cx.listener(
                |this, a: &crate::keys::CommandBinding, w, cx| match a.command() {
                    Ok((name, args)) => {
                        #[cfg(target_os = "macos")]
                        if let Some(action) = crate::macos::action(&name) {
                            w.dispatch_action(action, cx);
                            return;
                        }
                        this.run_key(&name, args, w, cx);
                    }
                    Err(error) => this.command_error("Key binding", &error, w, cx),
                },
            ))
            // Ctrl (Cmd) alone shows links in the pane under the pointer, focused or not.
            .on_modifiers_changed(cx.listener(|this, _: &ModifiersChangedEvent, _, cx| {
                for t in this.terms.values() {
                    if t.view.read(cx).hovered() {
                        t.view.update(cx, |_, cx| cx.notify());
                    }
                }
            }))
            .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                if ev.keystroke.key == "escape" {
                    if this.pane_drag.is_some() {
                        this.cancel_pane_drag(cx);
                        cx.stop_propagation();
                    } else if cx.stop_active_drag(window) {
                        cx.stop_propagation();
                    }
                }
            }))
            .capture_any_mouse_down(
                cx.listener(|this, ev: &MouseDownEvent, _, _| this.pointer = ev.position),
            )
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, window, cx| {
                this.drag_window(ev, window);
                if this.drag.is_none() {
                    return;
                }
                if ev.pressed_button != Some(MouseButton::Left) {
                    this.finish_divider_drag(window, cx);
                    return;
                }
                this.drag_to(ev.position);
                cx.notify();
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.drag_from = None;
                    this.finish_divider_drag(window, cx);
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.finish_divider_drag(window, cx);
                }),
            )
            .child(tree)
            .children(overlays)
            .children(tracker)
            .children(win_tracker)
            .child(pane_drag)
            .child(crate::bench::frame_end())
    }
}

fn invalidate_asset(path: &std::path::Path, window: &mut Window, cx: &mut gpui::App) {
    let key = herdr_shell::AppAssets::cache_key(&path.to_string_lossy());
    invalidate_image(&gpui::Resource::Embedded(key.clone()), window, cx);
    window.invalidate_svg(&key);
}

fn invalidate_image(resource: &gpui::Resource, window: &mut Window, cx: &mut gpui::App) {
    if let Some(Ok(old)) = cx.cached_asset::<gpui::ImgResourceLoader>(resource) {
        cx.drop_image(old, Some(window));
    }
    cx.remove_asset::<gpui::ImgResourceLoader>(resource);
}

/// The changed paths, plus the files inside changed mod folders (a folder
/// renamed into place arrives as one event). Runs on the UI thread: skips what
/// the watcher ignores (hidden, `node_modules`) and stops at a mod-sized limit.
fn changed_asset_paths(
    home: &std::path::Path,
    changed: &[std::path::PathBuf],
) -> Vec<std::path::PathBuf> {
    const MAX_FILES: usize = 2000;
    let mut paths: std::collections::BTreeSet<_> = changed.iter().cloned().collect();
    let mut seen = std::collections::HashSet::new();
    let mut pending: Vec<_> = changed
        .iter()
        .filter(|p| p.starts_with("mods"))
        .cloned()
        .collect();
    while let Some(path) = pending.pop() {
        // Do not follow symlinks out of the mod folder (or into a cycle).
        if !seen.insert(path.clone())
            || !home
                .join(&path)
                .symlink_metadata()
                .is_ok_and(|m| m.is_dir())
        {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(home.join(&path)) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with('.') || name == "node_modules" {
                continue;
            }
            let child = path.join(&*name);
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                pending.push(child);
            } else if paths.len() < MAX_FILES {
                paths.insert(child);
            } else {
                return paths.into_iter().collect();
            }
        }
    }
    paths.into_iter().collect()
}

fn reconcile_core_update_error(dismissed: &mut Option<String>, core: &crate::update::CoreInfo) {
    if core
        .error
        .as_ref()
        .is_some_and(|error| dismissed.as_ref() != Some(error))
        || (!core.updating && core.error.is_none())
    {
        *dismissed = None;
    }
}

#[cfg(test)]
mod tests {
    use gpui::prelude::*;
    use gpui::{Context, IntoElement, Render, TestAppContext, Window, div, point, px, size};

    #[test]
    fn the_window_is_blurred_see_through_or_opaque() {
        use super::titlebar::window_background;
        use crate::settings::Settings;
        use gpui::WindowBackgroundAppearance::{Blurred, Opaque, Transparent};
        let glass = |blur| Settings {
            glass: true,
            blur,
            ..Settings::default()
        };
        assert_eq!(
            window_background(false, &Settings::default()),
            (Opaque, None)
        );
        assert_eq!(
            window_background(true, &Settings::default()),
            (Blurred, None),
            "the layout's window_blur, the system's radius"
        );
        assert_eq!(
            window_background(false, &glass(12.0)),
            (Blurred, Some(12.0))
        );
        assert_eq!(window_background(false, &glass(0.0)), (Transparent, None));
        assert_eq!(
            window_background(true, &glass(0.0)),
            (Blurred, None),
            "the layout asks for blur"
        );
    }

    #[test]
    fn a_see_through_quick_terminal_clears_the_layouts_backdrop_only() {
        use super::{c, layout_color};
        use crate::settings::{self, Settings};
        settings::set(Settings::default());
        for name in ["background", "canvas", "chrome", "#ff0000"] {
            assert_eq!(layout_color(name), c(name), "{name} solid without glass");
        }
        settings::set(Settings {
            glass: true,
            ..Settings::default()
        });
        for name in ["background", "canvas"] {
            assert_eq!(layout_color(name).a, 0.0, "{name} clear with glass");
            assert_eq!(c(name).a, 1.0, "{name} stays solid for mods and panels");
        }
        for name in ["chrome", "surface", "#ff0000"] {
            assert_eq!(layout_color(name), c(name), "{name} untouched with glass");
        }
    }

    #[test]
    fn close_only_walks_hidden_children_on_older_cores() {
        use super::{Model, Tab, kill_targets, legacy_terminal_core};
        use serde_json::json;

        let mut model = Model::default();
        model.add_space("s", "", "", Tab::new("tab", "", "pane", "old/t4"));
        let live = [
            ("t2", json!({"parent": "t1", "die_with_parent": false})),
            (
                "old/t2",
                json!({"parent": "old/t1", "die_with_parent": false}),
            ),
            ("old/t3", json!({"parent": "old/t2"})),
            ("old/t4", json!({"parent": "old/t1"})),
            ("old/t5", json!({"parent": "old/t4"})),
            (
                "old/t6",
                json!({"parent": "old/t1", "labels": {"herdr.space": "other"}}),
            ),
            (
                "new/t2",
                json!({"parent": "new/t1", "die_with_parent": false}),
            ),
            (
                "new/t3",
                json!({"parent": "old/t1", "die_with_parent": false}),
            ),
        ]
        .into_iter()
        .map(|(address, record)| (address.to_owned(), record))
        .collect();
        let documents = [("old", "0.1.11"), ("new", "0.1.13")]
            .into_iter()
            .map(|(name, version)| {
                let mut slot = crate::mirror_sync::Slot::default();
                slot.legacy_child_lifetime = crate::hc::legacy_child_lifetime(&json!(version));
                (name.to_owned(), slot)
            })
            .collect();
        let close = |version| {
            let hello = json!({"version": version});
            let roots = ["t1", "old/t1", "new/t1"].map(str::to_owned).to_vec();
            let mut targets = kill_targets(roots, &model, &live, |address| {
                legacy_terminal_core(address, &hello, &documents)
            });
            targets.sort();
            targets
        };
        assert_eq!(
            close("hc 0.1.12"),
            ["new/t1", "old/t1", "old/t2", "old/t3", "t1", "t2"]
        );
        assert_eq!(
            close("hc 0.1.13"),
            ["new/t1", "old/t1", "old/t2", "old/t3", "t1"]
        );
    }

    #[test]
    fn core_error_dismissal_survives_failed_retries_but_resets_after_recovery() {
        let mut dismissed = Some("connection closed".to_owned());
        let mut core = crate::update::CoreInfo {
            updating: true,
            ..Default::default()
        };
        super::reconcile_core_update_error(&mut dismissed, &core);
        assert!(dismissed.is_some());
        core.updating = false;
        core.error = Some("connection closed".into());
        super::reconcile_core_update_error(&mut dismissed, &core);
        assert_eq!(dismissed, core.error);
        core.error = None;
        super::reconcile_core_update_error(&mut dismissed, &core);
        assert!(dismissed.is_none());
        core.error = Some("connection closed".into());
        super::reconcile_core_update_error(&mut dismissed, &core);
        assert_ne!(dismissed, core.error);
        dismissed = core.error.clone();
        core.error = Some("checksum mismatch".into());
        super::reconcile_core_update_error(&mut dismissed, &core);
        assert!(dismissed.is_none());
    }

    #[test]
    fn going_back_into_a_split_column_takes_its_top_pane_whatever_the_fractions() {
        let r = |x: f32, y: f32, w: f32, h: f32| {
            gpui::Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
        };
        // An odd height splits into halves a fraction apart, the bottom one larger.
        let column = || {
            vec![
                ("top".to_owned(), r(0.0, 0.0, 400.0, 300.4)),
                ("bottom".to_owned(), r(0.0, 300.4, 400.0, 300.6)),
            ]
        };
        assert_eq!(
            super::nearest(r(401.0, 0.0, 399.0, 601.0), "left", column(), &[]).as_deref(),
            Some("top")
        );
        // More overlap by a pixel or more still decides.
        assert_eq!(
            super::nearest(r(401.0, 250.0, 399.0, 351.0), "left", column(), &[]).as_deref(),
            Some("bottom")
        );
        // A visited pane wins even when an unvisited pane has more overlap.
        assert_eq!(
            super::nearest(
                r(401.0, 250.0, 399.0, 351.0),
                "left",
                column(),
                &["top".to_owned()]
            )
            .as_deref(),
            Some("top")
        );
    }

    #[test]
    fn directional_round_trips_return_to_the_recent_pane_in_either_split() {
        let r = |x: f32, y: f32, w: f32, h: f32| {
            gpui::Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
        };
        for (a, b, other, out, back) in [
            (
                r(0.0, 0.0, 400.0, 300.4),
                r(0.0, 300.4, 400.0, 300.6),
                r(401.0, 0.0, 399.0, 601.0),
                "right",
                "left",
            ),
            (
                r(0.0, 0.0, 300.4, 400.0),
                r(300.4, 0.0, 300.6, 400.0),
                r(0.0, 401.0, 601.0, 399.0),
                "down",
                "up",
            ),
        ] {
            let split = || vec![("a".to_owned(), a), ("b".to_owned(), b)];
            assert_eq!(
                super::nearest(other, back, split(), &[]).as_deref(),
                Some("a")
            );
            let mut history = Vec::new();
            for (id, bounds) in [("a", a), ("b", b), ("a", a)] {
                super::remember_pane(&mut history, id);
                assert_eq!(
                    super::nearest(bounds, out, vec![("other".to_owned(), other)], &history)
                        .as_deref(),
                    Some("other")
                );
                super::remember_pane(&mut history, "other");
                assert_eq!(
                    super::nearest(other, back, split(), &history).as_deref(),
                    Some(id)
                );
                super::remember_pane(&mut history, id);
            }
            assert_eq!(history.len(), 3);
            // Recency cannot select a pane outside the requested direction.
            assert_eq!(super::nearest(other, out, split(), &history), None);
        }
    }

    #[test]
    fn terminal_folders_retry_only_definite_spawn_failures_in_home() {
        let failed = |message| {
            anyhow::Error::new(crate::hc::RpcError(
                serde_json::json!({"message": message, "data": {"kind": "spawn_failed"}}),
            ))
        };
        let mut folders = Vec::new();
        let result = super::run_following_folder("deleted".into(), true, None, |folder| {
            folders.push(folder.clone());
            if folder.as_deref() == Some("deleted") {
                Err(failed("invalid directory"))
            } else {
                Ok("t2".into())
            }
        })
        .unwrap();
        assert_eq!(folders, vec![Some("deleted".into()), Some(super::home())]);
        assert_eq!(result, ("t2".into(), super::home()));
        let result =
            super::run_following_folder("/remote/deleted".into(), true, Some("remote"), |folder| {
                if folder.is_some() {
                    Err(failed("invalid directory"))
                } else {
                    Ok("remote/t2".into())
                }
            })
            .unwrap();
        assert_eq!(result, ("remote/t2".into(), String::new()));
        for (follow, folder, message) in [
            (false, "explicit", "invalid directory"),
            (true, "", "invalid directory"),
            (true, "inherited", "the holder did not answer"),
        ] {
            let mut calls = 0;
            assert!(
                super::run_following_folder(folder.into(), follow, None, |_| {
                    calls += 1;
                    Err(failed(message))
                })
                .is_err()
            );
            assert_eq!(calls, 1);
        }
        let mut calls = 0;
        assert!(
            super::run_following_folder("inherited".into(), true, None, |_| {
                calls += 1;
                Err(anyhow::anyhow!("lost the core"))
            })
            .is_err()
        );
        assert_eq!(calls, 1);
        let mut calls = 0;
        let result = super::run_following_folder("existing".into(), true, None, |_| {
            calls += 1;
            Ok("t1".into())
        })
        .unwrap();
        assert_eq!(calls, 1);
        assert_eq!(result, ("t1".into(), "existing".into()));
        let mut calls = 0;
        let error = super::run_following_folder("deleted".into(), true, None, |_| {
            calls += 1;
            Err(failed(if calls == 1 { "first" } else { "second" }))
        })
        .unwrap_err();
        assert_eq!(calls, 2);
        assert!(error.to_string().contains("second"));
    }

    #[test]
    fn new_spaces_follow_the_persons_active_machine_but_keep_explicit_targets() {
        use serde_json::json;
        let mut model = crate::model::Model::default();
        assert_eq!(super::new_space_machine(&json!({}), true, &model), None);
        model.add_space(
            "remote",
            "",
            "",
            crate::model::Tab::new("tab", "", "pane", "second/t1"),
        );
        model.space_mut("remote").unwrap().machine = Some("second".into());
        for args in [json!({}), json!({"machine": null})] {
            assert_eq!(
                super::new_space_machine(&args, true, &model).as_deref(),
                Some("second")
            );
            assert_eq!(super::new_space_machine(&args, false, &model), None);
        }
        for person in [true, false] {
            assert_eq!(
                super::new_space_machine(&json!({"machine": "other"}), person, &model).as_deref(),
                Some("other")
            );
            assert_eq!(
                super::new_space_machine(&json!({"machine": ""}), person, &model),
                None
            );
        }
        model.add_space(
            "local",
            "",
            "",
            crate::model::Tab::new("local-tab", "", "local-pane", "t1"),
        );
        assert_eq!(super::new_space_machine(&json!({}), true, &model), None);
        model.active = Some("remote".into());
        assert_eq!(
            super::new_space_machine(&json!({}), true, &model).as_deref(),
            Some("second")
        );
    }

    #[gpui::test]
    fn image_invalidation_drops_cached_atlas_tiles_without_loading_missing_assets(
        cx: &mut TestAppContext,
    ) {
        use gpui::{ImgResourceLoader, Resource};
        let temp = if cfg!(target_os = "linux") {
            crate::test_tmp()
        } else {
            std::env::temp_dir()
        };
        let home = temp.join(format!("herdr-image-atlas-test-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        let file = home.join("image.gif");
        let mut encoder =
            image::codecs::gif::GifEncoder::new(std::fs::File::create(&file).unwrap());
        for color in [[255, 0, 0, 255], [0, 255, 0, 255]] {
            encoder
                .encode_frame(image::Frame::new(image::RgbaImage::from_pixel(
                    2,
                    2,
                    image::Rgba(color),
                )))
                .unwrap();
        }
        drop(encoder);
        let resource = Resource::Path(file.into());
        cx.update(|cx| {
            cx.fetch_asset::<ImgResourceLoader>(&resource);
        });
        cx.background_executor.run_until_parked();
        let old = cx
            .update(|cx| cx.cached_asset::<ImgResourceLoader>(&resource))
            .unwrap()
            .unwrap();
        let context = cx.add_empty_window();
        let displayed = old.clone();
        assert_eq!(old.frame_count(), 1);
        context.draw(
            point(px(0.0), px(0.0)),
            size(px(20.0), px(20.0)),
            move |_, _| {
                gpui::canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        for frame in 0..displayed.frame_count() {
                            window
                                .paint_image(
                                    bounds,
                                    bounds,
                                    gpui::Corners::default(),
                                    displayed.clone(),
                                    frame,
                                    false,
                                )
                                .unwrap();
                        }
                    },
                )
                .size_full()
            },
        );
        context.update(|window, cx| {
            assert!(window.has_image_atlas_entry(&old));
            super::invalidate_image(&resource, window, cx);
            assert!(!window.has_image_atlas_entry(&old));
            assert!(!cx.has_asset::<ImgResourceLoader>(&resource));
            let missing = Resource::Embedded("mods/missing.png".into());
            super::invalidate_image(&missing, window, cx);
            assert!(!cx.has_asset::<ImgResourceLoader>(&missing));
        });
        std::fs::remove_dir_all(home).unwrap();
    }

    #[gpui::test]
    fn still_image_cache_is_bounded_and_avoids_repeat_downloads(cx: &mut TestAppContext) {
        use gpui::{
            ImgResourceLoader, Resource,
            http_client::{AsyncBody, FakeHttpClient, Response},
        };
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(1, 1, image::Rgba([255, 0, 0, 255]))
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        let bytes = bytes.into_inner();
        let requests = Arc::new(AtomicUsize::new(0));
        let count = requests.clone();
        cx.update(|cx| {
            cx.set_http_client(FakeHttpClient::create(move |_| {
                count.fetch_add(1, Ordering::SeqCst);
                let bytes = bytes.clone();
                async move {
                    Ok(Response::builder()
                        .status(200)
                        .body(AsyncBody::from(bytes))
                        .unwrap())
                }
            }))
        });
        let context = cx.add_empty_window();
        context.deactivate_window();
        let sources: Vec<_> = (0..130)
            .map(|id| Resource::Uri(format!("http://images.test/{id}.png").into()))
            .collect();
        for source in &sources {
            context.update(|_, cx| {
                cx.fetch_asset::<ImgResourceLoader>(source);
            });
            context.run_until_parked();
        }
        context.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        assert_eq!(
            context.update(|_, cx| sources
                .iter()
                .filter(|source| cx.has_asset::<ImgResourceLoader>(source))
                .count()),
            128
        );
        let retained = sources.last().unwrap();
        assert!(
            context
                .update(|_, cx| cx.fetch_asset::<ImgResourceLoader>(retained))
                .unwrap()
                .is_ok()
        );
        assert_eq!(requests.load(Ordering::SeqCst), 130);
        assert!(!context.update(|_, cx| cx.has_asset::<ImgResourceLoader>(&sources[0])));
        context.update(|window, cx| {
            cx.set_quit_mode(gpui::QuitMode::Explicit);
            window.remove_window();
        });
    }

    #[gpui::test]
    fn closing_last_window_releases_many_animation_sources_in_one_call(cx: &mut TestAppContext) {
        use gpui::{ImgResourceLoader, Resource, img};
        use std::sync::Arc;
        struct Images(Vec<Resource>);
        impl Render for Images {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().children(self.0.iter().enumerate().map(|(id, source)| {
                    img(gpui::ImageSource::Resource(source.clone()))
                        .id(id)
                        .size_4()
                }))
            }
        }
        let mut gif = Vec::new();
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut gif);
            for color in [[255, 0, 0, 255], [0, 255, 0, 255]] {
                encoder
                    .encode_frame(image::Frame::new(image::RgbaImage::from_pixel(
                        2,
                        2,
                        image::Rgba(color),
                    )))
                    .unwrap();
            }
        }
        let temp = if cfg!(target_os = "linux") {
            crate::test_tmp()
        } else {
            std::env::temp_dir()
        };
        let dir = temp.join(format!("herdr-many-images-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let sources: Vec<_> = (0..24)
            .map(|id| {
                let path = dir.join(format!("{id}.gif"));
                std::fs::write(&path, &gif).unwrap();
                Resource::Path(path.into())
            })
            .collect();
        let (_, context) = cx.add_window_view(|_, _| Images(sources.clone()));
        context.deactivate_window();
        context.run_until_parked();
        let mut images = context.update(|window, _| window.displayed_images());
        assert_eq!(
            images
                .iter()
                .filter(|image| image.frame_count() == 2)
                .count(),
            24
        );
        images.extend(context.update(|_, cx| {
            sources
                .iter()
                .map(|source| {
                    cx.cached_asset::<ImgResourceLoader>(source)
                        .unwrap()
                        .unwrap()
                })
                .collect::<Vec<_>>()
        }));
        let weak: Vec<_> = images.iter().map(Arc::downgrade).collect();
        drop(images);
        context.update(|window, cx| {
            cx.set_quit_mode(gpui::QuitMode::Explicit);
            window.remove_window();
        });
        assert!(
            weak.iter().all(|image| image.upgrade().is_none()),
            "one close must release every animation and its source regardless of hash order"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[gpui::test]
    fn image_tiles_wait_for_both_scenes_before_retiring(cx: &mut TestAppContext) {
        use std::sync::Arc;
        let context = cx.add_empty_window();
        let image = Arc::new(gpui::RenderImage::new(
            (0..3)
                .map(|red| {
                    image::Frame::new(image::RgbaImage::from_pixel(
                        2,
                        2,
                        image::Rgba([red, 0, 0, 255]),
                    ))
                })
                .collect::<smallvec::SmallVec<[_; 1]>>(),
        ));
        for frame in 0..3 {
            let painted = image.clone();
            context.draw(
                point(px(0.), px(0.)),
                size(px(20.), px(20.)),
                move |_, _| {
                    gpui::canvas(
                        |_, _, _| (),
                        move |bounds, _, window, _| {
                            window
                                .paint_image(
                                    bounds,
                                    bounds,
                                    gpui::Corners::default(),
                                    painted.clone(),
                                    frame,
                                    false,
                                )
                                .unwrap();
                        },
                    )
                    .size_full()
                },
            );
            for previous in 0..=frame {
                assert_eq!(
                    context
                        .update(|window, _| window.has_image_frame_atlas_entry(&image, previous)),
                    previous + 1 >= frame
                );
            }
        }
    }

    #[gpui::test]
    fn clipped_images_do_not_upload(cx: &mut TestAppContext) {
        use std::sync::Arc;
        let context = cx.add_empty_window();
        let image = Arc::new(gpui::RenderImage::new(smallvec::smallvec![
            image::Frame::new(image::RgbaImage::from_pixel(
                2,
                2,
                image::Rgba([255, 0, 0, 255])
            ))
        ]));
        for mask in [
            gpui::Bounds::new(point(px(50.), px(50.)), size(px(10.), px(10.))),
            gpui::Bounds::new(point(px(0.), px(0.)), size(px(0.), px(0.))),
        ] {
            for _ in 0..2 {
                let painted = image.clone();
                context.draw(
                    point(px(0.), px(0.)),
                    size(px(20.), px(20.)),
                    move |_, _| {
                        gpui::canvas(
                            |_, _, _| (),
                            move |bounds, _, window, _| {
                                window.with_content_mask(
                                    Some(gpui::ContentMask { bounds: mask }),
                                    |window| {
                                        window
                                            .paint_image(
                                                bounds,
                                                bounds,
                                                gpui::Corners::default(),
                                                painted.clone(),
                                                0,
                                                false,
                                            )
                                            .unwrap();
                                    },
                                );
                            },
                        )
                        .size_full()
                    },
                );
                assert!(!context.update(|window, _| window.has_image_frame_atlas_entry(&image, 0)));
            }
        }
        let painted = image.clone();
        context.draw(
            point(px(0.), px(0.)),
            size(px(20.), px(20.)),
            move |_, _| {
                gpui::canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        window
                            .paint_image(
                                bounds,
                                bounds,
                                gpui::Corners::default(),
                                painted.clone(),
                                0,
                                false,
                            )
                            .unwrap();
                    },
                )
                .size_full()
            },
        );
        assert!(context.update(|window, _| window.has_image_frame_atlas_entry(&image, 0)));
    }

    #[gpui::test]
    fn background_images_stay_warm_and_release_animations(cx: &mut TestAppContext) {
        use gpui::{AssetSource as _, ImgResourceLoader, Resource, img};
        use std::sync::Arc;
        struct ImageProbe {
            source: Option<Resource>,
            animate: bool,
        }
        impl Render for ImageProbe {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let mut element = div().size_full();
                if let Some(source) = &self.source {
                    element =
                        element.child(img(gpui::ImageSource::Resource(source.clone())).size_4());
                    if self.animate {
                        element = element.child(
                            img(gpui::ImageSource::Resource(source.clone()))
                                .id("animated")
                                .size_4(),
                        );
                    }
                }
                element
            }
        }
        let temp = if cfg!(target_os = "linux") {
            crate::test_tmp()
        } else {
            std::env::temp_dir()
        };
        let home = temp.join(format!("herdr-image-release-test-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        let gif = home.join("animated.gif");
        let png = home.join("still.png");
        let mut encoder = image::codecs::gif::GifEncoder::new(std::fs::File::create(&gif).unwrap());
        for color in [[255, 0, 0, 255], [0, 255, 0, 255]] {
            encoder
                .encode_frame(image::Frame::new(image::RgbaImage::from_pixel(
                    2,
                    2,
                    image::Rgba(color),
                )))
                .unwrap();
        }
        drop(encoder);
        image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 0, 0, 255]))
            .save(&png)
            .unwrap();
        let assets = herdr_shell::AppAssets::new(home.clone());
        assert_eq!(
            assets.image_resource(&Resource::Path(gif.clone().into())),
            Resource::Path(gif.clone().into())
        );
        let (view, cx) = cx.add_window_view(|_, _| ImageProbe {
            source: None,
            animate: false,
        });
        cx.deactivate_window();
        for file in [&gif, &png, &gif] {
            let resource = Resource::Path(file.clone().into());
            view.update(cx, |view, cx| {
                view.source = Some(resource.clone());
                cx.notify();
            });
            cx.run_until_parked();
            let image = cx
                .update(|_, cx| cx.cached_asset::<ImgResourceLoader>(&resource))
                .unwrap()
                .unwrap();
            assert_eq!(image.frame_count(), 1);
            assert_eq!(&image.as_bytes(0).unwrap()[..4], &[0, 0, 255, 255]);
            assert!(cx.update(|window, _| window.has_image_frame_atlas_entry(&image, 0)));
            if file == &gif {
                view.update(cx, |view, cx| {
                    view.animate = true;
                    cx.notify();
                });
                cx.run_until_parked();
                let animation = cx
                    .update(|window, _| {
                        window
                            .displayed_images()
                            .into_iter()
                            .find(|image| image.frame_count() == 2)
                    })
                    .unwrap();
                assert_eq!(
                    animation.as_bytes(0).unwrap().as_ptr(),
                    image.as_bytes(0).unwrap().as_ptr()
                );
                let weak_animation = Arc::downgrade(&animation);
                drop(animation);
                view.update(cx, |view, cx| {
                    view.animate = false;
                    cx.notify();
                });
                cx.run_until_parked();
                assert!(
                    weak_animation.upgrade().is_none(),
                    "a still background must not keep animation pixels"
                );
                assert!(cx.update(|window, _| window.has_image_frame_atlas_entry(&image, 0)));
            }
            let weak = Arc::downgrade(&image);
            drop(image);
            view.update(cx, |view, cx| {
                view.source = None;
                cx.notify();
            });
            cx.run_until_parked();
            assert!(
                weak.upgrade().is_some(),
                "still pixels stay warm for layout switches"
            );
            view.update(cx, |view, cx| {
                view.source = Some(resource.clone());
                cx.notify();
            });
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
            });
            let warm = cx
                .update(|_, cx| cx.cached_asset::<ImgResourceLoader>(&resource))
                .unwrap()
                .unwrap();
            assert!(Arc::ptr_eq(&warm, &weak.upgrade().unwrap()));
            assert!(cx.update(|window, _| window.has_image_frame_atlas_entry(&warm, 0)));
            drop(warm);
        }
        // Leave both the source and animation unowned in the same close operation.
        view.update(cx, |view, cx| {
            view.animate = true;
            cx.notify();
        });
        cx.run_until_parked();
        let images = cx.update(|window, _| window.displayed_images());
        let weak: Vec<_> = images.iter().map(Arc::downgrade).collect();
        assert!(images.iter().any(|image| image.frame_count() == 2));
        drop(images);
        cx.update(|window, cx| {
            cx.set_quit_mode(gpui::QuitMode::Explicit);
            window.remove_window();
        });
        assert!(
            weak.iter().all(|image| image.upgrade().is_none()),
            "closing the last window must prune in dependency order without another draw"
        );
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn directory_changes_include_nested_assets() {
        let temp = if cfg!(target_os = "linux") {
            crate::test_tmp()
        } else {
            std::env::temp_dir()
        };
        let home = temp.join(format!("herdr-image-directory-test-{}", std::process::id()));
        std::fs::create_dir_all(home.join("mods/probe/nested")).unwrap();
        std::fs::write(home.join("mods/probe/nested/icon.svg"), "svg").unwrap();
        for ignored in ["node_modules/pkg", ".git"] {
            std::fs::create_dir_all(home.join("mods/probe").join(ignored)).unwrap();
            std::fs::write(
                home.join("mods/probe").join(ignored).join("logo.svg"),
                "svg",
            )
            .unwrap();
        }
        let changed = vec![std::path::PathBuf::from("mods/probe")];
        // A repeated root and a covered child are walked once.
        let events = [
            changed[0].clone(),
            changed[0].clone(),
            "mods/probe/nested".into(),
        ];
        let paths = super::changed_asset_paths(&home, &events);
        assert!(paths.contains(&std::path::PathBuf::from("mods/probe/nested/icon.svg")));
        assert!(paths.contains(&changed[0]));
        assert!(
            !paths
                .iter()
                .any(|p| p.to_string_lossy().contains("node_modules")
                    || p.to_string_lossy().contains(".git"))
        );
        assert_eq!(paths.iter().filter(|p| p.ends_with("icon.svg")).count(), 1);
        std::fs::remove_dir_all(&home).unwrap();
        assert_eq!(super::changed_asset_paths(&home, &changed), changed);
    }

    #[test]
    fn asset_cache_keys_match_file_events_without_requiring_the_file() {
        use herdr_shell::AppAssets;
        let expected = AppAssets::cache_key("mods/probe/icon.svg");
        for alias in [
            "./mods/probe/icon.svg",
            "/mods/probe/icon.svg",
            "mods//probe/./icon.svg",
        ] {
            assert_eq!(AppAssets::cache_key(alias), expected);
        }
        // Traversal remains invalid, rather than becoming a valid cache hit.
        assert_eq!(
            AppAssets::cache_key("mods/probe/../icon.svg").as_ref(),
            "mods/probe/../icon.svg"
        );
        #[cfg(windows)]
        assert_eq!(AppAssets::cache_key(r"mods\probe\icon.svg"), expected);
    }

    #[test]
    fn svg_invalidation_removes_every_size_but_preserves_other_assets() {
        use gpui::{AtlasKey, DevicePixels, HeadlessAtlas, PlatformAtlas, RenderSvgParams, Size};
        let atlas = HeadlessAtlas::default();
        let key = |path: &str, size| {
            AtlasKey::Svg(RenderSvgParams {
                path: path.to_owned().into(),
                size: Size::new(DevicePixels(size), DevicePixels(size)),
            })
        };
        let keys = [
            key("icons/icon.svg", 16),
            key("icons/icon.svg", 32),
            key("icons/nested/icon.svg", 16),
            key("icons-other/icon.svg", 16),
            AtlasKey::Image(gpui::RenderImageParams {
                image_id: gpui::ImageId(1),
                frame_index: 0,
            }),
        ];
        let mut build = || {
            Ok(Some((
                Size::new(DevicePixels(1), DevicePixels(1)),
                std::borrow::Cow::Borrowed(&[255u8][..]),
            )))
        };
        let tiles: Vec<_> = keys
            .iter()
            .map(|key| {
                atlas
                    .get_or_insert_with(key.clone(), &mut build)
                    .unwrap()
                    .unwrap()
            })
            .collect();
        atlas.remove_svg("icons");
        atlas.remove_svg("icons");
        for (index, key) in keys.iter().enumerate() {
            assert_eq!(atlas.contains(key), index >= 3);
            let tile = atlas
                .get_or_insert_with(key.clone(), &mut build)
                .unwrap()
                .unwrap();
            assert_eq!(tile == tiles[index], index >= 3);
        }
    }

    #[test]
    fn agent_commands_keep_arguments_out_of_shell_source() {
        let cmd = vec![
            "agent".to_owned(),
            "a 'quoted' task; $(not-a-command)\nnext line".to_owned(),
            "".to_owned(),
        ];
        for login in [false, true] {
            for sh in ["/bin/bash", "/bin/zsh", "/bin/sh", "/bin/dash", "/bin/fish"] {
                let run = super::unix_agent_argv(sh.into(), cmd.clone(), login);
                assert_eq!(run[0], sh);
                assert_eq!(run[1], if login { "-lic" } else { "-ic" });
                assert_eq!(run[3], sh);
                assert_eq!(run[4..], cmd);
                let expected = match (sh.ends_with("/fish"), login) {
                    (true, true) => "command $argv[2..]; exec $argv[1] -li",
                    (true, false) => "command $argv[2..]; exec $argv[1] -i",
                    (false, true) => "\"$@\"; exec \"$0\" -li",
                    (false, false) => "\"$@\"; exec \"$0\" -i",
                };
                assert_eq!(run[2], expected);
                // Whatever the wrapper, a pane shows the agent it runs, not the shell.
                let agent = super::unix_agent_argv(sh.into(), vec!["cursor-agent".into()], login);
                assert_eq!(
                    crate::programs::of(None, &agent)["key"],
                    "cursor",
                    "{agent:?}"
                );
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn other_shells_run_the_command_on_the_app_path_then_return_to_the_shell() {
        use std::os::unix::fs::PermissionsExt;
        let temp = if cfg!(target_os = "linux") {
            std::path::PathBuf::from("/var/tmp")
        } else {
            std::env::temp_dir()
        };
        let dir = temp.join(format!("herdr-other-shell-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // Stands in for nushell: it would fail on sh syntax, so it only records how it was started.
        let nu = dir.join("nu");
        std::fs::write(&nu, "#!/bin/sh\nprintf 'shell:%s\\n' \"$@\"\n").unwrap();
        std::fs::set_permissions(&nu, std::fs::Permissions::from_mode(0o755)).unwrap();
        let task = "a 'quoted' task; $(not-a-command)\nnext line";
        // `env` is found only on this PATH, not on the PATH the terminal starts with.
        let cmd = vec![
            "env".to_owned(),
            "printf".to_owned(),
            "[%s]\n".to_owned(),
            task.to_owned(),
            "".to_owned(),
        ];
        for login in [false, true] {
            let run = super::unix_agent_argv(nu.to_string_lossy().into(), cmd.clone(), login);
            let out = std::process::Command::new(&run[0])
                .args(&run[1..])
                .env("PATH", "/nonexistent")
                .output()
                .unwrap();
            assert_eq!(
                String::from_utf8(out.stdout).unwrap(),
                format!("[{task}]\n[]\nshell:-i\n")
            );
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn early_launch_failures_show_exit_code_and_last_output_lines() {
        let mut record = serde_json::json!({"reason":"exited", "exit_code":127, "created_ms":1000, "finished_ms":3000});
        assert_eq!(
            super::launch_failure(&record, "old\none\ntwo\nthree\nfour\nfive\n\n").as_deref(),
            Some("Exit code 127\none\ntwo\nthree\nfour\nfive")
        );
        assert_eq!(
            super::launch_failure(&record, "").as_deref(),
            Some("Exit code 127")
        );
        record["exit_code"] = 0.into();
        assert!(super::launch_failure(&record, "").is_none());
        record["exit_code"] = 1.into();
        record["finished_ms"] = 3001.into();
        assert!(super::launch_failure(&record, "").is_none());
        record["finished_ms"] = 999.into();
        assert!(super::launch_failure(&record, "").is_none());
        record["finished_ms"] = 2000.into();
        record["reason"] = "killed".into();
        assert!(super::launch_failure(&record, "").is_none());
        assert!(super::launch_failure(&serde_json::Value::Null, "").is_none());
    }

    #[gpui::test]
    fn traffic_light_dividers_start_below_the_toolbar(cx: &mut TestAppContext) {
        use std::{cell::Cell, rc::Rc};
        let mut layout: crate::layout::Node =
            serde_json::from_str(include_str!("../defaults/layouts/main.json")).unwrap();
        let context = cx.add_empty_window();
        for (macos, titlebar, width, zoom, expected) in [
            (true, crate::layout::Titlebar::Layout, 44.0, 1.0, 42.0),
            (true, crate::layout::Titlebar::Layout, 90.0, 0.75, 42.0),
            (true, crate::layout::Titlebar::Layout, 60.0, 1.5, 0.0),
            (true, crate::layout::Titlebar::Layout, 60.0, 1.0, 42.0),
            (true, crate::layout::Titlebar::Layout, 76.0, 1.0, 42.0),
            (true, crate::layout::Titlebar::Layout, 268.0, 1.0, 0.0),
            (false, crate::layout::Titlebar::Layout, 44.0, 1.0, 0.0),
            (true, crate::layout::Titlebar::System, 44.0, 1.0, 0.0),
        ] {
            layout.titlebar = Some(titlebar);
            layout.children_mut().unwrap()[0].size = Some(crate::layout::Size::Px { px: width });
            let top = super::traffic_light_divider_inset(
                &layout,
                crate::layout::Axis::Row,
                0,
                macos,
                zoom,
            );
            assert_eq!(top, expected);
            let bounds = Rc::new(Cell::new(gpui::Bounds::default()));
            let observed = bounds.clone();
            context.draw(
                point(px(0.0), px(0.0)),
                size(px(1.0), px(100.0)),
                move |_, _| {
                    div()
                        .size_full()
                        .relative()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            super::separator_line(true, 1.0, gpui::rgb(0xffffff).into(), top)
                                .child(
                                    gpui::canvas(
                                        move |bounds, _, _| observed.set(bounds),
                                        |_, _, _, _| {},
                                    )
                                    .size_full(),
                                ),
                        )
                },
            );
            assert_eq!(bounds.get().origin.y, px(expected));
            assert_eq!(bounds.get().size.height, px(100.0 - expected));
        }
        layout.traffic_lights = None;
        assert_eq!(
            super::traffic_light_divider_inset(&layout, crate::layout::Axis::Row, 0, true, 1.0),
            0.0
        );
    }

    #[gpui::test]
    fn fitted_popups_use_their_rendered_size_at_the_window_edge(cx: &mut TestAppContext) {
        struct Popup {
            height: f32,
            edge: bool,
        }
        impl Render for Popup {
            fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let viewport = window.viewport_size();
                let at = if self.edge {
                    point(viewport.width - px(40.0), viewport.height - px(40.0))
                } else {
                    point(px(100.0), px(200.0))
                };
                div().size_full().child(super::position_popup(
                    at,
                    div()
                        .id("popup")
                        .debug_selector(|| "popup".into())
                        .w(px(220.0))
                        .max_h(viewport.height * 0.85)
                        .child(div().h(px(self.height))),
                ))
            }
        }
        let (view, cx) = cx.add_window_view(|_, _| Popup {
            height: 72.0,
            edge: false,
        });
        for (height, edge) in [(72.0, false), (72.0, true), (300.0, true)] {
            view.update(cx, |view, cx| {
                view.height = height;
                view.edge = edge;
                cx.notify();
            });
            cx.run_until_parked();
            let bounds = cx.debug_bounds("popup").unwrap();
            assert_eq!(bounds.size, size(px(220.0), px(height)));
            if edge {
                let viewport = cx.update(|window, _| window.viewport_size());
                assert_eq!(
                    bounds.bottom_right(),
                    point(viewport.width - px(8.0), viewport.height - px(8.0))
                );
            } else {
                assert_eq!(bounds.origin, point(px(100.0), px(200.0)));
            }
        }
    }

    #[test]
    fn terminal_menu_is_a_root_layout_choice_that_roundtrips() {
        let mut root = super::default_layout("main");
        assert_eq!(root.terminal_menu, None);
        assert!(
            serde_json::to_value(&root)
                .unwrap()
                .get("terminal_menu")
                .is_none()
        );
        root.terminal_menu = Some("personal-menu".into());
        let restored: super::Node =
            serde_json::from_value(serde_json::to_value(&root).unwrap()).unwrap();
        assert_eq!(restored.terminal_menu.as_deref(), Some("personal-menu"));
    }

    /// Runs `window::tests::<name>` alone in a test process of its own, on a
    /// fresh app home: a window takes process-wide things (the app home, the
    /// mods' request channel) that tests beside it would otherwise share.
    fn in_own_process(name: &str) {
        let home =
            crate::test_tmp().join(format!("herdr-window-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                &format!("window::tests::{name}"),
                "--nocapture",
                "--test-threads=1",
            ])
            .env("HERDR_APP_HOME", &home)
            .env("HERDR_TEST_WINDOW", name)
            .output()
            .unwrap();
        let _ = std::fs::remove_dir_all(&home);
        let log = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(out.status.success() && log.contains("1 passed"), "{log}");
    }

    /// In the process `in_own_process` started for `name`: whether to go on.
    fn running_alone(name: &str) -> bool {
        std::env::var("HERDR_TEST_WINDOW").as_deref() == Ok(name)
    }

    /// The window on a core that's never there (`hc::offline`), showing
    /// `layout` with `mod_name` (its `main.js`) in the home, past the first-run
    /// welcome (it lists machines through the core). No other mods: the
    /// shipped ones run programs on threads of their own, which the test
    /// executor refuses.
    fn open_window<'a>(
        cx: &'a mut gpui::TestAppContext,
        mod_name: &str,
        main_js: &str,
        layout: serde_json::Value,
    ) -> (
        gpui::Entity<super::AppWindow>,
        &'a mut gpui::VisualTestContext,
    ) {
        use serde_json::json;
        let home = crate::mods::app_dir();
        crate::mods::write_workspace().unwrap();
        let folder = home.join("mods").join(mod_name);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("mod.json"), r#"{ "place": "none" }"#).unwrap();
        std::fs::write(folder.join("main.js"), main_js).unwrap();
        std::fs::create_dir_all(home.join("layouts")).unwrap();
        std::fs::write(home.join("layouts/test.json"), layout.to_string()).unwrap();
        cx.update(crate::mods::init);
        let requests = crate::mods::install_policy();
        crate::mods::set_shared("layout".into(), json!("test"));
        crate::mods::set_shared("frame.welcomed".into(), json!("test"));
        let (view, cx) = cx.add_window_view(|window, cx| {
            super::AppWindow::with_file_events(
                crate::hc::offline(),
                requests,
                Some(crate::files::FileEvents::for_test(home.clone())),
                window,
                cx,
            )
        });
        assert_eq!(view.update(cx, |this, _| this.layout_name.clone()), "test");
        (view, cx)
    }

    #[test]
    fn cloning_copies_choices_or_keeps_a_broken_settings_file() {
        use serde_json::{Value, json};
        let home =
            crate::test_tmp().join(format!("herdr-layout-option-clone-{}", std::process::id()));
        let dir = home.join("layouts");
        let path = home.join("settings.json");
        std::fs::create_dir_all(dir.join(".state")).unwrap();
        std::fs::write(dir.join("source.json"), r#"{"type":"row","children":[]}"#).unwrap();
        std::fs::write(dir.join(".state/source.json"), "{}").unwrap();

        assert!(
            super::clone_layout(&home, "source", "missing")
                .unwrap()
                .is_none()
        );
        assert!(!path.exists());
        for (name, broken) in [
            ("broken", "{"),
            ("wrong_type", r#"{"zoom":"bad"}"#),
            ("array", "[]"),
        ] {
            std::fs::write(&path, broken).unwrap();
            assert_eq!(
                super::clone_layout(&home, "source", name)
                    .unwrap()
                    .unwrap()
                    .has_choices,
                None
            );
            assert!(dir.join(format!("{name}.json")).exists());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), broken);
        }

        let dormant = r#"{"layouts":{"reused":{"compact":true}},"extra":"keep"}"#;
        std::fs::write(&path, dormant).unwrap();
        std::fs::write(dir.join(".state/reused.json"), "dormant clicks").unwrap();
        let error = super::clone_layout(&home, "source", "reused").unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
        assert!(!dir.join("reused.json").exists());
        assert_eq!(
            std::fs::read_to_string(dir.join(".state/reused.json")).unwrap(),
            "dormant clicks"
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), dormant);

        let reserved = json!({"layouts":{"source-copy":{"compact":true},"matching":{"compact":true},"source":{"compact":true}}});
        std::fs::write(&path, reserved.to_string()).unwrap();
        std::fs::write(dir.join("source-copy-2.json"), "{}").unwrap();
        assert_eq!(
            super::clone_destination(&home, "source", None, &Value::Null).unwrap(),
            "source-copy-3"
        );
        assert_eq!(
            super::clone_destination(&home, "source", Some("matching".into()), &Value::Null)
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::AlreadyExists
        );
        assert_eq!(
            super::clone_layout(&home, "source", "matching")
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::AlreadyExists
        );
        std::fs::write(&path, "{").unwrap();
        let cached = &reserved["layouts"];
        assert_eq!(
            super::clone_destination(&home, "source", None, cached).unwrap(),
            "source-copy-3"
        );
        assert_eq!(
            super::clone_destination(&home, "source", Some("matching".into()), cached)
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::AlreadyExists
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{");

        let raw = json!({"layouts":{"source":{"compact":true,"retired":1},"reused":{"compact":true}},"extra":"keep"});
        std::fs::write(&path, raw.to_string()).unwrap();
        assert!(
            super::clone_layout(&home, "source", "fresh")
                .unwrap()
                .is_none()
        );
        let saved: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved["extra"], raw["extra"]);
        assert_eq!(saved["layouts"]["reused"], raw["layouts"]["reused"]);
        assert_eq!(saved["layouts"]["fresh"], raw["layouts"]["source"]);

        let too_large = json!({"layouts":{"source":{"retired":"x".repeat(crate::mod_files::LIMIT as usize * 3 / 4)}}}).to_string();
        std::fs::write(&path, &too_large).unwrap();
        assert_eq!(
            super::clone_layout(&home, "source", "default-options")
                .unwrap()
                .unwrap()
                .has_choices,
            Some(true)
        );
        assert!(dir.join("default-options.json").exists());
        assert_eq!(
            std::fs::read_to_string(dir.join(".state/default-options.json")).unwrap(),
            "{}"
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), too_large);
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn option_layout_is_current_when_mods_start_and_floats_land() {
        in_own_process("option_layout_window");
    }

    #[gpui::test]
    fn option_layout_window(cx: &mut gpui::TestAppContext) {
        use gpui::{point, px};
        use serde_json::{Value, json};
        if !running_alone("option_layout_window") {
            return;
        }
        let script = r#"
import { View, div } from "gpui-kit";
import { layout, layoutOptions, props, setShared } from "herdr";
export default class Probe extends View {
  init() {
    const shown = layout();
    const meter = shown?.children?.find((node) => node.id === "meter");
    setShared("init." + props().key, [shown?.id, layoutOptions().meter, meter?.hidden === true]);
  }
  render() { return div().w(45).h(35); }
}
"#;
        let meter_mod = crate::mods::mods_dir().join("meter-probe");
        std::fs::create_dir_all(&meter_mod).unwrap();
        std::fs::write(meter_mod.join("mod.json"), r#"{"place":"none"}"#).unwrap();
        std::fs::write(meter_mod.join("main.js"), script).unwrap();
        let source = json!({
            "id":"root", "type":"row", "background":"chrome",
            "options":{"meter":{"kind":"switch","label":"Meter","default":false,
                "set":{"on":{"meter":{"hidden":false,"size":{"px":100}}}}}},
            "floating":[{"id":"float","edge":"left","align":"center","content":{"mod":"option-probe","props":{"key":"float"}}}],
            "children":[
                {"id":"start","type":"block","content":{"mod":"option-probe","props":{"key":"startup"}}},
                {"id":"meter","type":"block","hidden":true,"content":{"mod":"meter-probe","props":{"key":"meter"}}}
            ]
        });
        let (view, cx) = open_window(cx, "option-probe", script, source.clone());
        cx.run_until_parked();
        assert_eq!(
            crate::mods::shared("init.startup"),
            Some(json!(["root", false, true]))
        );
        assert!(crate::mods::shared("init.meter").is_none());

        let set_meter = |cx: &mut gpui::VisualTestContext, on: bool| {
            std::fs::write(
                crate::settings::path(),
                json!({"layouts":{"test":{"meter":on},"alternate":{"meter":true}}}).to_string(),
            )
            .unwrap();
            view.update_in(cx, |this, window, cx| {
                this.watched.settings = None;
                this.reload_config(window, cx);
            });
            cx.run_until_parked();
        };
        set_meter(cx, true);
        assert_eq!(
            crate::mods::shared("init.meter"),
            Some(json!(["root", true, true]))
        );
        view.update_in(cx, |this, window, cx| {
            for name in [
                "layout.show",
                "layout.hide",
                "layout.toggle",
                "layout.resize",
            ] {
                this.dispatch(name, &json!({"id":"meter","px":150}), false, window, cx);
                assert!(
                    this.reply.take().unwrap()["error"]
                        .as_str()
                        .unwrap()
                        .contains("layout option")
                );
            }
            assert!(this.resizable_divider(this.shown_chrome(), 0).is_none());
        });

        cx.update(|window, cx| window.draw(cx).clear(cx));
        view.update_in(cx, |this, window, cx| {
            let owner = this.bounds.borrow()["root"];
            let start = this.bounds.borrow()[&super::floats::slot("float")].center();
            let end = point(owner.right() - px(1.0), owner.center().y);
            this.float_press("float", "root", start);
            this.float_move(end, true, cx);
            assert!(this.float_release(end, window, cx));
            assert_eq!(
                this.shown_chrome().floating[0].edge,
                crate::layout::Edge::Right
            );
            assert_eq!(this.file_chrome.floating[0].edge, crate::layout::Edge::Left);
            assert_eq!(
                super::read_state("test").floats["float"].edge,
                Some(crate::layout::Edge::Right)
            );
        });

        set_meter(cx, false);
        view.update_in(cx, |this, window, cx| {
            this.run("layout.show", json!({"id":"meter"}), window, cx);
            assert!(!this.shown_chrome().find("meter").unwrap().hidden);
        });
        set_meter(cx, true);
        let retired = meter_mod.with_file_name(".meter-probe");
        std::fs::rename(&meter_mod, &retired).unwrap();
        view.update_in(cx, |this, window, cx| {
            this.sync_folders(window, cx);
            this.load_layout("test");
            this.sync(window, cx);
            assert!(this.shown_chrome().find("meter").unwrap().hidden);
            for name in ["layout.show", "layout.hide", "layout.toggle"] {
                this.dispatch(name, &json!({"id":"meter"}), false, window, cx);
                assert_eq!(
                    this.reply.take().unwrap()["error"],
                    "\"meter\" needs the mod meter-probe"
                );
            }
            assert_eq!(super::read_state("test").nodes["meter"].hidden, Some(false));
        });
        std::fs::rename(retired, meter_mod).unwrap();
        set_meter(cx, false);
        view.update_in(cx, |this, window, cx| {
            this.sync_folders(window, cx);
            assert!(!this.shown_chrome().find("meter").unwrap().hidden);
        });

        let mut alternate = source.clone();
        alternate["id"] = json!("alternate");
        let path = super::layout_path("alternate");
        std::fs::write(&path, alternate.to_string()).unwrap();
        view.update_in(cx, |this, window, cx| {
            this.switch_layout(Some("alternate"), window, cx)
        });
        cx.run_until_parked();
        assert_eq!(
            crate::mods::shared("init.meter"),
            Some(json!(["alternate", true, true]))
        );

        alternate["options"]["meter"]["set"]["off"] =
            json!({"alternate":{"font_size":0,"background":"accent"}});
        std::fs::write(&path, alternate.to_string()).unwrap();
        view.update_in(cx, |this, window, cx| {
            this.check_layout_file(window, cx);
            assert!(!this.layout_file_ok);
            let shown = serde_json::to_value(this.shown_chrome()).unwrap();
            assert_eq!(shown["background"], "chrome");
            assert_eq!(shown["font_size"], Value::Null);
        });
    }

    #[test]
    fn layout_round_trips_match_set_free_layouts() {
        in_own_process("layout_set_uses_clicked_tree");
    }

    #[gpui::test]
    fn layout_set_uses_clicked_tree(cx: &mut gpui::TestAppContext) {
        use serde_json::{Value, json};
        if !running_alone("layout_set_uses_clicked_tree") {
            return;
        }
        let script = r#"
import { View, div } from "gpui-kit";
import { layout, nextCommand, run, setShared } from "herdr";
export default class Probe extends View {
  init(_, cx) {
    cx.spawn(async () => {
      for (;;) {
        const command = await nextCommand();
        const tree = layout();
        setShared("roundtrip.input", tree);
        if (command === "background") tree.background = "accent";
        if (command === "hide-detail") tree.children[2].children[0].hidden = true;
        if (command === "remove-pane") {
          run("app.zoom_in");
          delete tree.children[0].content.pane;
          delete tree.options.gap;
        }
        run("layout.set", { layout: tree });
      }
    });
  }
  render() { return div(); }
}
"#;
        let folder = crate::mods::mods_dir().join("roundtrip-detail");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("mod.json"), r#"{"place":"none"}"#).unwrap();
        std::fs::write(folder.join("main.js"), "export default () => null;").unwrap();
        let source = json!({
            "id":"root", "type":"row", "background":"chrome",
            "children":[
                {"id":"main","type":"block","size":{"px":160},"content":{"tab":"active","pane":{"gap":1}}},
                {"id":"meter","type":"block","hidden":true,"content":{"mod":"roundtrip-detail"}},
                {"id":"panel","type":"row","hidden":true,"children":[
                    {"id":"detail","type":"block","content":{"mod":"roundtrip-detail"}}
                ]},
                {"id":"probe","type":"block","content":{"mod":"roundtrip-probe"}}
            ],
            "options":{
                "gap":{"kind":"choice","label":"Gap","default":"off",
                    "choices":[{"value":"off","label":"Off"},{"value":"4","label":"4"},{"value":"6","label":"6"}],
                    "set":{
                        "4":{"main":{"size":{"px":240},"content":{"pane":{"gap":4}}}},
                        "6":{"main":{"size":{"px":280},"content":{"pane":{"gap":6}}}}
                    }},
                "meter":{"kind":"switch","label":"Meter","default":false,
                    "set":{"on":{"meter":{"hidden":false,"size":{"px":180}}}}}
            }
        });
        let (view, cx) = open_window(cx, "roundtrip-probe", script, source.clone());
        let strip_sets = |tree: &mut Value| {
            if let Some(options) = tree.get_mut("options").and_then(Value::as_object_mut) {
                for option in options.values_mut() {
                    option.as_object_mut().unwrap().remove("set");
                }
            }
        };
        let seed = |cx: &mut gpui::VisualTestContext,
                    name: &str,
                    with_sets: bool,
                    gap: &str,
                    meter: bool| {
            let mut tree = source.clone();
            if !with_sets {
                strip_sets(&mut tree);
            }
            std::fs::write(super::layout_path(name), tree.to_string()).unwrap();
            let state = super::state_path(name);
            std::fs::create_dir_all(state.parent().unwrap()).unwrap();
            std::fs::write(
                state,
                r#"{"nodes":{"meter":{"hidden":false,"size":{"px":180}}}}"#,
            )
            .unwrap();
            view.update_in(cx, |this, window, cx| {
                this.person.layouts = json!({(name):{"gap":gap,"meter":meter}});
                this.load_layout(name);
                this.apply_look(window, cx);
                this.sync(window, cx);
                let expected = if with_sets {
                    gap.parse().unwrap_or(1.0)
                } else {
                    1.0
                };
                let shown = serde_json::to_value(this.shown_chrome()).unwrap();
                assert_eq!(shown["children"][0]["content"]["pane"]["gap"], expected);
            });
            cx.run_until_parked();
        };
        let send = |cx: &mut gpui::VisualTestContext, command: &str| {
            assert!(crate::mods::send_command("roundtrip-probe", command));
            cx.run_until_parked();
            let input = crate::mods::shared("roundtrip.input").unwrap();
            assert_eq!(input["children"][0]["content"]["pane"]["gap"], 1.0);
            assert_eq!(input["children"][0]["size"]["px"], 160.0);
            assert_eq!(input["children"][1]["size"]["px"], 180.0);
            assert_eq!(input["children"][1]["hidden"], Value::Null);
        };
        let persisted = |name| -> (Value, Value) {
            let tree =
                serde_json::from_str(&std::fs::read_to_string(super::layout_path(name)).unwrap())
                    .unwrap();
            let clicks = std::fs::read_to_string(super::state_path(name))
                .ok()
                .map(|text| serde_json::from_str(&text).unwrap())
                .unwrap_or(Value::Null);
            (tree, clicks)
        };

        for name in ["test", "main"] {
            for gap in ["off", "4", "6"] {
                for meter in [false, true] {
                    for command in ["unchanged", "background", "hide-detail"] {
                        seed(cx, name, false, gap, meter);
                        send(cx, command);
                        let expected = persisted(name);
                        seed(cx, name, true, gap, meter);
                        send(cx, command);
                        let (mut tree, mut clicks) = persisted(name);
                        assert_eq!(tree["options"], source["options"]);
                        strip_sets(&mut tree);
                        if let Some(file) = clicks.get_mut("file") {
                            strip_sets(file);
                        }
                        assert_eq!((tree, clicks), expected, "{name} {gap} {meter} {command}");

                        // A personal write promotes the input clicks to the file.
                        // A shipped write leaves its authored bytes alone.
                        let (file, clicks) = expected;
                        if name == "test" {
                            assert_eq!(file["children"][1]["hidden"], Value::Null);
                            assert_eq!(file["children"][1]["size"]["px"], 180);
                            assert!(clicks.is_null());
                        } else {
                            assert_eq!(file["children"][1]["hidden"], true);
                            assert_eq!(clicks["nodes"]["meter"]["hidden"], false);
                            assert_eq!(clicks["nodes"]["meter"]["size"]["px"], 180.0);
                        }
                        if command == "hide-detail" {
                            let hidden = if name == "test" {
                                &file["children"][2]["children"][0]["hidden"]
                            } else {
                                &clicks["nodes"]["detail"]["hidden"]
                            };
                            assert_eq!(hidden, true);
                        }
                        if command == "background" {
                            let background = if name == "test" {
                                &file["background"]
                            } else {
                                &clicks["nodes"]["root"]["background"]
                            };
                            assert_eq!(background, "accent");
                        }
                    }
                }
            }
        }

        // A queued edit can remove a pane and its binding without saving the
        // selected option's width, even if settings change first.
        seed(cx, "test", true, "4", true);
        std::fs::write(
            crate::settings::path(),
            r#"{"layouts":{"test":{"gap":"off"}}}"#,
        )
        .unwrap();
        send(cx, "remove-pane");
        let (file, clicks) = persisted("test");
        assert_eq!(file["children"][0]["content"]["pane"], Value::Null);
        assert_eq!(file["children"][0]["size"]["px"], 160);
        assert!(clicks.is_null());

        seed(cx, "test", true, "6", true);
        std::fs::write(
            crate::settings::path(),
            r#"{"layouts":{"test":{"gap":"6","meter":true}}}"#,
        )
        .unwrap();
        view.update_in(cx, |this, window, cx| {
            this.run(
                "layout.clone",
                json!({"name":"test","as":"copy"}),
                window,
                cx,
            )
        });
        let (file, clicks) = persisted("copy");
        assert_eq!(file["children"], source["children"]);
        assert_eq!(clicks["nodes"]["meter"]["hidden"], false);
        assert_eq!(clicks["nodes"]["meter"]["size"]["px"], 180.0);
        view.update(cx, |this, _| {
            assert_eq!(this.layout_name, "copy");
            assert_eq!(
                serde_json::to_value(this.shown_chrome()).unwrap()["children"][0]["content"]["pane"]
                    ["gap"],
                6.0
            );
        });

        seed(cx, "main", true, "6", true);
        view.update_in(cx, |this, window, cx| {
            this.run("layout.reset", json!({"name":"main"}), window, cx)
        });
        assert_eq!(
            std::fs::read_to_string(super::layout_path("main")).unwrap(),
            include_str!("../defaults/layouts/main.json")
        );
        assert!(!super::state_path("main").exists());
    }

    #[test]
    fn a_saved_float_show_waits_for_its_missing_mod() {
        in_own_process("missing_optional_float");
    }

    #[gpui::test]
    fn missing_optional_float(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("missing_optional_float") {
            return;
        }
        let mut source = json!({
            "id":"root", "type":"row",
            "options":{"compact":{"kind":"switch","label":"Compact","default":false,
                "set":{"on":{"root":{"padding":6}}}}},
            "children":[{"id":"owner","type":"row","children":[
                {"id":"probe","type":"block","content":{"mod":"float-owner"}}
            ],"floating":[{"id":"float","hidden":true,"content":{"mod":"optional-float"}}]}]
        });
        let state = super::state_path("test");
        std::fs::create_dir_all(state.parent().unwrap()).unwrap();
        std::fs::write(&state, r#"{"floats":{"float":{"hidden":false}}}"#).unwrap();
        let script = r#"
import { View, div } from "gpui-kit";
import { layout, setShared } from "herdr";
export default class Probe extends View {
  init() { setShared("float.hidden", layout().children[0].floating[0].hidden === true); }
  render() { return div(); }
}
"#;
        let (view, cx) = open_window(cx, "float-owner", script, source.clone());
        cx.run_until_parked();
        assert_eq!(crate::mods::shared("float.hidden"), Some(json!(false)));
        let slot = super::floats::slot("float");
        view.update(cx, |this, _| {
            assert!(!this.shown_chrome().find("owner").unwrap().hidden);
            assert!(this.shown_chrome().find("owner").unwrap().floating[0].hidden);
            assert!(!this.chrome.find("owner").unwrap().floating[0].hidden);
            assert!(!this.copies.contains_key(&slot));
            assert_eq!(
                super::read_state("test").floats["float"].hidden,
                Some(false)
            );
        });
        source["options"]["owner"] = json!({"kind":"switch","label":"Owner","default":false,
            "set":{"off":{"owner":{"hidden":true}},"on":{"owner":{"hidden":false}}}});
        std::fs::write(super::layout_path("test"), source.to_string()).unwrap();
        view.update_in(cx, |this, window, cx| this.check_layout_file(window, cx));
        let select = |cx: &mut gpui::VisualTestContext, on: bool| {
            std::fs::write(
                crate::settings::path(),
                json!({"layouts":{"test":{"owner":on}}}).to_string(),
            )
            .unwrap();
            view.update_in(cx, |this, window, cx| {
                this.watched.settings = None;
                this.reload_config(window, cx);
            });
            cx.run_until_parked();
        };
        select(cx, true);
        view.update(cx, |this, _| {
            let p = this.option_projection.as_ref().unwrap();
            assert_eq!(
                p.unavailable["owner"]["blocked"]["on"],
                json!(["optional-float"])
            );
            assert!(!this.copies.contains_key(&slot));
        });
        select(cx, false);
        let folder = crate::mods::mods_dir().join("optional-float");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("mod.json"), r#"{"place":"none"}"#).unwrap();
        std::fs::write(folder.join("main.js"), script).unwrap();
        view.update_in(cx, |this, window, cx| this.sync_folders(window, cx));
        assert!(!view.update(cx, |this, _| this.copies.contains_key(&slot)));
        select(cx, true);
        view.update(cx, |this, _| {
            assert!(!this.shown_chrome().find("owner").unwrap().floating[0].hidden);
            assert!(this.copies.contains_key(&slot));
            assert_eq!(
                super::read_state("test").floats["float"].hidden,
                Some(false)
            );
        });
    }

    #[test]
    fn changing_options_keeps_the_mod_copy() {
        in_own_process("layout_option_changes");
    }

    #[gpui::test]
    fn layout_option_changes(cx: &mut gpui::TestAppContext) {
        use serde_json::Value;
        if !running_alone("layout_option_changes") {
            return;
        }
        let probe = r#"
import { View, div } from "gpui-kit";
import { layout, layoutOptions, nextCommand, run, setShared } from "herdr";
export default class Probe extends View {
  init(_, cx) {
    this.initial = layoutOptions().compact;
    cx.spawn(async () => {
      for (;;) {
        const command = await nextCommand();
        if (command === "read") setShared("probe.options", [this.initial, this.latest]);
        if (command === "round-trip") {
          const shown = layout();
          setShared("probe.keys", Object.keys(shown.options));
          shown.background = "accent";
          run("layout.set", {layout: shown});
        }
      }
    });
  }
  render() {
    this.latest = layoutOptions().compact;
    return div();
  }
}
"#;
        let source = r#"{"id":"probe","type":"block","content":{"mod":"probe"},"options":{
            "compact":{"kind":"switch","label":"Compact labels","default":false,"set":{"on":{"probe":{"padding":6}}}},
            "zebra":{"kind":"switch","label":"First written","default":true,"set":{"on":{"probe":{"radius":3}}},"future_field":1},
            "future":{"kind":"slider","label":"Future control"},
            "apple":{"kind":"switch","label":"Second written","default":false}
        }}"#;
        let (view, cx) = open_window(cx, "probe", probe, serde_json::from_str(source).unwrap());
        assert_eq!(
            view.update(cx, |this, _| this.shown_chrome().radius),
            Some(3.0)
        );
        let read = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked();
            assert!(crate::mods::send_command("probe", "read"));
            cx.run_until_parked();
            crate::mods::shared("probe.options").unwrap()
        };
        assert_eq!(read(cx), serde_json::json!([false, false]));
        let frame = crate::mods::app_dir().join("frame/settings");
        std::fs::rename(frame.join("main.js"), frame.join("settings.js")).unwrap();
        std::fs::write(
            frame.join("main.js"),
            r#"
import Settings from "./settings.js";
export default class TestSettings extends Settings {
  async load() {}
  loadPreviews(names) { this.previewsOf = names.join("\\n"); }
}
"#,
        )
        .unwrap();
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.run("app.settings", serde_json::json!({}), window, cx);
            })
        });
        let settings_tree = |cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
                view.read(cx).copies["overlay:settings"]
                    .root
                    .as_ref()
                    .unwrap()
                    .read(cx)
                    .content()
                    .clone()
                    .downcast::<herdr_shell::ScriptView>()
                    .unwrap()
                    .read(cx)
                    .snapshot()
                    .unwrap()
                    .debug_tree()
            })
        };
        let selection = |cx: &mut gpui::VisualTestContext| {
            settings_tree(cx)
                .lines()
                .find(|line| line.contains("st-opt-compact"))
                .unwrap()
                .contains(".justify_end")
        };
        let settings_order = |cx: &mut gpui::VisualTestContext| {
            let tree = settings_tree(cx);
            assert!(!tree.contains("Future control"));
            tree.find("First written").unwrap() < tree.find("Second written").unwrap()
        };
        assert!(settings_order(cx));
        assert!(!selection(cx));
        let path = crate::settings::path();
        let text = r#"{"layouts":{"test":{"compact":true,"unused":"preserved"}}}"#;
        std::fs::write(&path, text).unwrap();
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.run("app.zoom_in", serde_json::json!({}), window, cx);
            })
        });
        assert_eq!(read(cx), serde_json::json!([false, true]));
        assert!(selection(cx));
        assert_eq!(
            view.update(cx, |this, _| serde_json::to_value(this.shown_chrome())
                .unwrap())["padding"],
            6.0
        );
        assert!(view.update(cx, |this, _| this.chrome.padding.is_none()));
        assert_eq!(
            std::fs::read_to_string(super::layout_path("test")).unwrap(),
            serde_json::from_str::<Value>(source).unwrap().to_string()
        );
        let saved: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        assert_eq!(
            saved["layouts"]["test"],
            serde_json::json!({"compact":true,"unused":"preserved"})
        );
        assert!((saved["zoom"].as_f64().unwrap() - 1.1).abs() < 1e-5);

        let round_trip = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked();
            assert!(crate::mods::send_command("probe", "round-trip"));
            cx.run_until_parked();
            assert_eq!(
                crate::mods::shared("probe.keys").unwrap(),
                serde_json::json!(["compact", "zebra", "future", "apple"])
            );
            assert!(settings_order(cx));
        };
        round_trip(cx);
        let path = super::layout_path("test");
        let mut written: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(written["background"], "accent");
        assert!(written.get("padding").is_none());
        assert_eq!(
            view.update(cx, |this, _| serde_json::to_value(this.shown_chrome())
                .unwrap())["padding"],
            6.0
        );
        assert_eq!(written["options"]["zebra"]["future_field"], 1);
        assert_eq!(written["options"]["future"]["kind"], "slider");
        let options = written["options"].as_object_mut().unwrap();
        assert_eq!(
            options.keys().map(String::as_str).collect::<Vec<_>>(),
            ["compact", "zebra", "future", "apple"]
        );
        let zebra = options.shift_remove("zebra").unwrap();
        options.insert("zebra".into(), zebra);
        std::fs::write(&path, written.to_string()).unwrap();
        cx.update(|window, cx| view.update(cx, |this, cx| this.check_layout_file(window, cx)));
        assert!(!settings_order(cx));

        let shipped = super::layout_path("main");
        let shipped_text = source.replace(r#""default":false,"set""#, r#""default":true,"set""#);
        std::fs::write(&shipped, &shipped_text).unwrap();
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.switch_layout(Some("main"), window, cx);
                assert_eq!(
                    serde_json::to_value(this.shown_chrome()).unwrap()["padding"],
                    6.0
                );
            })
        });
        round_trip(cx);
        assert_eq!(
            view.update(cx, |this, _| serde_json::to_value(&this.chrome).unwrap())["background"],
            "accent"
        );
        assert_eq!(std::fs::read_to_string(shipped).unwrap(), shipped_text);

        std::fs::write(
            crate::mods::app_dir().join("layouts/no-options.json"),
            r#"{"id":"probe","type":"block","content":{"mod":"probe"}}"#,
        )
        .unwrap();
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.switch_layout(Some("no-options"), window, cx)
            })
        });
        assert_eq!(read(cx), serde_json::json!([null, null]));
    }

    /// A mod whose every version keeps `mib` MiB alive at module scope, in
    /// 1 MiB strings so no single allocation is large.
    fn heavy_mod(version: usize, mib: usize) -> String {
        format!(
            "import {{ View, div }} from \"gpui-kit\";\n\
            const kept = Array.from({{ length: {mib} }}, (_, i) => \"{version}-\".padEnd(1 << 20, String(i)));\n\
            export default class Heavy extends View {{ render() {{ return div().child(String(kept.length)); }} }}\n"
        )
    }

    /// Saves `heavy`'s main.js as `version` and lets the window apply it, then
    /// returns the mounted copies and their errors.
    fn edit_heavy(
        view: &gpui::Entity<super::AppWindow>,
        version: usize,
        mib: usize,
        cx: &mut gpui::VisualTestContext,
    ) -> (usize, Vec<String>) {
        std::fs::write(
            crate::mods::app_dir().join("mods/heavy/main.js"),
            heavy_mod(version, mib),
        )
        .unwrap();
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.files_changed(vec!["mods/heavy/main.js".into()], window, cx)
            })
        });
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        view.update(cx, |this, _| {
            (
                this.copies.values().filter(|c| c.root.is_some()).count(),
                this.copies
                    .values()
                    .filter_map(|c| c.error.clone())
                    .collect(),
            )
        })
    }

    fn open_heavy(
        cx: &mut gpui::TestAppContext,
        mib: usize,
    ) -> (gpui::Entity<super::AppWindow>, &mut gpui::VisualTestContext) {
        let (view, cx) = open_window(
            cx,
            "heavy",
            &heavy_mod(0, mib),
            serde_json::json!({ "id": "heavy", "type": "block", "content": { "mod": "heavy" } }),
        );
        cx.run_until_parked();
        assert_eq!(
            view.update(cx, |this, _| this
                .copies
                .values()
                .filter(|c| c.root.is_some())
                .count()),
            1,
            "the mod loads"
        );
        (view, cx)
    }

    #[test]
    fn repeated_mod_edits_start_a_new_vm_before_the_old_one_fills() {
        in_own_process("edits_restart_full_vm");
    }

    /// QuickJS frees evaluated modules only with their context, so each edit
    /// leaves the replaced version in the window's VM. At 16 MiB a version the
    /// 256 MiB ceiling fails a reload within twenty edits unless the window
    /// moves its mods to a new VM first. The full VM and its code cache go away.
    #[gpui::test]
    fn edits_restart_full_vm(cx: &mut gpui::TestAppContext) {
        if !running_alone("edits_restart_full_vm") {
            return;
        }
        let (view, cx) = open_heavy(cx, 16);
        let first = view.update(cx, |this, _| {
            std::rc::Rc::downgrade(this.runtime.as_ref().unwrap())
        });
        for version in 1..=40 {
            assert_eq!(
                edit_heavy(&view, version, 16, cx),
                (1, vec![]),
                "edit {version}"
            );
        }
        assert!(
            first.upgrade().is_none(),
            "the replaced VM, with its code cache, is freed"
        );
        let share = view.update(cx, |this, _| this.runtime.as_ref().unwrap().memory_share());
        assert!(
            share < super::RESTART_MODS_AT,
            "the current VM has room: {share}"
        );
    }

    #[test]
    fn a_reload_that_runs_out_of_memory_starts_a_new_vm() {
        in_own_process("out_of_memory_restarts_vm");
    }

    /// One version fills more than half the VM, so the first edit cannot fit
    /// beside it. The reload fails with out of memory. The window then loads
    /// the saved code in a new VM instead of leaving the failed view.
    #[gpui::test]
    fn out_of_memory_restarts_vm(cx: &mut gpui::TestAppContext) {
        if !running_alone("out_of_memory_restarts_vm") {
            return;
        }
        let (view, cx) = open_heavy(cx, 140);
        let first = view.update(cx, |this, _| {
            std::rc::Rc::downgrade(this.runtime.as_ref().unwrap())
        });
        assert!(
            view.update(cx, |this, _| this.runtime.as_ref().unwrap().memory_share())
                < super::RESTART_MODS_AT
        );
        assert_eq!(edit_heavy(&view, 1, 140, cx), (1, vec![]));
        assert!(first.upgrade().is_none(), "the exhausted VM is freed");
    }

    #[test]
    fn reload_errors_share_the_load_recovery_cap() {
        in_own_process("reload_recovery_cap");
    }

    #[gpui::test]
    fn reload_recovery_cap(cx: &mut gpui::TestAppContext) {
        if !running_alone("reload_recovery_cap") {
            return;
        }
        let (view, cx) = open_heavy(cx, 140);
        assert_eq!(edit_heavy(&view, 1, 140, cx), (1, vec![]));
        let fresh = view.update(cx, |this, _| {
            std::rc::Rc::downgrade(this.runtime.as_ref().unwrap())
        });
        let (loaded, errors) = edit_heavy(&view, 2, 140, cx);
        assert_eq!(loaded, 1, "a failed reload keeps the previous view");
        assert_eq!(errors.len(), 1, "the capped reload error is reported");
        view.update(cx, |this, _| {
            assert!(std::rc::Rc::ptr_eq(
                &fresh.upgrade().unwrap(),
                this.runtime.as_ref().unwrap()
            ));
            this.load_recovery =
                Some(std::time::Instant::now() - std::time::Duration::from_secs(61));
        });
        assert_eq!(edit_heavy(&view, 3, 140, cx), (1, vec![]));
        assert!(fresh.upgrade().is_none(), "a later edit can recover again");
    }

    #[test]
    fn unchanged_mod_events_do_not_restart_a_healthy_vm() {
        in_own_process("unchanged_mod_events");
    }

    #[gpui::test]
    fn unchanged_mod_events(cx: &mut gpui::TestAppContext) {
        if !running_alone("unchanged_mod_events") {
            return;
        }
        let (view, cx) = open_heavy(cx, 200);
        let first = view.update(cx, |this, _| {
            std::rc::Rc::downgrade(this.runtime.as_ref().unwrap())
        });
        std::fs::write(
            crate::mods::app_dir().join("mods/heavy/gpui-kit.d.ts"),
            "generated",
        )
        .unwrap();
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.files_changed(
                    vec!["mods/heavy".into(), "mods/heavy/main.js".into()],
                    window,
                    cx,
                );
            })
        });
        cx.run_until_parked();
        view.update(cx, |this, _| {
            assert!(std::rc::Rc::ptr_eq(
                &first.upgrade().unwrap(),
                this.runtime.as_ref().unwrap()
            ));
            assert!(this.copies.values().all(|c| c.error.is_none()));
        });
        assert_eq!(edit_heavy(&view, 1, 200, cx), (1, vec![]));
        assert!(
            first.upgrade().is_none(),
            "a real edit refreshes the healthy full VM"
        );
        assert_eq!(
            edit_heavy(&view, 2, 200, cx),
            (1, vec![]),
            "healthy proactive refreshes are not capped"
        );
    }

    #[test]
    fn failed_mass_mounts_retry_on_a_fresh_vm() {
        in_own_process("mounts_restart_full_vm");
    }

    #[gpui::test]
    fn mounts_restart_full_vm(cx: &mut gpui::TestAppContext) {
        if !running_alone("mounts_restart_full_vm") {
            return;
        }
        let (view, cx) = open_heavy(cx, 140);
        let first = view.update(cx, |this, _| {
            std::rc::Rc::downgrade(this.runtime.as_ref().unwrap())
        });
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.chrome = serde_json::from_value(
                    serde_json::json!({"id":"empty","type":"column","children":[]}),
                )
                .unwrap();
                this.sync(window, cx);
            })
        });
        assert_eq!(edit_heavy(&view, 1, 140, cx), (0, vec![]));
        let share = view.update(cx, |this, _| this.runtime.as_ref().unwrap().memory_share());
        eprintln!("heap share before mount: {share}");
        assert!(share < super::RESTART_MODS_AT);
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.chrome = serde_json::from_value(serde_json::json!({
                    "id":"many","type":"column","children": (0..20).map(|i| serde_json::json!({
                        "id":format!("copy{i}"),"type":"block","content":{"mod":"heavy"}
                    })).collect::<Vec<_>>()
                }))
                .unwrap();
                this.sync(window, cx);
                eprintln!(
                    "heap share after mount: {}",
                    this.runtime.as_ref().unwrap().memory_share()
                );
            })
        });
        cx.run_until_parked();
        let (loaded, errors) = view.update(cx, |this, _| {
            (
                this.copies.values().filter(|c| c.root.is_some()).count(),
                this.copies
                    .values()
                    .filter_map(|c| c.error.clone())
                    .collect::<Vec<_>>(),
            )
        });
        assert_eq!(loaded, 20, "{errors:?}");
        assert!(errors.is_empty());
        assert!(first.upgrade().is_none(), "the exhausted VM is freed");
    }

    #[test]
    fn opaque_load_errors_near_the_limit_retry_only_once() {
        in_own_process("opaque_load_recovery");
    }

    #[gpui::test]
    fn opaque_load_recovery(cx: &mut gpui::TestAppContext) {
        if running_alone("opaque_load_recovery") {
            check_failed_load_recovery(cx, 200, "throw null;");
        }
    }

    #[test]
    fn oversized_mods_do_not_restart_forever() {
        in_own_process("oversized_load_recovery");
    }

    #[gpui::test]
    fn oversized_load_recovery(cx: &mut gpui::TestAppContext) {
        if running_alone("oversized_load_recovery") {
            check_failed_load_recovery(cx, 1, &heavy_mod(0, 300));
        }
    }

    fn check_failed_load_recovery(cx: &mut gpui::TestAppContext, held_mib: usize, broken: &str) {
        let (view, cx) = open_heavy(cx, held_mib);
        let folder = crate::mods::app_dir().join("mods/broken");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("mod.json"), r#"{"place":"none"}"#).unwrap();
        std::fs::write(folder.join("main.js"), broken).unwrap();
        crate::mods::set_shared("vmdead.sentinel".into(), serde_json::json!(42));
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.open_overlay(
                    "dialog".into(),
                    serde_json::json!({"kind":"dialog","mod":"heavy"}),
                    window,
                    cx,
                );
            })
        });
        let first = view.update(cx, |this, _| {
            std::rc::Rc::downgrade(this.runtime.as_ref().unwrap())
        });
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.sync_folders(window, cx);
                this.chrome = serde_json::from_value(serde_json::json!({
                    "id":"root","type":"row","children":[
                        {"id":"heavy","type":"block","content":{"mod":"heavy"}},
                        {"id":"broken","type":"block","content":{"mod":"broken"}}
                    ]
                }))
                .unwrap();
                this.sync(window, cx);
            })
        });
        cx.run_until_parked();
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        assert!(first.upgrade().is_none(), "a failed load gets one fresh VM");
        let fresh = view.update(cx, |this, _| {
            std::rc::Rc::downgrade(this.runtime.as_ref().unwrap())
        });
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(2));
        cx.run_until_parked();
        view.update(cx, |this, _| {
            assert!(std::rc::Rc::ptr_eq(
                &fresh.upgrade().unwrap(),
                this.runtime.as_ref().unwrap()
            ));
            assert_eq!(this.copies.values().filter(|c| c.root.is_some()).count(), 2);
            assert_eq!(
                crate::mods::shared("vmdead.sentinel"),
                Some(serde_json::json!(42))
            );
            let errors: Vec<_> = this
                .copies
                .values()
                .filter_map(|c| c.error.as_ref())
                .collect();
            assert_eq!(errors.len(), 1, "the broken mod's error is still reported");
            if held_mib == 200 {
                assert!(this.runtime.as_ref().unwrap().memory_share() >= super::RESTART_MODS_AT);
                assert!(!errors[0].contains("out of memory"), "{errors:?}");
            }
        });
        cx.update(|window, cx| {
            let this = view.read(cx);
            let dialog = this.overlays.iter().find(|o| o.id == "dialog").unwrap();
            assert!(this.copies[&dialog.slot].root.is_some());
            assert!(
                dialog.focus.contains_focused(window, cx),
                "the reopened dialog keeps the keyboard"
            );
        });
    }

    #[test]
    fn persistent_load_errors_do_not_restart_on_layout_switches() {
        in_own_process("load_recovery_survives_switches");
    }

    #[gpui::test]
    fn load_recovery_survives_switches(cx: &mut gpui::TestAppContext) {
        if !running_alone("load_recovery_survives_switches") {
            return;
        }
        let home = crate::mods::app_dir();
        std::fs::create_dir_all(home.join("layouts")).unwrap();
        for name in ["broken", "other"] {
            let folder = home.join("mods").join(name);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("mod.json"), r#"{"place":"none"}"#).unwrap();
            std::fs::write(folder.join("main.js"), "export default class {").unwrap();
        }
        for (layout, bad) in [
            ("bad-a", "broken"),
            ("bad-b", "broken"),
            ("bad-other", "other"),
        ] {
            std::fs::write(
                home.join(format!("layouts/{layout}.json")),
                serde_json::json!({
                    "id":"root","type":"row","children":[
                        {"id":"heavy","type":"block","content":{"mod":"heavy"}},
                        {"id":"bad","type":"block","content":{"mod":bad}}
                    ]
                })
                .to_string(),
            )
            .unwrap();
        }
        let (view, cx) = open_heavy(cx, 200);
        let first = view.update(cx, |this, _| {
            std::rc::Rc::downgrade(this.runtime.as_ref().unwrap())
        });
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.sync_folders(window, cx);
                this.switch_layout(Some("bad-a"), window, cx);
            })
        });
        cx.run_until_parked();
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        assert!(
            first.upgrade().is_none(),
            "the initial load failure gets one recovery"
        );
        let fresh = view.update(cx, |this, _| {
            std::rc::Rc::downgrade(this.runtime.as_ref().unwrap())
        });
        for (layout, expired) in [
            ("bad-b", false),
            ("bad-a", false),
            ("bad-other", false),
            ("bad-b", true),
        ] {
            if expired {
                view.update(cx, |this, _| {
                    this.load_recovery =
                        Some(std::time::Instant::now() - std::time::Duration::from_secs(61))
                });
            }
            cx.update(|window, cx| {
                view.update(cx, |this, cx| {
                    this.switch_layout(Some(layout), window, cx);
                    this.files_changed(vec!["layouts/.state/bad-a.json".into()], window, cx);
                    this.files_changed(vec!["mods/heavy".into()], window, cx);
                })
            });
            cx.run_until_parked();
            if layout == "bad-b" && !expired {
                let (_, errors) = edit_heavy(&view, 1, 200, cx);
                assert_eq!(
                    errors.len(),
                    2,
                    "a real edit reports its reload error during the cooldown"
                );
                let (_, errors) = edit_heavy(&view, 2, 1, cx);
                assert_eq!(
                    errors.len(),
                    1,
                    "a small repair can still reload in the current VM"
                );
            }
            view.update(cx, |this, _| {
                assert!(
                    std::rc::Rc::ptr_eq(&fresh.upgrade().unwrap(), this.runtime.as_ref().unwrap()),
                    "{layout} must not restart the VM"
                );
                assert!(this.runtime.as_ref().unwrap().memory_share() >= super::RESTART_MODS_AT);
                assert_eq!(
                    this.copies.values().filter(|c| c.error.is_some()).count(),
                    1
                );
                assert_eq!(this.copies.values().filter(|c| c.root.is_some()).count(), 1);
            });
        }
        std::fs::write(home.join("mods/broken/main.js"), "throw null;").unwrap();
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.files_changed(vec!["mods/broken/main.js".into()], window, cx);
            })
        });
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        let state = view.update(cx, |this, _| {
            format!(
                "cooldown={:?} suppressed={:?} copies={:?}",
                this.load_recovery.map(|t| t.elapsed()),
                this.failed_loads,
                this.copies
                    .values()
                    .map(|c| (&c.inst.name, &c.error))
                    .collect::<Vec<_>>()
            )
        });
        assert!(
            fresh.upgrade().is_none(),
            "its own source edit allows another recovery: {state}"
        );
        view.update(cx, |this, _| {
            assert_eq!(
                this.copies.values().filter(|c| c.error.is_some()).count(),
                1
            );
        });
    }

    #[test]
    fn layout_terminals_survive_stream_loss_until_confirmed_closed() {
        in_own_process("layout_terminal_stream_loss");
    }

    #[gpui::test]
    fn layout_terminal_stream_loss(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("layout_terminal_stream_loss") {
            return;
        }
        let (view, cx) = open_window(
            cx,
            "neighbor",
            "",
            json!({
                "id": "root", "type": "row", "children": [
                    { "id": "left", "type": "column", "children": [
                        { "id": "terminal", "type": "block", "content": { "terminal": "t1" } }
                    ] },
                    { "id": "right", "type": "column", "children": [
                        { "id": "neighbor", "type": "block", "content": { "mod": "neighbor" } }
                    ] }
                ]
            }),
        );
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                let saved = |this: &mut super::AppWindow| -> crate::layout::Node {
                    this.save();
                    serde_json::from_str(
                        &std::fs::read_to_string(super::layout_path("test")).unwrap(),
                    )
                    .unwrap()
                };
                let original = this.chrome.clone();
                this.terms["terminal"]
                    .view
                    .update(cx, |v, _| v.ended = Some("holder_lost".into()));
                this.terminal_ended("terminal", window, cx);
                assert_eq!(this.chrome, original);
                assert_eq!(
                    saved(this),
                    original,
                    "saving while disconnected must retain the slot"
                );
                this.live
                    .insert("t1".into(), json!({"pid": 1, "state": "live"}));
                this.tend_terminals(false, window, cx);
                assert!(
                    this.terms["terminal"].view.read(cx).ended.is_none(),
                    "recovered terminal reattaches"
                );

                let mut closed = original.clone();
                closed.remove_slot("terminal");
                this.terms["terminal"]
                    .view
                    .update(cx, |v, _| v.ended = Some("exited".into()));
                this.terminal_ended("terminal", window, cx);
                assert_eq!(this.chrome, closed, "exit removes only the slot");
                assert_eq!(saved(this), closed);

                let error = |kind| Err(crate::hc::RpcError(json!({"data": {"kind": kind}})).into());
                for (result, stale, removed) in [
                    (
                        Ok(json!({"state": "finished", "reason": "holder_lost"})),
                        false,
                        true,
                    ),
                    (error("not_found"), false, false),
                    (error("unavailable"), false, false),
                    (
                        Ok(json!({"state": "finished", "reason": "holder_lost"})),
                        true,
                        false,
                    ),
                    (
                        Ok(json!({"state": "live", "reason": "holder_lost"})),
                        false,
                        false,
                    ),
                ] {
                    this.chrome = original.clone();
                    this.sync(window, cx);
                    let generation = this.core_generation;
                    if stale {
                        this.core_generation += 1;
                    }
                    this.checking_closed = true;
                    this.checked_closed(
                        generation,
                        vec![("terminal".into(), "t1".into(), result)],
                        window,
                        cx,
                    );
                    assert!(!this.checking_closed);
                    let expected = if removed { &closed } else { &original };
                    assert_eq!(&this.chrome, expected);
                    assert_eq!(&saved(this), expected);
                }
            })
        });
    }

    #[test]
    fn a_new_vm_loads_the_open_popup_again() {
        in_own_process("new_vm_keeps_popup");
    }

    /// A popup's copy loads when it opens, not with the layout's. When the
    /// window moves its mods to a new VM, the open popup loads there too
    /// instead of staying an empty frame that holds the keyboard.
    #[gpui::test]
    fn new_vm_keeps_popup(cx: &mut gpui::TestAppContext) {
        if !running_alone("new_vm_keeps_popup") {
            return;
        }
        let (view, cx) = open_heavy(cx, 1);
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.open_overlay(
                    "menu".into(),
                    serde_json::json!({ "kind": "popup", "mod": "heavy" }),
                    window,
                    cx,
                )
            })
        });
        cx.run_until_parked();
        let popup = |view: &gpui::Entity<super::AppWindow>, cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| {
                let this = view.read(cx);
                let o = this
                    .overlays
                    .iter()
                    .find(|o| o.id == "menu")
                    .expect("the popup stays open");
                let copy = this.copies.get(&o.slot);
                (
                    copy.is_some_and(|c| c.root.is_some() && c.error.is_none()),
                    o.focus.contains_focused(window, cx),
                )
            })
        };
        assert_eq!(
            popup(&view, cx),
            (true, true),
            "the popup shows its mod and holds the keyboard"
        );
        let note = serde_json::json!({ "kind": "toast", "notification": { "title": "Saved", "body": "", "level": "info" } });
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.open_overlay("note".into(), note, window, cx)
            })
        });
        let first = view.update(cx, |this, _| {
            std::rc::Rc::downgrade(this.runtime.as_ref().unwrap())
        });
        cx.update(|window, cx| view.update(cx, |this, cx| this.restart_mods(window, cx)));
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        assert!(first.upgrade().is_none(), "the old VM is freed");
        assert_eq!(
            popup(&view, cx),
            (true, true),
            "on the new VM the popup shows its mod again"
        );
        assert!(
            view.update(cx, |this, _| !this.overlays.iter().any(|o| o.id == "note")),
            "a toast is not shown twice"
        );
        assert_eq!(
            view.update(cx, |this, _| this
                .copies
                .values()
                .filter(|c| c.root.is_some())
                .count()),
            2,
            "the block and the popup"
        );
    }

    #[test]
    fn showing_the_tab_again_gives_its_pane_the_keyboard() {
        in_own_process("tab_shown_again");
    }

    /// A home page in a stack beside the tab: a space made while it shows
    /// gets the keyboard once `layout.select` shows the tab again.
    #[gpui::test]
    fn tab_shown_again(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("tab_shown_again") {
            return;
        }
        let (view, cx) = open_window(
            cx,
            "home",
            "",
            json!({
                "id": "center", "type": "stack", "active": "main", "children": [
                    { "id": "main", "type": "block", "content": { "tab": "active" } },
                    { "id": "home", "type": "block", "content": { "mod": "home" } }
                ]
            }),
        );
        let select = |child: &str, cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| {
                view.update(cx, |this, cx| {
                    this.run(
                        "layout.select",
                        json!({ "stack": "center", "child": child }),
                        window,
                        cx,
                    )
                })
            });
            cx.run_until_parked();
        };
        select("home", cx);
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.model.add_space(
                    "sp1",
                    "",
                    "/tmp",
                    crate::model::Tab::new("tb1", "", "p1", "t1"),
                );
                this.sync(window, cx);
            })
        });
        cx.run_until_parked();
        let pane_focused = |cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| {
                view.read(cx)
                    .pane_focus("p1", cx)
                    .unwrap()
                    .is_focused(window)
            })
        };
        assert!(
            !pane_focused(cx),
            "hidden, the pane can't hold the keyboard"
        );
        select("main", cx);
        assert!(pane_focused(cx));
    }

    #[test]
    fn close_keys_dismiss_the_top_dialog_without_closing_the_tab() {
        in_own_process("close_keys_dismiss_dialog");
    }

    #[gpui::test]
    fn close_keys_dismiss_dialog(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("close_keys_dismiss_dialog") {
            return;
        }
        let (view, cx) = open_window(
            cx,
            "unused",
            "",
            json!({
                "id": "root", "type": "block", "content": { "tab": "active" }
            }),
        );
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.model.add_space(
                    "sp1",
                    "",
                    "/tmp",
                    crate::model::Tab::new("tb1", "", "p1", "t1"),
                );
                this.sync(window, cx);
                this.open_overlay("bottom".into(), json!({"kind": "dialog"}), window, cx);
                for kind in ["dialog", "popup"] {
                    for name in ["tab.close", "pane.close"] {
                        let mut bindings = vec![None, Some(json!({}))];
                        if name == "tab.close" {
                            bindings.extend([
                                Some(json!({"confirmed": true})),
                                Some(json!({"id": null})),
                                Some(json!({"id": null, "confirmed": true})),
                            ]);
                        } else {
                            bindings.push(Some(json!({"pane": null})));
                        }
                        for args in bindings {
                            this.open_overlay("top".into(), json!({"kind": kind}), window, cx);
                            if let Some(args) = args {
                                this.run_key(name, args, window, cx);
                            } else {
                                this.run_action(name, window, cx);
                            }
                            assert!(!this.overlays.iter().any(|o| o.id == "top"));
                            assert!(this.overlays.iter().any(|o| o.id == "bottom"));
                            assert_eq!(this.model.focused_pane().as_deref(), Some("p1"));
                            assert!(this.model.tab("tb1").is_some());
                        }
                    }
                }
            })
        });
    }

    #[test]
    fn a_second_rename_press_closes_the_prompt() {
        in_own_process("rename_prompt_opens_once");
    }

    #[gpui::test]
    fn rename_prompt_opens_once(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("rename_prompt_opens_once") {
            return;
        }
        let (view, cx) = open_window(
            cx,
            "unused",
            "",
            json!({
                "id": "root", "type": "block", "content": { "tab": "active" }
            }),
        );
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.model.add_space(
                    "sp1",
                    "",
                    "/tmp",
                    crate::model::Tab::new("tb1", "", "p1", "t1"),
                );
                this.sync(window, cx);
                let prompts = |this: &super::AppWindow| {
                    this.overlays.iter().filter(|o| o.id == "rename").count()
                };
                this.run("tab.rename", json!({}), window, cx);
                assert_eq!(prompts(this), 1);
                this.run("tab.rename", json!({}), window, cx);
                assert_eq!(prompts(this), 0, "a second press closes the prompt");
                this.run("tab.rename", json!({}), window, cx);
                assert_eq!(prompts(this), 1, "and a third opens it again");
            })
        });
    }

    #[test]
    fn agent_select_uses_the_list_order() {
        in_own_process("agent_select_position");
    }

    #[gpui::test]
    fn agent_select_position(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("agent_select_position") {
            return;
        }
        let (view, cx) = open_window(
            cx,
            "order",
            r#"
            import { View, div } from "gpui-kit";
            import { setAgentOrder } from "herdr";
            export default class Order extends View {
                render() {
                    setAgentOrder(["t2", "t1"]);
                    return div();
                }
            }
        "#,
            json!({
                "id": "root", "type": "block", "content": { "mod": "order" }
            }),
        );
        cx.update(|_, cx| {
            view.update(cx, |this, _| {
                this.folders.retain(|id, _| id == "order");
                this.model = crate::model::Model::default();
                let mut tab = crate::model::Tab::new("tb1", "", "p1", "t1");
                tab.root.split(
                    "p1",
                    super::Axis::Row,
                    crate::model::pane("p2", "t2"),
                    "split".into(),
                );
                this.model.add_space("sp1", "", "/tmp", tab);
                this.model
                    .set_word("t1", Some("idle".into()), Some("claude".into()), false);
                this.model
                    .set_word("t2", Some("idle".into()), Some("codex".into()), false);
            })
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                for (index, pane) in [(1, "p2"), (2, "p1")] {
                    let reply =
                        this.run_as("agent.select", json!({ "index": index }), false, window, cx);
                    assert!(reply.get("error").is_none(), "{reply}");
                    assert_eq!(this.model.focused_pane().as_deref(), Some(pane));
                }
                for index in [json!(0), json!(3), json!(-1), json!(1.5)] {
                    let reply =
                        this.run_as("agent.select", json!({ "index": index }), false, window, cx);
                    assert!(reply.get("error").is_some(), "{reply}");
                    assert_eq!(
                        this.model.focused_pane().as_deref(),
                        Some("p1"),
                        "invalid index {index} leaves focus alone"
                    );
                }
            })
        });
    }

    #[test]
    fn panes_resize_from_the_keyboard() {
        in_own_process("pane_resize_checks_direction");
    }

    #[gpui::test]
    fn pane_resize_checks_direction(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("pane_resize_checks_direction") {
            return;
        }
        let (view, cx) = open_window(
            cx,
            "unused",
            "",
            json!({
                "id": "root", "type": "block", "content": { "tab": "active" }
            }),
        );
        cx.simulate_resize(gpui::size(gpui::px(1000.0), gpui::px(600.0)));
        let mut split = crate::model::Tab::new("tb1", "", "p1", "t1");
        split.root.split(
            "p1",
            super::Axis::Row,
            crate::model::pane("p2", "t2"),
            "row".into(),
        );
        view.update_in(cx, |this, window, cx| {
            this.model.add_space("sp1", "", "/tmp", split);
            this.documents.entry(String::new()).or_default().available = true;
            this.sync(window, cx);
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let sizes = |this: &super::AppWindow| {
            serde_json::to_value(&this.model.tab("tb1").unwrap().root).unwrap()
        };
        view.update_in(cx, |this, window, cx| {
            let before = sizes(this);
            let r = this.run_as(
                "pane.resize",
                json!({ "pane": "p1", "direction": "sideways" }),
                false,
                window,
                cx,
            );
            assert!(r.get("error").is_some(), "{r}");
            assert!(
                this.run_as(
                    "pane.resize",
                    json!({ "pane": "nope", "direction": "left" }),
                    false,
                    window,
                    cx
                )
                .get("error")
                .is_some()
            );
            this.documents.get_mut("").unwrap().available = false;
            let r = this.run_as(
                "pane.resize",
                json!({ "pane": "p1", "direction": "right" }),
                false,
                window,
                cx,
            );
            assert!(
                r.get("error").is_some(),
                "its machine's layout is unavailable: {r}"
            );
            assert_eq!(sizes(this), before);
            this.documents.get_mut("").unwrap().available = true;
            let r = this.run_as(
                "pane.resize",
                json!({ "pane": "p1", "direction": "right" }),
                false,
                window,
                cx,
            );
            assert!(r.get("error").is_none(), "{r}");
            assert_ne!(sizes(this), before, "the divider moved");
            this.model.tab_mut("tb1").unwrap().root.split(
                "p1",
                super::Axis::Column,
                crate::model::pane("p3", "t3"),
                "col".into(),
            );
            this.sync(window, cx);
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let hide = |this: &mut super::AppWindow, hidden: bool| {
            this.model
                .tab_mut("tb1")
                .unwrap()
                .root
                .find_mut("col")
                .unwrap()
                .hidden = hidden
        };
        view.update_in(cx, |this, window, cx| {
            hide(this, true);
            let before = sizes(this);
            let r = this.run_as(
                "pane.resize",
                json!({ "pane": "p1", "direction": "down" }),
                false,
                window,
                cx,
            );
            assert!(
                r.get("error").is_some(),
                "drawn before, but in a hidden branch now: {r}"
            );
            assert_eq!(sizes(this), before);
            hide(this, false);
            let stack = this
                .model
                .tab_mut("tb1")
                .unwrap()
                .root
                .find_mut("col")
                .unwrap();
            stack.kind = super::Kind::Stack {
                children: stack.children().to_vec(),
                active: Some("p3".into()),
                header: None,
            };
            let before = sizes(this);
            for pane in ["p1", "col"] {
                let r = this.run_as(
                    "pane.resize",
                    json!({ "pane": pane, "direction": "right" }),
                    false,
                    window,
                    cx,
                );
                assert!(
                    r.get("error").is_some(),
                    "the inactive pane and its container cannot resize the visible row: {r}"
                );
                assert_eq!(sizes(this), before);
            }
            this.model
                .add_tab("sp1", crate::model::Tab::new("tb2", "", "q1", "u1"));
            this.sync(window, cx);
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        view.update_in(cx, |this, window, cx| {
            let before = sizes(this);
            let r = this.run_as(
                "pane.resize",
                json!({ "pane": "p1", "direction": "left" }),
                false,
                window,
                cx,
            );
            assert!(
                r.get("error").is_some(),
                "drawn before, but not on screen now: {r}"
            );
            assert_eq!(sizes(this), before);
            let r = this.run_as(
                "pane.resize",
                json!({ "direction": "left" }),
                false,
                window,
                cx,
            );
            assert!(
                r.get("error").is_none(),
                "the focused pane, with nothing beside it: nothing to move, {r}"
            );
        });
    }

    #[test]
    fn panes_take_names() {
        in_own_process("pane_rename_names_and_clears");
    }

    #[gpui::test]
    fn pane_rename_names_and_clears(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("pane_rename_names_and_clears") {
            return;
        }
        let (view, cx) = open_window(
            cx,
            "unused",
            "",
            json!({
                "id": "root", "type": "block", "content": { "tab": "active" }
            }),
        );
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.model.add_space(
                    "sp1",
                    "",
                    "/tmp",
                    crate::model::Tab::new("tb1", "", "p1", "t1"),
                );
                this.documents.entry(String::new()).or_default().available = true;
                this.sync(window, cx);
                let title = |this: &super::AppWindow| {
                    this.model
                        .tab("tb1")
                        .and_then(|c| c.root.find("p1"))
                        .and_then(|n| n.title.clone())
                };
                let r = this.run_as(
                    "pane.rename",
                    json!({ "pane": "p1", "name": "  server  " }),
                    false,
                    window,
                    cx,
                );
                assert!(r.get("error").is_none(), "{r}");
                assert_eq!(title(this).as_deref(), Some("server"), "trimmed");
                assert!(
                    this.run_as("pane.rename", json!({ "name": "" }), false, window, cx)
                        .get("error")
                        .is_none()
                );
                assert_eq!(
                    title(this),
                    None,
                    "empty: unnamed again (default: the focused pane)"
                );
                assert!(
                    this.run_as(
                        "pane.rename",
                        json!({ "pane": "nope", "name": "x" }),
                        false,
                        window,
                        cx
                    )
                    .get("error")
                    .is_some()
                );
                assert!(
                    this.run_as("pane.rename", json!({ "pane": "p1" }), false, window, cx)
                        .get("error")
                        .is_some(),
                    "scripts get no prompt"
                );
                this.run("pane.rename", json!({}), window, cx);
                assert_eq!(
                    this.overlays.iter().filter(|o| o.id == "rename").count(),
                    1,
                    "a person is asked"
                );
            })
        });
    }

    #[test]
    fn pane_ring_follows_keyboard_focus() {
        in_own_process("pane_ring_focus");
    }

    #[gpui::test]
    fn pane_ring_focus(cx: &mut gpui::TestAppContext) {
        if !running_alone("pane_ring_focus") {
            return;
        }
        let (view, cx) = open_window(
            cx,
            "unused",
            "",
            serde_json::json!({
                "id": "pane", "type": "block", "content": { "terminal": "t1" }
            }),
        );
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.focused_pane = Some("pane".into());
                let pane = this.pane_focus("pane", cx).unwrap();
                pane.focus(window, cx);
                assert!(this.focused_path(window, cx).contains("pane"));
                let input = cx.focus_handle();
                input.focus(window, cx);
                assert!(this.focused_path(window, cx).is_empty());
                assert_eq!(this.focused_pane.as_deref(), Some("pane"));
                pane.focus(window, cx);
                assert!(this.focused_path(window, cx).contains("pane"));
            })
        });
        cx.deactivate_window();
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                assert!(this.focused_path(window, cx).contains("pane"));
            })
        });
    }

    #[test]
    fn the_veil_covers_the_panes_that_are_not_selected() {
        in_own_process("pane_veil");
    }

    /// A frame's `veil` fades every pane but the tab's selected one. It
    /// follows the selection, not the keyboard: a dialog or input taking the
    /// keyboard veils nothing more. A zoomed tab shows one pane, unveiled.
    #[gpui::test]
    fn pane_veil(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("pane_veil") {
            return;
        }
        let (view, cx) = open_window(
            cx,
            "unused",
            "",
            json!({
                "id": "main", "type": "block", "content": { "tab": "active", "pane": { "veil": 0.5 } }
            }),
        );
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.model.add_space(
                    "s1",
                    "one",
                    "",
                    crate::model::Tab::new("a", "a", "pa", "t1"),
                );
                assert!(this.model.split("pa", crate::layout::Axis::Row, "pb", "t2"));
                this.model.select_tab("a");
                assert!(this.model.focus_pane("pa"));
                this.sync(window, cx);
                let veils = |this: &super::AppWindow| {
                    let v = this.pane_frame().and_then(|f| f.style.veil);
                    (this.veil(v, "pa"), this.veil(v, "pb"))
                };
                assert_eq!(veils(this), (None, Some(0.5)));
                let input = cx.focus_handle();
                input.focus(window, cx);
                assert_eq!(
                    veils(this),
                    (None, Some(0.5)),
                    "the keyboard elsewhere veils nothing more"
                );
                assert!(this.model.focus_pane("pb"));
                this.sync(window, cx);
                assert_eq!(veils(this), (Some(0.5), None));
            })
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let veiled = cx
            .update(|_, cx| view.read_with(cx, |this, _| this.bounds.borrow().get("pa").copied()))
            .expect("pa was painted");
        cx.simulate_click(veiled.center(), Default::default());
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                assert_eq!(
                    this.model.focused_pane().as_deref(),
                    Some("pa"),
                    "a click goes through the veil"
                );
                assert_eq!(
                    (this.veil(Some(0.5), "pa"), this.veil(Some(0.5), "pb")),
                    (None, Some(0.5))
                );
                // Zooming the other pane selects it: it's the one drawn.
                this.run("pane.zoom", json!({ "pane": "pb" }), window, cx);
                assert_eq!(this.model.focused_pane().as_deref(), Some("pb"));
                assert_eq!(
                    (this.veil(Some(0.5), "pa"), this.veil(Some(0.5), "pb")),
                    (None, None),
                    "a zoomed tab isn't veiled"
                );
            })
        });
    }

    #[test]
    fn new_tabs_without_focus_leave_the_shown_tab() {
        in_own_process("tab_new_without_focus");
    }

    /// `tab.new {mod, focus: false}` adds the tab at the end of its space,
    /// in the shown space or another, and keeps what is shown; without focus the
    /// new tab is shown.
    #[gpui::test]
    fn tab_new_without_focus(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("tab_new_without_focus") {
            return;
        }
        let (view, cx) = open_window(
            cx,
            "board",
            "",
            json!({
                "id": "main", "type": "block", "content": { "tab": "active" }
            }),
        );
        let shown = |cx: &mut gpui::VisualTestContext| {
            cx.update(|_, cx| {
                view.read_with(cx, |this, _| {
                    (
                        this.model.active.clone().unwrap_or_default(),
                        this.model
                            .active_tab()
                            .map(|c| c.id.clone())
                            .unwrap_or_default(),
                    )
                })
            })
        };
        let new_tab = |args: serde_json::Value, cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| {
                view.update(cx, |this, cx| {
                    // No core here: count its layout as read, as a connected core's would be.
                    this.documents.entry(String::new()).or_default().available = true;
                    this.run_as("tab.new", args, false, window, cx)
                })
            })
        };
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.model.add_space(
                    "s1",
                    "one",
                    "",
                    crate::model::Tab::new("a", "a", "pa", "t1"),
                );
                this.model.add_space(
                    "s2",
                    "two",
                    "",
                    crate::model::Tab::new("b", "b", "pb", "t2"),
                );
                this.model.select_tab("a");
                this.sync(window, cx);
            })
        });
        assert_eq!(shown(cx), ("s1".into(), "a".into()));

        let here = new_tab(json!({ "space": "s1", "mod": "board", "focus": false }), cx);
        assert_eq!(here["space"], "s1", "{here}");
        assert_eq!(shown(cx), ("s1".into(), "a".into()));
        let s1_tabs = cx.update(|_, cx| {
            view.read_with(cx, |this, _| this.model.space("s1").unwrap().tabs.len())
        });
        assert_eq!(s1_tabs, 2);
        let refused = new_tab(
            json!({ "space": "s1", "mod": "board", "focus": "false" }),
            cx,
        );
        assert!(
            refused["error"]
                .as_str()
                .is_some_and(|e| e.contains("true or false")),
            "{refused}"
        );
        let there = new_tab(json!({ "space": "s2", "mod": "board", "focus": false }), cx);
        assert_eq!(there["space"], "s2", "{there}");
        assert_eq!(shown(cx), ("s1".into(), "a".into()));
        let s2_selected = cx.update(|_, cx| {
            view.read_with(cx, |this, _| this.model.space("s2").unwrap().active.clone())
        });
        assert_eq!(
            s2_selected.as_deref(),
            Some("b"),
            "s2 still opens on its own tab"
        );

        let shown_now = new_tab(json!({ "space": "s2", "mod": "board" }), cx);
        let tab = shown_now["tab"].as_str().unwrap().to_owned();
        assert_eq!(shown(cx), ("s2".into(), tab));
    }

    #[test]
    fn find_focus_survives_tab_and_space_switches() {
        in_own_process("find_focus_switches");
    }

    #[gpui::test]
    fn find_focus_switches(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("find_focus_switches") {
            return;
        }
        cx.update(gpui_base::init);
        let (view, cx) = open_window(
            cx,
            "unused",
            "",
            json!({
                "id": "main", "type": "block", "content": { "tab": "active" }
            }),
        );
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.model.add_space(
                    "s1",
                    "one",
                    "",
                    crate::model::Tab::new("a", "a", "pa", "t1"),
                );
                this.model
                    .add_tab("s1", crate::model::Tab::new("b", "b", "pb", "t2"));
                this.model.add_space(
                    "s2",
                    "two",
                    "",
                    crate::model::Tab::new("c", "c", "pc", "t3"),
                );
                this.model.select_tab("a");
                this.sync(window, cx);
                this.dispatch("terminal.search", &json!({}), true, window, cx);
            })
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("n e e d l e");
        for (action, args) in [
            ("tab.select", json!({"id": "b"})),
            ("tab.select", json!({"id": "a"})),
            ("space.select", json!({"id": "s2"})),
            ("space.select", json!({"id": "s1"})),
        ] {
            cx.update(|window, cx| {
                view.update(cx, |this, cx| {
                    this.dispatch(action, &args, true, window, cx);
                })
            });
            cx.run_until_parked();
            if args["id"] == "a" || args["id"] == "s1" {
                cx.update(|window, cx| {
                    view.update(cx, |this, cx| {
                        let term = this.pane_term("pa").unwrap();
                        assert!(
                            !term.focus.is_focused(window),
                            "returning must not send a find query to the program"
                        );
                        assert!(this.pane_focus("pa", cx).unwrap().is_focused(window));
                        assert!(
                            this.focused_path(window, cx).contains("pa"),
                            "Find focus must keep the pane ring"
                        );
                    })
                });
                cx.simulate_keystrokes("x");
            }
        }
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        cx.update(|window, cx| {
            view.update(cx, |this, _| {
                assert!(this.pane_term("pa").unwrap().focus.is_focused(window));
            })
        });
    }

    #[test]
    fn the_toast_clock_runs_only_while_a_toast_is_up() {
        in_own_process("toast_clock");
    }

    /// No mod root wakes for toasts it doesn't have: the clock starts with a
    /// toast and stops once the last one has left.
    #[gpui::test]
    fn toast_clock(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("toast_clock") {
            return;
        }
        let (view, cx) = open_window(
            cx,
            "probe",
            "import { View, div } from \"gpui-kit\";\nexport default class P extends View { render() { return div(); } }",
            json!({ "id": "probe", "type": "block", "content": { "mod": "probe" } }),
        );
        cx.run_until_parked();
        let roots: Vec<_> = view.update(cx, |this, _| {
            this.copies
                .values()
                .filter_map(|c| c.root.clone())
                .collect()
        });
        assert!(!roots.is_empty(), "no mod loaded");
        let running = |cx: &mut gpui::VisualTestContext| {
            roots
                .iter()
                .filter(|r| r.read_with(cx, |r, _| r.toast_clock_running()))
                .count()
        };
        assert_eq!(running(cx), 0, "no toasts, no clock");
        let root = roots[0].clone();
        cx.update(|window, cx| {
            root.update(cx, |r, cx| {
                r.push_toast(herdr_shell::ToastRequest::new("Saved"), window, cx)
            })
        });
        assert_eq!(
            running(cx),
            1,
            "a toast starts its root's clock, and only its"
        );
        cx.executor()
            .advance_clock(herdr_shell::ToastRequest::DEFAULT_TIMEOUT / 2);
        cx.run_until_parked();
        assert_eq!(
            (running(cx), root.read_with(cx, |r, _| r.toast_count())),
            (1, 1),
            "still up, still ticking"
        );
        cx.executor()
            .advance_clock(herdr_shell::ToastRequest::DEFAULT_TIMEOUT * 2);
        cx.run_until_parked();
        assert_eq!(
            root.read_with(cx, |r, _| r.toast_count()),
            0,
            "the toast timed out and left"
        );
        assert_eq!(running(cx), 0, "and the clock stopped with it");
    }

    #[test]
    fn text_blur_gives_the_keyboard_back_to_the_terminal() {
        in_own_process("text_blur_handoff");
    }

    #[gpui::test]
    fn text_blur_handoff(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("text_blur_handoff") {
            return;
        }
        let probe = r#"import { View, div } from "gpui-kit";
import { Input, InputState } from "gpui-base";
import { nextCommand, setShared } from "herdr";

export default class Probe extends View {
  init(_, cx) {
    this.field = InputState.new({ value: "search" });
    this.field.on("focus", () => setShared("probe.focused", true));
    this.field.on("blur", () => setShared("probe.blurred", this.field.value()));
    cx.spawn(async () => {
      for (;;) {
        if (await nextCommand() === "focus") this.field.focus();
      }
    });
  }
  render() {
    return div().size_full()
      .on_key_down((event, cx) => {
        if (event.key === "escape") {
          this.field.blur();
          cx.stop_propagation();
        }
      })
      .child(Input.new(this.field));
  }
}
"#;
        let (view, cx) = open_window(
            cx,
            "probe",
            probe,
            json!({
                "id": "root", "type": "row", "children": [
                    { "id": "main", "type": "block", "content": { "tab": "active" } },
                    { "id": "probe", "type": "block", "content": { "mod": "probe" } }
                ]
            }),
        );
        cx.update(|window, cx| {
            window.activate_window();
            view.update(cx, |this, cx| {
                this.model.add_space(
                    "s1",
                    "one",
                    "",
                    crate::model::Tab::new("a", "a", "pa", "t1"),
                );
                this.live.insert("t1".into(), json!({ "address": "t1" }));
                this.sync(window, cx);
            });
        });
        let settle = |cx: &mut gpui::VisualTestContext| {
            for _ in 0..3 {
                cx.update(|window, cx| {
                    window.simulate_next_frame(cx);
                    window.draw(cx).clear(cx);
                });
                cx.run_until_parked();
            }
        };
        settle(cx);
        cx.update(|window, cx| view.update(cx, |this, cx| this.focus_block("probe", window, cx)));
        settle(cx);
        assert_eq!(crate::mods::shared("probe.focused"), Some(json!(true)));

        cx.simulate_keystrokes("escape");
        settle(cx);

        assert_eq!(crate::mods::shared("probe.blurred"), Some(json!("search")));
        cx.update(|window, cx| {
            let this = view.read(cx);
            assert!(this.terms["pa"].focus.is_focused(window));
        });
    }

    #[test]
    fn pane_background_tracks_the_drawable_alternate_screen() {
        in_own_process("pane_background");
    }

    #[gpui::test]
    fn pane_background(cx: &mut gpui::TestAppContext) {
        use crate::layout::{Content, Kind};
        use serde_json::json;
        if !running_alone("pane_background") {
            return;
        }
        let probe = r#"
import { View, div } from "gpui-kit";
import { panes, props, setShared } from "herdr";
export default class Probe extends View {
  render() {
    setShared("probe.color", panes().find(p => p.pane === props().pane).program_background);
    return div().size_full();
  }
}
"#;
        let (view, cx) = open_window(
            cx,
            "probe",
            probe,
            json!({
                "id": "main", "type": "block", "content": {
                    "tab": "active",
                    "pane": {"lone": true, "radius": 0, "header": {
                        "content": {"mod": "probe"}, "program_background": true
                    }}
                }
            }),
        );
        let term = cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.model.add_space(
                    "s1",
                    "one",
                    "",
                    crate::model::Tab::new("a", "a", "pa", "t1"),
                );
                this.live.insert("t1".into(), json!({"address": "t1"}));
                this.sync(window, cx);
                this.terms["pa"].view.clone()
            })
        });
        let draw = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear(cx));
        };
        draw(cx);
        assert_eq!(crate::mods::shared("probe.color"), Some(json!(null)));

        let fill = |rows, rgb| {
            (1..=rows)
                .map(|row| format!("\x1b[{row};1H\x1b[48;2;{rgb}m\x1b[2K"))
                .collect::<String>()
        };
        let output = |cx: &mut gpui::VisualTestContext, bytes: &[u8]| {
            term.update(cx, |t, cx| t.ingest_test_output(bytes, cx));
            cx.executor()
                .advance_clock(std::time::Duration::from_millis(34));
            draw(cx);
        };
        let rows = term.update(cx, |t, _| t.dimensions().1);
        let blue = fill(rows, "24;87;149");
        let red = fill(rows, "173;55;79");
        output(cx, format!("\x1b[?1049h{blue}\x1b[?2026h{red}").as_bytes());
        assert_eq!(crate::mods::shared("probe.color"), Some(json!("#185795")));
        output(cx, b"\x1b[?2026l");
        assert_eq!(crate::mods::shared("probe.color"), Some(json!("#ad374f")));
        output(cx, b"\x1b[?2026h\x1b[?1049l");
        assert_eq!(crate::mods::shared("probe.color"), Some(json!("#ad374f")));
        output(cx, b"\x1b[?2026l");
        assert_eq!(crate::mods::shared("probe.color"), Some(json!(null)));

        term.update(cx, |t, cx| {
            t.ingest_test_output(format!("\x1b[?1049h{blue}").as_bytes(), cx);
            t.ingest_test_output(b"\x1b[?1049l", cx);
        });
        draw(cx);
        assert_eq!(crate::mods::shared("probe.color"), Some(json!(null)));

        // A picker covers most cells but leaves the surrounding program visible.
        output(cx, format!("\x1b[?1049h{blue}").as_bytes());
        let (cols, rows) = term.update(cx, |t, _| t.dimensions());
        let fill_popup = " ".repeat(usize::from(cols - 4));
        let popup: String = (3..rows - 1)
            .map(|row| format!("\x1b[{row};3H\x1b[48;2;173;55;79m{fill_popup}"))
            .collect();
        output(cx, popup.as_bytes());
        assert_eq!(crate::mods::shared("probe.color"), Some(json!("#185795")));

        // Shrinking truncates the blue part of this screen without any program output.
        let red_strip = " ".repeat(10);
        let strip: String = (1..=rows)
            .map(|row| format!("\x1b[{row};1H\x1b[48;2;173;55;79m{red_strip}"))
            .collect();
        output(cx, format!("{blue}{strip}").as_bytes());
        assert_eq!(crate::mods::shared("probe.color"), Some(json!("#185795")));
        let height = cx.update(|window, _| window.viewport_size().height);
        cx.simulate_resize(gpui::size(gpui::px(88.), height));
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(term.update(cx, |t, _| t.dimensions().0) <= 10);
        assert_eq!(
            term.update(cx, |t, _| t.program_background()),
            Some(crate::vt::Rgb(173, 55, 79))
        );
        assert_eq!(crate::mods::shared("probe.color"), Some(json!("#ad374f")));

        // Ghostty releases the hold during resize. The first resized draw is normal.
        output(cx, b"\x1b[?2026h\x1b[?1049l");
        assert_eq!(crate::mods::shared("probe.color"), Some(json!("#ad374f")));
        cx.simulate_resize(gpui::size(gpui::px(184.), height));
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert_eq!(term.update(cx, |t, _| t.program_background()), None);
        assert_eq!(crate::mods::shared("probe.color"), Some(json!(null)));

        let rows = term.update(cx, |t, _| t.dimensions().1);
        let mixed: String = (1..=rows)
            .map(|row| {
                let rgb = if row <= rows * 3 / 5 {
                    "173;55;79"
                } else {
                    "24;87;149"
                };
                format!("\x1b[{row};1H\x1b[48;2;{rgb}m\x1b[2K")
            })
            .collect();
        output(
            cx,
            format!("\x1b[?1049h\x1b]11;#234567\x07{mixed}").as_bytes(),
        );
        assert_eq!(crate::mods::shared("probe.color"), Some(json!(null)));
        output(cx, b"\x1b[49m\x1b[2J");
        assert_eq!(crate::mods::shared("probe.color"), Some(json!("#234567")));
        output(cx, mixed.as_bytes());
        assert_eq!(crate::mods::shared("probe.color"), Some(json!(null)));
        output(cx, b"\x1b]111\x07");
        output(
            cx,
            format!("\x1b[?1049h{}", fill(rows, "24;87;149")).as_bytes(),
        );
        assert_eq!(crate::mods::shared("probe.color"), Some(json!("#185795")));
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                let Kind::Block {
                    content:
                        Content::Context {
                            pane: Some(frame), ..
                        },
                } = &mut this.chrome.kind
                else {
                    panic!("expected a pane frame")
                };
                frame.header.as_mut().unwrap().program_background = false;
                this.sync(window, cx);
            })
        });
        draw(cx);
        assert_eq!(crate::mods::shared("probe.color"), Some(json!(null)));
    }

    /// Mods see window().active follow the focus, losing it too: a probe mod
    /// notes every value it renders with while the window is focused and
    /// blurred, and the poll that checks the focus runs in between.
    #[test]
    fn mods_see_the_window_lose_and_regain_focus() {
        in_own_process("focus_window");
    }

    #[gpui::test]
    fn focus_window(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("focus_window") {
            return;
        }
        let probe = r#"import { View, div } from "gpui-kit";
import { window, shared, setShared } from "herdr";

export default class Probe extends View {
  render() {
    const active = window().active;
    if (active !== this.last) {
      this.last = active;
      setShared("probe.seen", [...(shared("probe.seen") ?? []), active]);
    }
    return div();
  }
}
"#;
        let layout = json!({ "id": "root", "type": "row", "children": [
            { "id": "probe", "type": "block", "content": { "mod": "active-probe" } }
        ] });
        let (_view, cx) = open_window(cx, "active-probe", probe, layout);
        // What the probe saw last, after the focus poll (every 400 ms) had its turn.
        let seen = |cx: &mut gpui::VisualTestContext| {
            cx.executor()
                .advance_clock(std::time::Duration::from_secs(1));
            cx.run_until_parked();
            crate::mods::shared("probe.seen").and_then(|v| v.as_array()?.last().cloned())
        };
        for _ in 0..2 {
            cx.update(|window, _| window.activate_window());
            assert_eq!(
                seen(cx),
                Some(json!(true)),
                "focused: {:?}",
                crate::mods::shared("probe.seen")
            );
            cx.deactivate_window();
            assert_eq!(
                seen(cx),
                Some(json!(false)),
                "blurred: {:?}",
                crate::mods::shared("probe.seen")
            );
        }
    }

    /// Mods see window().visible follow the platform from a timer, which is
    /// all a hidden window runs: it draws no frame to publish it in.
    #[test]
    fn mods_see_the_window_hide_and_show_without_a_frame() {
        in_own_process("visible_window");
    }

    #[gpui::test]
    fn visible_window(cx: &mut gpui::TestAppContext) {
        use gpui::WindowVisibility::{Hidden, Visible};
        use serde_json::json;
        if !running_alone("visible_window") {
            return;
        }
        let probe = r#"import { View, div } from "gpui-kit";
import { window, setShared } from "herdr";

export default class Probe extends View {
  init(_props, cx) {
    cx.timer.every(100, () => setShared("probe.visible", window()?.visible ?? null));
  }
  render() {
    return div();
  }
}
"#;
        let layout = json!({ "id": "root", "type": "row", "children": [
            { "id": "probe", "type": "block", "content": { "mod": "visible-probe" } }
        ] });
        let (_view, cx) = open_window(cx, "visible-probe", probe, layout);
        let seen = |cx: &mut gpui::VisualTestContext| {
            cx.executor()
                .advance_clock(std::time::Duration::from_millis(300));
            cx.run_until_parked();
            crate::mods::shared("probe.visible")
        };
        assert_eq!(seen(cx), Some(json!(true)), "a shown window is visible");
        for _ in 0..2 {
            cx.simulate_visibility_change(Hidden);
            assert_eq!(seen(cx), Some(json!(false)), "hidden");
            cx.simulate_visibility_change(Visible);
            assert_eq!(seen(cx), Some(json!(true)), "shown again");
        }
    }

    #[test]
    fn focused_selection_follows_the_terminal_receiving_commands() {
        in_own_process("selection_view_focus");
    }

    #[gpui::test]
    fn selection_view_focus(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("selection_view_focus") {
            return;
        }
        let probe = r#"import { View, div } from "gpui-kit";
import { focused, setShared } from "herdr";
export default class Probe extends View {
  render() {
    const value = focused();
    const text = JSON.stringify(value);
    if (text !== this.last) {
      this.last = text;
      setShared("probe.focused", value);
    }
    return div();
  }
}
"#;
        let (view, cx) = open_window(
            cx,
            "selection-probe",
            probe,
            json!({
                "id": "root", "type": "row", "children": [
                    {"id": "main", "type": "block", "content": {"tab": "active"}},
                    {"id": "agent", "type": "block", "content": {"agent": "focused"}},
                    {"id": "probe", "type": "block", "content": {"mod": "selection-probe"}}
                ],
                "floating": [{"id": "float", "content": {"terminal": "t2"}}]
            }),
        );
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.model.add_space(
                    "s1",
                    "one",
                    "",
                    crate::model::Tab::new("a", "a", "pa", "t1"),
                );
                for address in ["t1", "t2", "t3"] {
                    this.live
                        .insert(address.into(), json!({"address": address}));
                }
                this.agent = Some("t3".into());
                this.sync(window, cx);
            })
        });
        cx.run_until_parked();
        for (slot, col) in [("pa", 1), ("float:float", 2), ("agent", 3)] {
            cx.update(|window, cx| {
                view.update(cx, |this, cx| {
                    this.terms[slot].focus.focus(window, cx);
                    let result = this.run_as(
                        "terminal.select",
                        json!({"at": {"row": 0, "col": col}}),
                        false,
                        window,
                        cx,
                    );
                    assert!(result.get("error").is_none(), "{result}");
                    assert_eq!(
                        this.focused_terminal(window, cx).unwrap().address,
                        this.terms[slot].address
                    );
                })
            });
            cx.run_until_parked();
            let focused = crate::mods::shared("probe.focused").unwrap();
            assert_eq!(
                focused["terminal"], "t1",
                "logical identity stays with the model pane"
            );
            assert_eq!(
                focused["selection"]["end"],
                json!({"row": 0, "col": col}),
                "{slot}: {focused}"
            );
        }
        // Moving the keyboard alone must publish the destination's existing selection.
        for (slot, col) in [("float:float", 2), ("pa", 1), ("agent", 3)] {
            cx.update(|window, cx| {
                view.update(cx, |this, cx| this.terms[slot].focus.focus(window, cx))
            });
            cx.run_until_parked();
            let focused = crate::mods::shared("probe.focused").unwrap();
            assert_eq!(
                focused["selection"]["end"],
                json!({"row": 0, "col": col}),
                "{slot}: {focused}"
            );
        }
    }

    #[test]
    fn terminal_rows_reads_the_current_view_without_reacting_to_output() {
        in_own_process("terminal_rows_host_bridge");
    }

    #[gpui::test]
    fn terminal_rows_host_bridge(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("terminal_rows_host_bridge") {
            return;
        }
        let probe = r#"import { View, div } from "gpui-kit";
import { nextCommand, setShared, terminalRows } from "herdr";

export default class Probe extends View {
  init(_, cx) {
    cx.spawn(async () => {
      for (;;) {
        const command = await nextCommand();
        if (command === "read") {
          setShared("probe.rows", terminalRows("t1", 0, 1));
        } else if (command === "validate") {
          const rejected = [[-1, 1], [0.5, 1], [0, -1], [0, 0.5]].map(([from, count]) => {
            try { terminalRows("t1", from, count); } catch (_) { return true; }
            return false;
          });
          setShared("probe.rejected", rejected);
        } else if (command === "remember") {
          this.before = this.renders;
        } else if (command === "compare") {
          setShared("probe.stable", this.before > 0 && this.renders === this.before);
        }
      }
    });
  }
  render() {
    this.renders = (this.renders ?? 0) + 1;
    terminalRows("t1", 0, 1);
    return div();
  }
}
"#;
        let (view, cx) = open_window(
            cx,
            "row-probe",
            probe,
            json!({
                "id": "root", "type": "row", "children": [
                    {"id": "main", "type": "block", "content": {"tab": "active"}},
                    {"id": "probe", "type": "block", "content": {"mod": "row-probe"}}
                ],
                "floating": [{"id": "float", "content": {"terminal": "t1"}}]
            }),
        );
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.model.add_space(
                    "s1",
                    "one",
                    "",
                    crate::model::Tab::new("a", "a", "pa", "t1"),
                );
                this.model
                    .add_tab("s1", crate::model::Tab::new("b", "b", "pb", "t2"));
                this.model.select_tab("a");
                for address in ["t1", "t2"] {
                    this.live
                        .insert(address.into(), json!({"address": address}));
                }
                this.sync(window, cx);
            })
        });
        cx.run_until_parked();
        let (pane, float) = view.update(cx, |this, _| {
            (
                this.terms["pa"].view.clone(),
                this.terms["float:float"].view.clone(),
            )
        });
        cx.update(|window, cx| {
            pane.update(cx, |term, cx| {
                term.ingest_test_output(format!("界{}", "\r\nhistory".repeat(60)).as_bytes(), cx);
                term.focus_handle().focus(window, cx);
            });
            float.update(cx, |term, cx| term.ingest_test_output(b"float", cx));
            view.update(cx, |this, cx| {
                this.scroll_terminal(&json!({"terminal": "t1", "to": "top"}), window, cx)
                    .unwrap()
            });
        });
        cx.run_until_parked();

        let command = |cx: &mut gpui::VisualTestContext, command| {
            assert!(crate::mods::send_command("row-probe", command));
            cx.run_until_parked();
        };
        let read = |cx: &mut gpui::VisualTestContext| {
            command(cx, "read");
            crate::mods::shared("probe.rows").unwrap()
        };
        let rows = read(cx);
        assert_eq!(
            rows["rows"][0]["cells"][0],
            json!({"text": "界", "wide": true})
        );
        assert_eq!(rows["rows"][0]["wrapped"], false);
        assert!(rows["total"].as_u64().unwrap() >= 61);
        command(cx, "validate");
        assert_eq!(
            crate::mods::shared("probe.rejected"),
            Some(json!([true, true, true, true]))
        );

        let from_bottom = pane.update(cx, |term, _| term.scroll_metrics().unwrap().from_bottom);
        command(cx, "remember");
        pane.update(cx, |term, cx| term.ingest_test_output(b"\r\nmore", cx));
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(40));
        cx.run_until_parked();
        assert!(
            pane.update(cx, |term, _| term.scroll_metrics().unwrap().from_bottom) > from_bottom
        );
        command(cx, "compare");
        assert_eq!(
            crate::mods::shared("probe.stable"),
            Some(json!(true)),
            "output repainted the terminal without refreshing a row reader"
        );

        cx.update(|window, cx| float.update(cx, |term, cx| term.focus_handle().focus(window, cx)));
        cx.run_until_parked();
        assert_eq!(
            read(cx)["rows"][0]["cells"][0]["text"],
            "f",
            "prefer the view with keyboard focus"
        );
        cx.update(|window, cx| view.update(cx, |this, cx| this.focus.focus(window, cx)));
        cx.run_until_parked();
        cx.update(|window, cx| {
            for term in [&pane, &float] {
                assert!(term.read(cx).on_screen_this_frame());
                assert!(!term.read(cx).owns_keyboard_focus(window, cx));
            }
        });
        assert_eq!(
            read(cx)["rows"][0]["cells"][0]["text"],
            "界",
            "prefer the owning pane when both views are equally visible"
        );
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.model.select_tab("b");
                this.sync(window, cx);
                this.terms["pb"].focus.focus(window, cx);
            })
        });
        cx.run_until_parked();
        assert_eq!(
            read(cx)["rows"][0]["cells"][0]["text"],
            "f",
            "prefer the visible view to the hidden owning pane"
        );

        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.chrome.floating.clear();
                this.sync(window, cx);
            })
        });
        cx.run_until_parked();
        assert_eq!(read(cx)["rows"][0]["cells"][0]["text"], "界");
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.model.remove_tab("a");
                this.sync(window, cx);
            })
        });
        cx.run_until_parked();
        assert_eq!(read(cx), serde_json::Value::Null);
        drop((pane, float)); // Detached views still exist when the mod receives null.
    }

    #[test]
    fn mods_set_the_window_title() {
        in_own_process("window_title");
    }

    #[gpui::test]
    fn window_title(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("window_title") {
            return;
        }
        let probe = r#"import { View, div } from "gpui-kit";
import { setWindowTitle, shared } from "herdr";

export default class Probe extends View {
  render() {
    const title = shared("probe.title");
    if (title !== undefined) setWindowTitle(title);
    return div();
  }
}
"#;
        let layout = json!({ "id": "root", "type": "row", "children": [
            { "id": "probe", "type": "block", "content": { "mod": "title-probe" } }
        ] });
        let (_view, cx) = open_window(cx, "title-probe", probe, layout);
        let title = |value, cx: &mut gpui::VisualTestContext| {
            crate::mods::set_shared("probe.title".into(), value);
            cx.run_until_parked();
            cx.window_title()
        };
        assert_eq!(title(json!("acorn"), cx).as_deref(), Some("acorn"));
        assert_eq!(title(json!(null), cx).as_deref(), Some("Herdr"));
    }

    include!("window/pane_size_tests.rs");

    #[test]
    fn see_through_switches_the_quick_terminals_glass_off_and_on() {
        in_own_process("see_through_switch");
    }

    #[gpui::test]
    fn see_through_switch(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("see_through_switch") {
            return;
        }
        let (view, cx) = open_window(
            cx,
            "unused",
            "",
            json!({ "id": "context", "type": "block", "content": { "tab": "active" } }),
        );
        view.update_in(cx, |this, window, cx| {
            assert!(this.see_through, "see-through from the start");
            for expected in [false, true] {
                let out = this.run_as("window.see_through", json!({}), false, window, cx);
                assert!(out.get("error").is_none(), "{out}");
                assert_eq!(this.see_through, expected);
            }
        });
    }

    /// What a `{"command":"tab.move","args":{"by":-1}}` key runs.
    #[test]
    fn tab_move_by_steps_the_active_tab() {
        in_own_process("tab_move_by");
    }

    #[gpui::test]
    fn tab_move_by(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("tab_move_by") {
            return;
        }
        let (view, cx) = open_window(
            cx,
            "unused",
            "",
            json!({
                "id": "context", "type": "block", "content": { "tab": "active" }
            }),
        );
        let order = |this: &super::AppWindow| {
            this.model
                .active_space()
                .unwrap()
                .tabs
                .iter()
                .map(|c| c.id.clone())
                .collect::<Vec<_>>()
        };
        view.update_in(cx, |this, window, cx| {
            this.model.add_space(
                "space",
                "test",
                "/",
                super::Tab::new("t1", "", "a", "term-a"),
            );
            this.model
                .add_tab_unselected("space", super::Tab::new("t2", "", "b", "term-b"));
            this.model
                .add_tab_unselected("space", super::Tab::new("t3", "", "c", "term-c"));
            this.documents.entry(String::new()).or_default().available = true;
            this.sync(window, cx);
            for (by, expected) in [
                (1, ["t2", "t1", "t3"]),
                (1, ["t2", "t3", "t1"]),
                (1, ["t1", "t2", "t3"]),
                (-1, ["t2", "t3", "t1"]),
            ] {
                let out = this.run_as("tab.move", json!({ "by": by }), false, window, cx);
                assert!(out.get("error").is_none(), "{out}");
                assert_eq!(order(this), expected, "by {by}");
                assert_eq!(this.model.active_tab().unwrap().id, "t1");
            }
            let out = this.run_as("tab.move", json!({ "index": 1 }), false, window, cx);
            assert!(out.get("error").is_none(), "{out}");
            assert_eq!(order(this), ["t1", "t2", "t3"]);
            for args in [json!({}), json!({ "index": 1, "by": 1 })] {
                let out = this.run_as("tab.move", args.clone(), false, window, cx);
                assert!(out.get("error").is_some(), "{args}: {out}");
                assert_eq!(order(this), ["t1", "t2", "t3"]);
            }
        });
    }

    #[test]
    fn conflicting_pane_style_suppresses_sheet_corners() {
        in_own_process("conflicting_tab_area");
    }

    #[gpui::test]
    fn conflicting_tab_area(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("conflicting_tab_area") {
            return;
        }
        let mut layout = json!({
            "id": "sheet",
            "type": "row",
            "titlebar": "none",
            "background": "#101010",
            "corners": {"radii": [11, 11, 11, 11], "outside": "#d8295f"},
            "children": [{
                "id": "tabs",
                "type": "block",
                "content": {
                    "tab": "active",
                    "pane": {
                        "lone": false,
                        "focus_lone": false,
                        "focus": {"width": 1, "color": "#00ff0080"}
                    }
                }
            }]
        });
        let (view, cx) = open_window(cx, "unused", "", layout.clone());
        let cover_painted = |cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
                window
                    .painted_quads()
                    .iter()
                    .any(|quad| quad.border_color == super::c("#d8295f"))
            })
        };
        assert!(!cover_painted(cx), "no space");

        view.update_in(cx, |this, window, cx| {
            this.model.add_space(
                "space",
                "test",
                "/",
                super::Tab::new("tab", "", "a", "term-a"),
            );
            this.sync(window, cx);
        });
        assert!(!cover_painted(cx), "one pane");

        view.update_in(cx, |this, window, cx| {
            let tab = this.model.tab_mut("tab").unwrap();
            tab.root.split(
                "a",
                super::Axis::Row,
                crate::model::pane("b", "term-b"),
                "row".into(),
            );
            tab.zoomed = Some("a".into());
            this.sync(window, cx);
        });
        assert!(!cover_painted(cx), "zoomed split");

        layout["children"][0]["content"]["pane"]["focus"]["color"] = json!("#00ff00");
        view.update_in(cx, |this, window, cx| {
            this.run("layout.set", json!({"layout": layout}), window, cx)
        });
        assert!(cover_painted(cx), "an opaque focus line allows the cover");
    }

    #[test]
    fn pane_corners_follow_the_tab_style() {
        in_own_process("pane_corners_across_tab_states");
    }

    #[gpui::test]
    fn pane_corners_across_tab_states(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("pane_corners_across_tab_states") {
            return;
        }

        let desk = "#101010";
        let outside = "#d8295f";
        let border = "#3a7bd5";
        let block = json!({
            "id": "tabs",
            "type": "block",
            "titlebar": "none",
            "background": desk,
            "content": {
                "tab": "active",
                "pane": {
                    "lone": false,
                    "focus_lone": false,
                    "border": { "width": 2, "color": border },
                    "corners": { "radii": [11, 11, 11, 11], "outside": desk }
                }
            }
        });
        let (view, cx) = open_window(cx, "unused", "", block.clone());
        let painted = |cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
                window.painted_quads()
            })
        };
        let covers = |cx: &mut gpui::VisualTestContext, color| {
            let mut masks = painted(cx)
                .iter()
                .filter(|quad| quad.border_color == super::c(color))
                .map(|quad| quad.content_mask.bounds)
                .collect::<Vec<_>>();
            masks.sort_by(|a, b| {
                a.origin
                    .y
                    .0
                    .total_cmp(&b.origin.y.0)
                    .then_with(|| a.origin.x.0.total_cmp(&b.origin.x.0))
            });
            masks
        };
        let corners_with_border_arcs = |cx: &mut gpui::VisualTestContext| {
            let quads = painted(cx);
            quads
                .iter()
                .filter(|cover| {
                    cover.border_color == super::c(desk)
                        && quads.iter().any(|line| {
                            line.border_color == super::c(border)
                                && line.corner_radii != Default::default()
                                && cover
                                    .content_mask
                                    .bounds
                                    .intersect(&line.content_mask.bounds)
                                    == line.content_mask.bounds
                        })
                })
                .count()
        };
        assert!(covers(cx, desk).is_empty(), "no tab");

        view.update_in(cx, |this, window, cx| {
            let one = super::Tab::new("one", "", "a", "term-a");
            let mut split = super::Tab::new("split", "", "b", "term-b");
            split.root.split(
                "b",
                super::Axis::Row,
                crate::model::pane("c", "term-c"),
                "row".into(),
            );
            let mut empty = super::Tab::new("empty", "", "unused", "unused");
            empty.root = super::Node::new("empty-row", super::Kind::Row { children: vec![] });
            empty.focused = None;
            this.model.add_space("space", "test", "/", one);
            this.model.add_tab_unselected("space", split);
            this.model.add_tab_unselected("space", empty);
            this.sync(window, cx);
        });
        let single = covers(cx, desk);
        assert!(!single.is_empty(), "the lone pane rounds without its frame");
        assert!(
            covers(cx, border).is_empty(),
            "the unframed pane has no border"
        );

        let mut framed = block.clone();
        framed["content"]["pane"]["lone"] = json!(true);
        for (layout, expected) in [(framed, 4), (block.clone(), 0)] {
            view.update_in(cx, |this, window, cx| {
                this.run("layout.set", json!({ "layout": layout }), window, cx);
            });
            assert_eq!(
                corners_with_border_arcs(cx),
                expected,
                "border arcs on the lone pane"
            );
        }

        let select = |cx: &mut gpui::VisualTestContext, id| {
            view.update_in(cx, |this, window, cx| {
                assert!(this.model.select_tab(id));
                this.sync(window, cx);
            });
        };
        select(cx, "split");
        assert_eq!(
            covers(cx, desk).len(),
            single.len() * 2,
            "both split panes round"
        );
        assert_eq!(
            corners_with_border_arcs(cx),
            8,
            "both pane borders follow all four corners"
        );
        view.update_in(cx, |this, window, cx| {
            this.model.tab_mut("split").unwrap().zoomed = Some("b".into());
            this.sync(window, cx);
        });
        assert_eq!(
            covers(cx, desk),
            single,
            "the zoomed pane occupies the same corners"
        );
        assert_eq!(
            corners_with_border_arcs(cx),
            4,
            "the zoomed pane keeps its border arcs"
        );
        select(cx, "one");
        assert_eq!(
            covers(cx, desk),
            single,
            "returning to the lone pane keeps its shape"
        );
        select(cx, "empty");
        assert!(covers(cx, desk).is_empty(), "an empty tab has no pane cut");

        view.update_in(cx, |this, window, cx| {
            let tab = this.model.tab_mut("split").unwrap();
            tab.root.find_mut("c").unwrap().background =
                Some(super::Paint::Color("#222222".into()));
            this.sync(window, cx);
        });
        select(cx, "split");
        assert!(
            covers(cx, desk).is_empty(),
            "zoom cannot hide a conflicting backdrop"
        );

        select(cx, "one");
        let layout = json!({
            "id": "outer",
            "type": "row",
            "titlebar": "none",
            "corners": { "radii": [11, 11, 11, 11], "outside": outside },
            "children": [block]
        });
        view.update_in(cx, |this, window, cx| {
            this.run("layout.set", json!({ "layout": layout }), window, cx);
        });
        assert!(
            !covers(cx, outside).is_empty(),
            "the container cover is painted"
        );
        assert!(
            covers(cx, desk).is_empty(),
            "the pane does not add a second cover"
        );
    }

    #[test]
    fn directional_navigation_moves_zoom_and_keyboard_focus() {
        in_own_process("zoomed_navigation");
    }

    #[gpui::test]
    fn zoomed_navigation(cx: &mut gpui::TestAppContext) {
        use crate::model::pane;
        use serde_json::json;
        if !running_alone("zoomed_navigation") {
            return;
        }
        let (view, cx) = open_window(
            cx,
            "unused",
            "",
            json!({
                "id": "context", "type": "block", "content": { "tab": "active" }
            }),
        );
        let mut tab = super::Tab::new("tab", "", "a", "term-a");
        tab.root
            .split("a", super::Axis::Row, pane("b", "term-b"), "row".into());
        tab.root.split(
            "b",
            super::Axis::Column,
            pane("c", "term-c"),
            "column".into(),
        );
        tab.focus("c");
        tab.zoomed = Some("c".into());
        view.update_in(cx, |this, window, cx| {
            this.model.add_space("space", "test", "/", tab);
            this.sync(window, cx);
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        view.update(cx, |this, _| {
            assert!(
                !this.bounds.borrow().contains_key("a"),
                "start without cached split bounds"
            );
            assert!(!this.bounds.borrow().contains_key("b"));
        });
        for (direction, expected) in [
            ("up", "b"),
            ("down", "c"),
            ("left", "a"),
            ("right", "c"),
            ("right", "c"),
        ] {
            view.update_in(cx, |this, window, cx| {
                this.run("pane.go", json!({"direction": direction}), window, cx)
            });
            cx.update(|window, cx| window.draw(cx).clear(cx));
            view.update_in(cx, |this, window, _| {
                let tab = this.model.active_tab().unwrap();
                assert_eq!(tab.zoomed.as_deref(), Some(expected), "{direction}");
                assert_eq!(tab.focused.as_deref(), Some(expected));
                assert_eq!(tab.shown().id, expected);
                assert!(this.terms[expected].focus.is_focused(window));
            });
        }
        let (left, right) = if cfg!(target_os = "macos") {
            ("cmd-alt-left", "cmd-alt-right")
        } else {
            ("alt-h", "alt-l")
        };
        cx.simulate_keystrokes(left);
        cx.update(|window, cx| window.draw(cx).clear(cx));
        view.update_in(cx, |this, window, cx| {
            assert_eq!(
                this.model.active_tab().unwrap().zoomed.as_deref(),
                Some("a")
            );
            assert!(this.terms["a"].focus.is_focused(window));
            this.run("pane.zoom", json!({}), window, cx);
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.simulate_keystrokes(right);
        cx.update(|window, cx| window.draw(cx).clear(cx));
        view.update_in(cx, |this, window, _| {
            let tab = this.model.active_tab().unwrap();
            assert_eq!(tab.zoomed, None);
            assert_eq!(tab.focused.as_deref(), Some("c"));
            assert!(this.terms["c"].focus.is_focused(window));
        });
    }

    include!("window/drag_tests.rs");

    /// The whole path, in a real window: a layout names the toast mod, a
    /// notification opens it with its props, and it can close itself (as one
    /// that hands notifications to the system does). Unknown: the shipped toast.
    #[test]
    fn a_layout_s_toast_mod_gets_every_notification() {
        in_own_process("toast_window");
    }

    #[gpui::test]
    fn toast_window(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("toast_window") {
            return;
        }
        let forward = r#"import { View, div } from "gpui-kit";
import { props, closeOverlay, shared, setShared } from "herdr";

export default class SystemToast extends View {
  render() {
    const p = props();
    // A real one would exec("notify-send", [p.title, p.body]) here.
    setShared("toast-test.seen", [...(shared("toast-test.seen") ?? []), `${p.title}: ${p.body}`]);
    closeOverlay(p.overlay);
    return div();
  }
}
"#;
        let layout =
            json!({ "id": "root", "type": "row", "toast": "system-toast", "children": [] });
        let (view, cx) = open_window(cx, "system-toast", forward, layout);
        let notify = |cx: &mut gpui::VisualTestContext| {
            view.update_in(cx, |this, window, cx| {
                this.sync_folders(window, cx);
                let note = json!({ "kind": "toast", "notification": { "title": "Build finished", "body": "All green", "level": "success" } });
                let id = crate::mods::new_overlay_id();
                this.open_overlay(id.clone(), note, window, cx);
                (id.clone(), this.copies[&format!("overlay:{id}")].inst.name.clone())
            })
        };
        // Herdr's own notes ("Your edits are in …") may show up too.
        let shown = |id: &str, cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked();
            view.update(cx, |this, _| this.overlays.iter().any(|o| o.id == id))
        };

        let (id, name) = notify(cx);
        assert_eq!(name, "system-toast");
        assert!(!shown(&id, cx), "the layout's mod closed the notification");
        let seen = crate::mods::shared("toast-test.seen").unwrap_or_default();
        assert!(
            seen.as_array()
                .unwrap()
                .contains(&json!("Build finished: All green")),
            "the mod got the notification's props: {seen}"
        );

        view.update(cx, |this, _| this.chrome.toast = Some("no-such-mod".into()));
        let (id, name) = notify(cx);
        assert_eq!(name, "toast");
        assert!(
            shown(&id, cx),
            "an unknown mod falls back to the shipped toast, which stays"
        );
    }

    #[test]
    fn overlapping_toasts_and_dialogs_route_input_in_opening_order() {
        in_own_process("toast_dialog_order");
    }

    #[gpui::test]
    fn toast_dialog_order(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("toast_dialog_order") {
            return;
        }
        let fixture = r#"import { View, div } from "gpui-kit";
import { closeOverlay, props } from "herdr";
export default class Fixture extends View {
  render() {
    return div().id("fixture").size_full().on_click(() => closeOverlay(props().overlay));
  }
}
"#;
        let layout =
            json!({ "id": "root", "type": "row", "toast": "layer-fixture", "children": [] });
        let (view, cx) = open_window(cx, "layer-fixture", fixture, layout);
        let position = cx.update(|window, _| {
            let viewport = window.viewport_size();
            gpui::point(
                viewport.width - gpui::px(100.0),
                viewport.height - gpui::px(64.0),
            )
        });

        let dialog =
            json!({ "kind": "dialog", "mod": "layer-fixture", "width": 150, "height": 100 });
        for (order, expected) in [
            (["toast", "dialog"], "toast"),
            (["dialog", "toast"], "dialog"),
        ] {
            view.update_in(cx, |this, window, cx| {
                for kind in order {
                    let spec = match kind {
                        "toast" => json!({ "kind": "toast", "notification": { "title": "Saved" } }),
                        _ => dialog.clone(),
                    };
                    this.open_overlay(kind.into(), spec, window, cx);
                }
            });
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.simulate_next_frame(cx);
                window.draw(cx).clear(cx);
            });
            cx.simulate_mouse_move(position, None, gpui::Modifiers::default());
            cx.simulate_click(position, gpui::Modifiers::default());
            cx.run_until_parked();
            view.update_in(cx, |this, window, cx| {
                let left: Vec<_> = this
                    .overlays
                    .iter()
                    .filter(|o| order.contains(&o.id.as_str()))
                    .map(|o| o.id.as_str())
                    .collect();
                assert_eq!(left, [expected], "the click goes to the later overlay");
                this.close_overlay(expected, window, cx);
            });
        }

        view.update_in(cx, |this, window, cx| {
            this.open_overlay("dialog".into(), dialog, window, cx);
            let note =
                json!({ "kind": "toast", "height": 94, "notification": { "title": "Saved" } });
            for index in 0..16 {
                this.open_overlay(format!("toast-{index}"), note.clone(), window, cx);
            }
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.simulate_event(gpui::ScrollWheelEvent {
            position,
            delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.0), gpui::px(-120.0))),
            ..Default::default()
        });
        let scroll_y = view.update(cx, |this, _| this.toast_scroll.offset().y);
        assert_eq!(
            scroll_y,
            gpui::px(-120.0),
            "the visible card scrolls the stack over the dialog"
        );
    }

    #[test]
    fn link_runtimes_and_the_live_view_share_one_store() {
        in_own_process("link_calls_share_view_storage");
    }

    #[gpui::test]
    fn link_calls_share_view_storage(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        use std::{cell::RefCell, rc::Rc, time::Duration};

        if !running_alone("link_calls_share_view_storage") {
            return;
        }
        let (view, cx) = open_window(
            cx,
            "viewer",
            r#"
            import { View, div } from "gpui-kit";
            export default class Viewer extends View {
                init(_, cx) {
                    localStorage.setItem("view", "ready");
                    cx.spawn(async (cx) => {
                        await cx.sleep(300);
                        const values = [localStorage.getItem("fast"), localStorage.getItem("slow")];
                        localStorage.setItem("view", values.join(" "));
                        await localStorage.flush();
                    });
                }
                render() { return div(); }
            }
        "#,
            json!({ "id": "mod", "type": "block", "content": { "mod": "viewer" } }),
        );
        let home = crate::mods::app_dir();
        let folder = home.join("mods/viewer").canonicalize().unwrap();
        #[cfg(windows)]
        assert!(folder.to_string_lossy().starts_with(r"\\?\"));
        std::fs::write(folder.join("link.js"), r#"
            let calls = 0;
            export async function handleLink({ key, delay, link }) {
                if (++calls !== 1) throw new Error("reused a handler runtime");
                if (link === "hang") await __sleep(60000);
                if (localStorage.getItem("view") !== "ready") throw new Error("missing live view storage");
                if (delay) await __sleep(delay);
                localStorage.setItem(key, key);
                await localStorage.flush();
                return "handled";
            }
        "#).unwrap();

        let completed = Rc::new(RefCell::new(Vec::new()));
        let start = |key, delay, cx: &mut gpui::VisualTestContext| {
            let call = view.update_in(cx, |_, window, cx| {
                crate::mods::handle_link(
                    "viewer",
                    &folder,
                    &json!({ "key": key, "delay": delay }),
                    window,
                    cx,
                )
            });
            let completed = completed.clone();
            cx.spawn(move |_| async move {
                assert_eq!(call.await.unwrap(), "handled");
                completed.borrow_mut().push(key);
            })
            .detach();
            cx.run_until_parked();
        };
        start("slow", 100, cx);
        assert!(completed.borrow().is_empty());
        start("fast", 0, cx);
        assert_eq!(*completed.borrow(), ["fast"]);

        cx.executor().advance_clock(Duration::from_millis(100));
        cx.run_until_parked();
        assert_eq!(*completed.borrow(), ["fast", "slow"]);
        cx.executor().advance_clock(Duration::from_millis(200));
        cx.run_until_parked();
        let store: serde_json::Value =
            serde_json::from_slice(&std::fs::read(home.join("data/viewer/store.json")).unwrap())
                .unwrap();
        assert_eq!(
            store,
            json!({ "view": "fast slow", "fast": "fast", "slow": "slow" })
        );

        view.update_in(cx, |this, window, cx| {
            let click = crate::links::Click {
                handlers: vec![("viewer".into(), json!("hang"))],
                native: None,
            };
            this.handle_link("mod", "t1", &click, window, cx);
        });
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_secs(29));
        cx.run_until_parked();
        view.update(cx, |this, _| {
            assert_eq!(this.link_tasks.len(), 1, "{:?}", this.link_errors);
        });
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        view.update(cx, |this, _| {
            assert!(this.link_tasks.is_empty());
            assert!(this.link_errors["viewer"].contains("did not answer within 30 seconds"));
        });
    }

    #[test]
    fn link_enrollment_retries_after_an_external_layout_edit() {
        in_own_process("link_enrollment_loses_to_external_edit");
    }

    #[gpui::test]
    fn link_enrollment_loses_to_external_edit(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("link_enrollment_loses_to_external_edit") {
            return;
        }
        let layout = json!({ "id": "root", "type": "row", "children": [] });
        let (view, cx) = open_window(cx, "example", "", layout.clone());
        let home = crate::mods::app_dir();
        let path = home.join("layouts/test.json");
        let folder = home.join("mods/example");
        std::fs::write(folder.join("link.js"), "export function handleLink() {}").unwrap();
        std::fs::write(
            folder.join("mod.json"),
            r#"{"place":"none","link_handlers":[{"kind":"file","pattern":"\\.png$"}]}"#,
        )
        .unwrap();
        let mut external = layout;
        external["gap"] = json!(8);
        std::fs::write(&path, external.to_string()).unwrap();

        view.update_in(cx, |this, window, cx| {
            this.sync_folders(window, cx);
            assert!(this.chrome.link_handlers.is_empty());
            assert!(!this.seen.contains("links:example"));
        });
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            external.to_string()
        );
        let seen = home.join("seen.json");
        assert!(
            !std::fs::read_to_string(&seen)
                .unwrap_or_default()
                .contains("links:example")
        );

        // The same loaded layout would save now, but an ordinary sync must not retry.
        let original = json!({ "id": "root", "type": "row", "children": [] });
        std::fs::write(&path, original.to_string()).unwrap();
        view.update_in(cx, |this, window, cx| this.sync(window, cx));
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            original.to_string()
        );

        // Installing a different handler gets a first attempt without retrying the first.
        let new_handler = home.join("mods/new-link");
        std::fs::create_dir(&new_handler).unwrap();
        std::fs::copy(folder.join("link.js"), new_handler.join("link.js")).unwrap();
        std::fs::copy(folder.join("mod.json"), new_handler.join("mod.json")).unwrap();
        view.update_in(cx, |this, window, cx| {
            this.sync_folders(window, cx);
            this.sync(window, cx);
            assert!(this.seen.contains("links:new-link"));
            assert!(!this.seen.contains("links:example"));
        });
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["link_handlers"], json!(["new-link"]));

        std::fs::write(&path, external.to_string()).unwrap();
        view.update_in(cx, |this, window, cx| this.check_layout_file(window, cx));
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["gap"], 8);
        assert_eq!(saved["link_handlers"], json!(["example"]));
        assert!(
            std::fs::read_to_string(&seen)
                .unwrap()
                .contains("links:example")
        );

        // Even with an unwritable seen marker, a removal must stick in this session.
        std::fs::remove_file(&seen).unwrap();
        std::fs::create_dir(&seen).unwrap();
        let other = home.join("mods/other");
        std::fs::create_dir(&other).unwrap();
        std::fs::copy(folder.join("link.js"), other.join("link.js")).unwrap();
        std::fs::copy(folder.join("mod.json"), other.join("mod.json")).unwrap();
        view.update_in(cx, |this, window, cx| {
            this.sync_folders(window, cx);
            assert!(this.seen.contains("links:other"));
        });
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["link_handlers"], json!(["example", "other"]));
        std::fs::write(&path, external.to_string()).unwrap();
        view.update_in(cx, |this, window, cx| this.check_layout_file(window, cx));
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            external.to_string()
        );
    }

    #[test]
    fn new_link_rules_enroll_after_the_layout_is_repaired() {
        in_own_process("link_enrollment_waits_for_layout_repair");
    }

    #[gpui::test]
    fn link_enrollment_waits_for_layout_repair(cx: &mut gpui::TestAppContext) {
        if !running_alone("link_enrollment_waits_for_layout_repair") {
            return;
        }
        let layout = serde_json::json!({ "id": "root", "type": "row", "children": [] });
        let (view, cx) = open_window(cx, "existing", "", layout.clone());
        let home = crate::mods::app_dir();
        let path = home.join("layouts/test.json");
        std::fs::write(&path, "{").unwrap();
        let folder = home.join("mods/existing");
        std::fs::write(
            folder.join("link.js"),
            r#"export function handleLink() { return "handled"; }"#,
        )
        .unwrap();
        std::fs::write(folder.join("mod.json"), r#"{"place":"none","link_handlers":[{"kind":"url","pattern":"^https://example.com/"}]}"#).unwrap();

        view.update_in(cx, |this, window, cx| {
            this.check_layout_file(window, cx);
            this.sync_folders(window, cx);
            assert!(this.chrome.link_handlers.is_empty());
            assert!(!this.seen.contains("links:existing"));
        });

        std::fs::write(&path, layout.to_string()).unwrap();
        view.update_in(cx, |this, window, cx| {
            this.check_layout_file(window, cx);
            this.sync_folders(window, cx);
        });
        let saved: super::Node =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        assert_eq!(saved.link_handlers, ["existing"]);
    }

    #[test]
    fn mods_and_layouts_named_with_any_characters_render() {
        in_own_process("odd_names_render");
    }

    #[gpui::test]
    fn odd_names_render(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("odd_names_render") {
            return;
        }
        let name = "zz-probe.off";
        let probe = r#"import { View, div } from "gpui-kit";
export default class Probe extends View { render() { return div().child("probe"); } }
"#;
        let layout = json!({
            "id": "root", "type": "row",
            "children": [{"id": "block", "type": "block", "content": {"mod": name}}],
            "floating": [{"id": "float", "content": {"mod": name}}]
        });
        let (view, cx) = open_window(cx, name, probe, layout.clone());
        view.update_in(cx, |this, window, cx| {
            this.run("mod.open", json!({ "name": name }), window, cx)
        });
        cx.run_until_parked();
        std::fs::write(
            crate::mods::app_dir().join("layouts/my.copy.json"),
            layout.to_string(),
        )
        .unwrap();
        view.update_in(cx, |this, window, cx| {
            this.load_layout("my.copy");
            this.sync(window, cx);
        });
        cx.run_until_parked();
        view.update(cx, |this, _| {
            assert_eq!(this.layout_name, "my.copy");
            let mounted: Vec<&str> = this
                .copies
                .iter()
                .filter(|(_, c)| c.inst.name == name && c.root.is_some())
                .map(|(slot, _)| slot.as_str())
                .collect();
            assert_eq!(mounted.len(), 3, "block, float and popup: {mounted:?}");
        });
        for (section, kind, value) in [
            ("mod:zz-probe.off", "mod", name),
            ("layout:my.copy", "layout", "my.copy"),
        ] {
            let bindings = crate::keys::parse(
                &json!({ (section): { "f6": "app.help" }, "global": { "f7": "app.help" } })
                    .to_string(),
            )
            .unwrap();
            assert_eq!(bindings.len(), 2);
            let predicate = gpui::KeyBindingContextPredicate::Equal(kind.into(), value.into());
            assert!(
                bindings
                    .iter()
                    .any(|binding| binding.predicate().as_deref() == Some(&predicate))
            );
        }
    }

    #[test]
    fn docking_keeps_the_layouts_notification_and_menu_mods() {
        in_own_process("dock_root_choices");
    }

    #[gpui::test]
    fn dock_root_choices(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("dock_root_choices") {
            return;
        }
        let layout = json!({
            "id": "root", "type": "row", "toast": "chosen", "terminal_menu": "chosen", "children": []
        });
        let (view, cx) = open_window(cx, "chosen", "", layout);
        let check_handlers = |cx: &mut gpui::VisualTestContext| {
            view.update_in(cx, |this, window, cx| {
                let id = crate::mods::new_overlay_id();
                this.open_overlay(id.clone(), json!({
                    "kind": "toast", "notification": { "title": "After docking", "body": "Still chosen" }
                }), window, cx);
                assert_eq!(this.copies[&format!("overlay:{id}")].inst.name, "chosen");
                this.close_overlay(&id, window, cx);
                this.open_menu("tab", json!({}), None, window, cx);
                let id = this.overlays.last().unwrap().id.clone();
                assert_eq!(this.copies[&format!("overlay:{id}")].inst.name, "chosen");
                this.close_overlay(&id, window, cx);
            });
        };
        check_handlers(cx);
        let folder = crate::mods::app_dir().join("mods/new-top");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("mod.json"), r#"{"place":"top"}"#).unwrap();
        std::fs::write(folder.join("main.js"), "").unwrap();
        view.update_in(cx, |this, window, cx| {
            this.sync_folders(window, cx);
            assert_eq!(this.chrome.axis(), Some(crate::layout::Axis::Column));
            assert!(this.chrome.walk().iter().any(|n| matches!(
                n.content(), Some(crate::layout::Content::Mod { name, .. }) if name == "new-top"
            )));
            this.save();
        });
        check_handlers(cx);
        view.update_in(cx, |this, window, cx| {
            this.load_layout("test");
            this.sync(window, cx);
        });
        check_handlers(cx);
    }

    #[test]
    fn toast_is_a_root_layout_choice_that_roundtrips() {
        let mut root = super::default_layout("main");
        assert_eq!(root.toast, None);
        assert!(serde_json::to_value(&root).unwrap().get("toast").is_none());
        root.toast = Some("system-toast".into());
        let restored: super::Node =
            serde_json::from_value(serde_json::to_value(&root).unwrap()).unwrap();
        assert_eq!(restored.toast.as_deref(), Some("system-toast"));
    }

    #[test]
    fn terminal_menu_preserves_clicked_target_and_uses_mod_dimensions() {
        use serde_json::json;
        let target = json!({ "pane": "p2", "terminal": "t8" });
        let stock = super::terminal_menu_spec("menu", &json!({}), "pane", target.clone());
        assert_eq!(stock["width"], 220.0);
        assert_eq!(stock["height"], 260.0);
        let custom = super::terminal_menu_spec(
            "personal-menu",
            &json!({"kind": "dialog", "width": 310, "height": 120}),
            "pane",
            target.clone(),
        );
        assert_eq!(custom["mod"], "personal-menu");
        assert_eq!(custom["kind"], "popup");
        assert_eq!(custom["width"], 310.0);
        assert_eq!(custom["height"], 120.0);
        assert_eq!(custom["props"], json!({"tab": "pane", "target": target}));
        let partial =
            super::terminal_menu_spec("personal-menu", &json!({"width": 0.4}), "pane", json!({}));
        assert_eq!(partial["width"], 0.4);
        assert_eq!(partial["height"], 260.0);
    }

    #[test]
    fn composition_focus_only_uses_visible_terminal_blocks() {
        let chrome: super::Node = serde_json::from_value(serde_json::json!({
            "id": "composition", "type": "row", "children": [
                { "id": "left", "type": "block", "content": {"terminal": "t1"} },
                { "id": "right", "type": "block", "content": {"terminal": "other/t2"} },
                { "id": "hidden", "type": "block", "hidden": true, "content": {"terminal": "t3"} },
                { "id": "tabs", "type": "block", "content": {"tab": "active"} }
            ]
        }))
        .unwrap();
        assert_eq!(
            super::terminal_block(&chrome, Some("left")).and_then(|n| n.terminal()),
            Some("t1")
        );
        assert_eq!(
            super::terminal_block(&chrome, Some("right")).and_then(|n| n.terminal()),
            Some("other/t2")
        );
        for id in [
            None,
            Some("hidden"),
            Some("tabs"),
            Some("source-pane"),
            Some("overlay:term"),
        ] {
            assert!(super::terminal_block(&chrome, id).is_none());
        }
    }

    #[test]
    fn pane_swap_refuses_a_direction_that_is_not_a_string() {
        use serde_json::json;
        for direction in [
            json!(false),
            json!(1),
            json!(["left"]),
            json!({"to": "left"}),
        ] {
            for args in [
                json!({"direction": direction}),
                json!({"direction": direction, "target": "p2"}),
            ] {
                assert_eq!(
                    super::swap_by(&args),
                    Err("pane.swap direction must be a string (or null to omit it)".into()),
                    "{args}"
                );
            }
        }
        assert_eq!(
            super::swap_by(&json!({"direction": null, "target": "p2"})),
            Ok(super::SwapBy::Target("p2"))
        );
    }

    fn swap_model() -> super::Model {
        use crate::layout::Axis;
        let mut m = super::Model::default();
        m.add_space("s1", "api", "/src", super::Tab::new("c1", "", "x1", "t1"));
        m.split("x1", Axis::Row, "x2", "t2");
        m.add_tab("s1", super::Tab::new("c2", "", "x3", "t3"));
        m.select_tab("c1");
        m.focus_pane("x1");
        m
    }

    fn swap_state(m: &super::Model) -> (Vec<String>, Vec<String>, Option<String>) {
        let order = |tab: &str| {
            m.tab(tab)
                .unwrap()
                .root
                .panes()
                .iter()
                .map(|n| n.id.clone())
                .collect()
        };
        (order("c1"), order("c2"), m.focused_pane())
    }

    #[test]
    fn an_explicit_pane_swaps_with_its_neighbor_in_the_shown_tab() {
        let mut m = swap_model();
        assert_eq!(
            super::swap_with_neighbor(&mut m, "x2", true, Some("x1".into())),
            Ok(())
        );
        assert_eq!(
            swap_state(&m),
            (
                vec!["x2".into(), "x1".into()],
                vec!["x3".into()],
                Some("x1".into())
            )
        );
        assert_eq!(super::swap_with_neighbor(&mut m, "x2", true, None), Ok(()));
        assert_eq!(swap_state(&m).0, ["x2", "x1"]);
    }

    #[test]
    fn an_explicit_pane_swap_by_direction_refuses_panes_it_cannot_place() {
        let mut m = swap_model();
        let container = m.tab("c1").unwrap().root.id.clone();
        let before = swap_state(&m);
        let cases = [
            ("nope".to_owned(), "no pane \"nope\"".to_owned()),
            (container.clone(), format!("no pane {container:?}")),
            (
                "x3".to_owned(),
                "pane.swap direction needs a pane in the shown tab, not \"x3\"".to_owned(),
            ),
        ];
        for (pane, error) in cases {
            assert_eq!(
                super::swap_with_neighbor(&mut m, &pane, true, Some("x1".into())),
                Err(error),
                "{pane}"
            );
            assert_eq!(swap_state(&m), before, "{pane}");
        }
    }

    #[test]
    fn pane_swap_takes_exactly_one_of_direction_or_target() {
        use super::SwapBy;
        use serde_json::json;
        for dir in ["left", "right", "up", "down"] {
            assert_eq!(
                super::swap_by(&json!({"direction": dir})),
                Ok(SwapBy::Direction(dir))
            );
        }
        assert_eq!(
            super::swap_by(&json!({"target": "p2", "pane": "p1"})),
            Ok(SwapBy::Target("p2"))
        );
        assert_eq!(
            super::swap_by(&json!({"direction": "left", "target": "p2"})),
            Err("pane.swap takes direction or target, not both".into())
        );
        for neither in [
            json!({}),
            json!(null),
            json!({"pane": "p1"}),
            json!({"direction": null, "target": null}),
        ] {
            assert_eq!(
                super::swap_by(&neither),
                Err("pane.swap needs direction or target".into()),
                "{neither}"
            );
        }
        assert_eq!(
            super::swap_by(&json!({"direction": "sideways"})),
            Err("pane.swap direction is left, right, up or down, not \"sideways\"".into())
        );
    }

    #[test]
    fn composition_commands_never_default_to_a_source_pane() {
        use serde_json::json;
        for name in [
            "pane.split",
            "pane.close",
            "pane.zoom",
            "pane.go",
            "pane.swap",
            "terminal.show",
        ] {
            assert!(super::needs_model_pane(name, &json!({})), "{name}");
            assert!(
                super::needs_model_pane(name, &json!({"pane": null})),
                "{name}"
            );
        }
        for name in [
            "pane.split",
            "pane.close",
            "pane.zoom",
            "pane.swap",
            "terminal.show",
        ] {
            assert!(
                !super::needs_model_pane(name, &json!({"pane": "explicit-pane"})),
                "{name}"
            );
        }
        assert!(super::needs_model_pane(
            "pane.go",
            &json!({"pane": "explicit-pane"})
        ));
        for name in ["terminal.open", "terminal.keep"] {
            for place in ["right", "down"] {
                assert!(
                    super::needs_model_pane(name, &json!({"place": place})),
                    "{name} {place}"
                );
            }
            assert!(!super::needs_model_pane(name, &json!({})), "{name}");
            assert!(
                !super::needs_model_pane(name, &json!({"place": "tab"})),
                "{name}"
            );
        }
        for name in [
            "pane.focus",
            "terminal.copy",
            "terminal.paste",
            "terminal.paste_image",
            "terminal.right_click",
        ] {
            assert!(!super::needs_model_pane(name, &json!({})), "{name}");
        }
    }

    #[test]
    fn a_folder_is_asked_again_only_when_its_answer_could_have_changed() {
        use super::{FOLDER_FALLBACK, FolderCheck, recheck};
        use std::time::{Duration, Instant};
        let checked = |busy, repo, ago: Duration| FolderCheck {
            at: Instant::now() - ago,
            cwd: "/src".into(),
            busy,
            repo,
        };
        let (now, later) = (Duration::ZERO, FOLDER_FALLBACK + Duration::from_secs(1));
        assert!(recheck(None, "/src", false, false), "never asked");
        assert!(
            !recheck(Some(&checked(false, true, now)), "/src", false, true),
            "nothing happened"
        );
        assert!(
            recheck(Some(&checked(false, true, now)), "/elsewhere", false, false),
            "it moved"
        );
        assert!(
            recheck(Some(&checked(true, true, now)), "/src", false, false),
            "a command or turn ended"
        );
        assert!(
            !recheck(Some(&checked(false, true, now)), "/src", true, true),
            "one started"
        );
        assert!(
            recheck(Some(&checked(false, true, later)), "/src", false, true),
            "a repo, a minute on, in front"
        );
        assert!(
            !recheck(Some(&checked(false, true, later)), "/src", false, false),
            "not while the window is behind"
        );
        assert!(
            !recheck(Some(&checked(false, false, later)), "/src", false, true),
            "not a repo: never on a timer"
        );
    }

    #[test]
    fn busy_is_an_agent_working_or_a_program_in_front_of_the_shell() {
        let rec = |status: &str, shell: bool, agent: bool| serde_json::json!({ "status": status, "program": { "shell": shell, "agent": agent } });
        assert!(super::busy(&rec("working", false, true)), "an agent's turn");
        assert!(
            !super::busy(&rec("done", false, true)),
            "an agent started from a shell, its turn over"
        );
        assert!(
            super::busy(&rec("", false, false)),
            "vim in front of the shell"
        );
        assert!(!super::busy(&rec("", true, false)), "the shell's prompt");
    }

    #[test]
    fn shipped_layouts_parse_and_show_what_they_promise() {
        let main = super::default_layout("main");
        assert!(main.find("main").is_some() && main.find("sidebar").is_some());
        assert!(
            main.walk()
                .iter()
                .any(|n| matches!(n.content(), Some(super::Content::Context { .. })))
        );
        let terminals = super::default_layout("terminals");
        assert!(terminals.find("tabs").is_some());
        assert!(matches!(
            terminals.find("main").and_then(|n| n.content()),
            Some(super::Content::Context { .. })
        ));
        let mut dropdown: serde_json::Value =
            serde_json::from_str(super::shipped_layout("dropdown")).unwrap();
        assert_eq!(dropdown["dropdown"], true);
        dropdown.as_object_mut().unwrap().remove("dropdown");
        assert_eq!(
            dropdown,
            serde_json::from_str::<serde_json::Value>(super::shipped_layout("main")).unwrap(),
            "the drop-down is Herdr's own layout, dropped down"
        );
        assert!(
            super::shipped_layouts()
                .iter()
                .all(|n| (*n == "dropdown") == super::default_layout(n).dropdown),
            "only the drop-down layout drops down"
        );
    }

    #[test]
    fn automatic_adoption_matches_across_screens_and_machine_names() {
        use crate::{mirror::Document, model::Model};
        for tab in [None, Some("tab")] {
            let mut local = Model::default();
            let mut remote = Model::default();
            super::adopt_layout(&mut local, "t1", "space", tab, || "/work".into());
            super::adopt_layout(
                &mut remote,
                "server/t1",
                "server/space",
                tab.map(|_| "server/tab"),
                || "/work".into(),
            );
            super::adopt_layout(&mut local, "t2", "space", tab, || "/work".into());
            super::adopt_layout(
                &mut remote,
                "server/t2",
                "server/space",
                tab.map(|_| "server/tab"),
                || "/work".into(),
            );
            let expected = Document::capture(&local, None);
            assert_eq!(expected, Document::capture(&remote, Some("server")));
            super::adopt_layout(&mut local, "t2", "space", tab, || "/work".into());
            assert_eq!(expected, Document::capture(&local, None));
        }
    }

    #[test]
    fn adoption_preserves_private_tab_choices_and_shared_container_ids() {
        use crate::{
            layout::{Axis, Node},
            mirror::Document,
            model::{self, Model, Tab},
        };
        let mut models = [Model::default(), Model::default()];
        for model in &mut models {
            let mut tab = Tab::new("tab", "", "p1", "t1");
            tab.root = Node::container("tab", Axis::Column, vec![model::pane("p1", "t1")]);
            model.add_space("space", "", "/work", tab);
        }
        models[0].tab_mut("tab").unwrap().zoomed = Some("p1".into());
        models[0].tab_mut("tab").unwrap().before = vec!["previous".into()];
        for model in &mut models {
            super::adopt_layout(model, "t2", "space", Some("tab"), || "/work".into());
        }
        assert_eq!(
            Document::capture(&models[0], None),
            Document::capture(&models[1], None)
        );
        let tab = models[0].tab("tab").unwrap();
        assert_eq!(tab.focused.as_deref(), Some("p1"));
        assert_eq!(tab.zoomed.as_deref(), Some("p1"));
        assert_eq!(tab.before, ["previous"]);
    }

    #[test]
    fn readoption_does_not_reuse_a_surviving_container_id() {
        use crate::{
            layout::{Axis, Node},
            model::{self, Model, Tab},
        };
        let mut model = Model::default();
        let mut tab = Tab::new("tab", "", "p1", "t1");
        tab.root = Node::container("tab", Axis::Column, vec![model::pane("p1", "t1")]);
        model.add_space("space", "", "/work", tab);
        super::adopt_layout(&mut model, "t2", "space", Some("tab"), || "/work".into());
        let container = super::adoption_id(&Model::default(), "s", "t2");
        assert!(model.tab("tab").unwrap().root.find(&container).is_some());
        super::adopt_layout(&mut model, "t3", "space", Some("tab"), || "/work".into());
        let pane = model.pane_of("t2").unwrap();
        model.remove_pane(&pane);
        assert!(model.tab("tab").unwrap().root.find(&container).is_some());
        let mut tab = Tab::new("other", "", "p4", "t4");
        tab.root = Node::container("other", Axis::Column, vec![model::pane("p4", "t4")]);
        model.add_tab("space", tab);
        super::adopt_layout(&mut model, "t2", "space", Some("other"), || "/work".into());
        assert!(model.tab("tab").unwrap().root.find(&container).is_some());
        assert!(
            model
                .tab("other")
                .unwrap()
                .root
                .find(&format!("{container}:1"))
                .is_some()
        );
        let expected = crate::mirror::Document::capture(&model, None);
        super::adopt_layout(&mut model, "t2", "space", Some("other"), || "/work".into());
        assert_eq!(expected, crate::mirror::Document::capture(&model, None));
    }

    #[test]
    fn automatic_tabs_append_regardless_of_the_selected_tab() {
        use crate::{
            mirror::Document,
            model::{Model, Tab},
        };
        for label in [None, Some("unknown-tab")] {
            let mut first = Model::default();
            first.add_space("space", "", "/work", Tab::new("one", "", "p1", "t1"));
            first.add_tab_unselected("space", Tab::new("two", "", "p2", "t2"));
            first.add_tab_unselected("space", Tab::new("three", "", "p3", "t3"));

            let mut last = Model::default();
            Document::capture(&first, None).replace(&mut last, None);
            assert!(last.select_tab("three"));

            for model in [&mut first, &mut last] {
                super::adopt_layout(model, "t4", "space", label, || "/work".into());
                let space = model.space("space").unwrap();
                let tabs = space
                    .tabs
                    .iter()
                    .map(|tab| tab.id.as_str())
                    .collect::<Vec<_>>();
                assert_eq!(
                    tabs,
                    ["one", "two", "three", label.unwrap_or("adopt:tb:t4")]
                );
                assert_eq!(space.tabs[3].root.terminals()[0].terminal(), Some("t4"));
            }

            assert_eq!(first.space("space").unwrap().active.as_deref(), Some("one"));
            assert_eq!(
                last.space("space").unwrap().active.as_deref(),
                Some("three")
            );
            assert_eq!(
                Document::capture(&first, None),
                Document::capture(&last, None)
            );
        }
    }

    #[test]
    fn a_finished_terminal_is_not_put_back_in_its_tab() {
        let record = |state: &str| serde_json::json!({ "state": state, "labels": { "herdr.space": "sp1", "herdr.tab": "tb1" } });
        assert!(super::adoptable(&record("live"), "sp1", Some("tb1"), None));
        assert!(!super::adoptable(
            &record("finished"),
            "sp1",
            Some("tb1"),
            None
        ));
        assert!(!super::adoptable(&record("live"), "sp2", Some("tb1"), None));
        assert!(!super::adoptable(&record("live"), "sp1", Some("tb2"), None));
    }

    /// A popup opened near the right edge must snap back inside the window
    /// with the 8 px margin: its body may not paint past the window border
    /// (the reported right-edge menu clip).
    #[gpui::test]
    fn popup_at_right_edge_snaps_inside(cx: &mut TestAppContext) {
        struct PopupView {
            at: gpui::Point<gpui::Pixels>,
        }
        impl Render for PopupView {
            fn render(
                &mut self,
                _window: &mut Window,
                _cx: &mut Context<Self>,
            ) -> impl IntoElement {
                div().size_full().child(super::position_popup(
                    self.at,
                    div()
                        .id("popup-body")
                        .debug_selector(|| "POPUP".into())
                        .w(px(220.))
                        .h(px(140.))
                        .bg(gpui::rgb(0x00ff00)),
                ))
            }
        }
        let window = cx.open_window(size(px(800.), px(600.)), |_, _| PopupView {
            at: point(px(770.), px(100.)), // 220 wide: 770 + 220 = 990, well past the 800 px edge
        });
        cx.run_until_parked();
        let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
        let bounds = visual
            .debug_bounds("POPUP")
            .expect("the popup body never laid out");
        // The right edge sits exactly 8 px inside the window: SwitchAnchor alone
        // would turn the anchor around and stop 220 px short (right at 770), so
        // this range pins the margin, not just "somewhere inside". A pixel of
        // rounding is allowed.
        assert!(
            bounds.right() >= gpui::px(780.) && bounds.right() <= gpui::px(793.),
            "popup is not snapped to the right margin: right = {:?}",
            bounds.right(),
        );
        assert!(
            bounds.left() >= gpui::px(8.),
            "popup lost its left margin: left = {:?}",
            bounds.left(),
        );
    }
}
