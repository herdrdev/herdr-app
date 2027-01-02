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
mod projects;
mod titlebar;

use crate::layout::{Axis, Background as Paint, Content, Divider, Fit, HeaderContent, Kind, Line, Node, PaneFrame, Size as Span};
use crate::model::{self, Tab, Model};
use crate::mods::{self, Found, Instance, Request};
use crate::settings;
use crate::layout_sync;
use crate::terminal::{TerminalEvent, TerminalView, scroll_target};
use gpui::prelude::FluentBuilder as _;
use gpui::*;
use gpui_base::input::{Input, InputEditorStyle, InputEvent, InputState};
use herdr_shell::action::ShellAction;
use herdr_shell::{ShellRoot, ShellRuntime, Watcher};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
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
    let Some([x, _]) = n.traffic_lights else { return 0.0 };
    let shown: Vec<_> = n.children().iter().filter(|child| !child.hidden).collect();
    let mut edge = n.padding.map_or(0.0, |padding| padding.axes().1)
        + index as f32 * (n.gap.unwrap_or(0.0) + n.divider.as_ref().map_or(0.0, |line| line.width));
    for child in shown.iter().take(index + 1) {
        let Some(Span::Px { px }) = child.size else { return 0.0 };
        edge += px;
    }
    if edge * zoom < x || edge * zoom > x + TRAFFIC_LIGHT_WIDTH {
        return 0.0;
    }
    // Keep the toolbar continuous above the rail; the divider starts with the content.
    shown.iter().skip(index).take(2).filter_map(|column| {
        let header = column.children().iter().find(|child| !child.hidden)?;
        match header.size {
            Some(Span::Px { px }) if header.window_drag => Some(px),
            _ => None,
        }
    }).reduce(f32::min).unwrap_or(0.0)
}

fn separator_line(row: bool, width: f32, color: Hsla, top: f32) -> Div {
    div().bg(color)
        .when(row, |d| d.w(px(width)))
        .when(row && top == 0.0, |d| d.h_full())
        .when(row && top > 0.0, |d| d.absolute().top(px(top)).bottom_0())
        .when(!row, |d| d.h(px(width)).w_full())
}

fn c(name: &str) -> Hsla {
    settings::color_or_literal(name)
}

/// A web pane toolbar action (back / forward / reload), carried from the button
/// listener to `AppWindow::web_nav`.
#[derive(Clone, Copy)]
enum NavAct {
    Back,
    Forward,
    Reload,
    Stop,
}

#[derive(Clone, Copy)]
enum ZoomOp {
    In,
    Out,
    Reset,
}

// Browser keyboard actions. These are dedicated action types (not `ShellAction`)
// so they can be `reserve_action`-ed on the webview — applying before the native
// page sees the key — without reserving every command. Bound in `keys::install`
// under the "HerdrWeb" context and handled on the browser pane.
gpui::actions!(herdr_web, [WebFocusAddress, WebReloadPage, WebFindPage, WebEscape, WebNewTab, WebCloseTab, WebReopenTab, WebBack, WebForward, WebZoomIn, WebZoomOut, WebZoomReset]);

/// How many closed browser tabs to keep for ⌘⇧T (and the "Recently closed"
/// list), per browser instance, so the stack doesn't grow unbounded.
const WEB_CLOSED_CAP: usize = 25;

/// Select the Nth browser tab (1-based; 9 = the last, like Chrome). A data action
/// so one `reserve_action::<WebSelectTab>()` covers every ⌘1–⌘9 binding.
#[derive(Clone, PartialEq, gpui::Action, serde::Deserialize)]
#[action(no_json)]
pub struct WebSelectTab {
    pub index: usize,
}

/// A browser pane's viewport emulation: fill the panel, or a fixed device width
/// (centered and letterboxed).
#[derive(Clone, Copy, PartialEq)]
enum Viewport {
    Responsive,
    Width(f32),
}

/// A minimal text tooltip view (e.g. "Close tab"), for GPUI's `.tooltip(...)`.
struct TextTooltip(SharedString);

impl Render for TextTooltip {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(settings::z(8.0)).py(settings::z(4.0)).rounded(settings::z(6.0))
            .bg(c("popover")).border_1().border_color(c("border")).shadow_md()
            .text_size(settings::z(12.0)).text_color(c("foreground"))
            .child(self.0.clone())
    }
}

/// Payload for dragging a browser tab to reorder it within its pane.
#[derive(Clone)]
struct WebTabDrag {
    pane: String,
    tab: String,
}

/// The chip that follows the cursor while a browser tab is being dragged.
struct WebTabDragPreview(SharedString);

impl Render for WebTabDragPreview {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(settings::z(9.0)).h(settings::z(26.0)).flex().items_center()
            .rounded(settings::z(7.0)).bg(c("selected")).border_1().border_color(c("border")).shadow_md()
            .text_size(settings::z(12.5)).text_color(c("foreground"))
            .child(self.0.clone())
    }
}

/// One visited page, for address-bar history autocomplete. Ranked by `visits`
/// then recency (`last`, epoch ms).
#[derive(Clone)]
struct HistEntry {
    url: String,
    title: String,
    visits: u32,
    last: u64,
}

/// Cached result of probing a detected dev server's `/`. `is_page` is false for
/// listeners that don't serve HTML (filtered off the start page).
struct WebServerProbe {
    at: std::time::Instant,
    is_page: bool,
    title: Option<String>,
    favicon: Option<Arc<gpui::Image>>,
}

/// A dev-server card ready to render: the server plus its probed title/favicon.
struct WebServerCard {
    server: crate::web_servers::DetectedServer,
    title: Option<String>,
    favicon: Option<Arc<gpui::Image>>,
}

/// A grabbed page element waiting to be added to an agent session. When the
/// window shows more than one agent, the point picker asks which session it
/// should land in (unsent), instead of guessing — à la Orca's "Add to chat".
struct WebPointPick {
    /// The tab the element was grabbed from (anchors the picker to its button).
    id: String,
    /// The full message to insert into the chosen agent's input (unsent).
    msg: String,
    /// A short `<tag> selector` line shown at the top of the picker.
    brief: String,
    /// Candidate agent sessions: `(address, label)`, in reading order.
    targets: Vec<(String, String)>,
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Use the host and port as a fallback label, omitting credentials and paths.
fn address_label(address: &str) -> String {
    if let Some((scheme, rest)) = address.split_once("://")
        && matches!(scheme, "http" | "https")
    {
        let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
        if let Some(host) = authority.rsplit('@').next().filter(|s| !s.is_empty()) {
            return host.chars().take(120).collect();
        }
    }
    "Browser".into()
}

/// The host part of a URL, for a short tab label (e.g. `https://a.b/c` -> `a.b`).
fn web_host(url: &str) -> Option<String> {
    let u = url.trim();
    if u.is_empty() {
        return None;
    }
    let after = u.split_once("://").map_or(u, |(_, r)| r);
    let host = after.split(['/', '?', '#']).next().unwrap_or(after);
    let host = host.strip_prefix("www.").unwrap_or(host);
    (!host.is_empty()).then(|| host.to_string())
}

/// A URL tidied for display: percent-decoded so e.g. a search query reads as
/// its real characters rather than `%E3%85%8E%E3%85%8E`. Invalid escapes and
/// bytes that aren't valid UTF-8 are left as written, so this never corrupts a
/// URL it can't decode.
fn web_display_url(url: &str) -> String {
    if !url.contains('%') {
        return url.to_string();
    }
    let bytes = url.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(hi), Some(lo)) = (hi, lo) {
                out.push((hi * 16 + lo) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| url.to_string())
}

/// The browser's allow-list of host names (persisted in the shared store). An
/// empty list means no restriction — every site is allowed.
fn web_allowed_hosts() -> Vec<String> {
    crate::mods::shared("web.allowed_hosts")
        .and_then(|v| v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect()))
        .unwrap_or_default()
}

fn web_set_allowed_hosts(hosts: &[String]) {
    crate::mods::set_shared("web.allowed_hosts".to_string(), json!(hosts));
}

/// Whether `url` may load: true when the allow-list is empty, or its host is on
/// it. Non-http targets (about:, data:) are always allowed.
pub(crate) fn web_host_allowed(url: &str) -> bool {
    let list = web_allowed_hosts();
    if list.is_empty() {
        return true;
    }
    match web_host(url) {
        Some(h) => {
            let h = h.to_lowercase();
            list.iter().any(|a| a.to_lowercase() == h)
        }
        None => true,
    }
}

/// Decode a `data:image/…;base64,…` favicon URL into a gpui image. Returns `None`
/// for formats gpui can't raster (e.g. SVG) so the tab keeps its globe.
fn decode_data_url_image(data_url: &str) -> Option<gpui::Image> {
    use base64::Engine;
    let rest = data_url.strip_prefix("data:")?;
    let (meta, b64) = rest.split_once(',')?;
    if !meta.contains("base64") {
        return None;
    }
    let format = match meta.split(';').next().unwrap_or("") {
        "image/png" => gpui::ImageFormat::Png,
        "image/jpeg" | "image/jpg" => gpui::ImageFormat::Jpeg,
        "image/gif" => gpui::ImageFormat::Gif,
        "image/webp" => gpui::ImageFormat::Webp,
        "image/bmp" => gpui::ImageFormat::Bmp,
        "image/x-icon" | "image/vnd.microsoft.icon" | "image/ico" => gpui::ImageFormat::Ico,
        _ => return None,
    };
    let bytes = base64::engine::general_purpose::STANDARD.decode(b64.trim()).ok()?;
    (!bytes.is_empty()).then(|| gpui::Image::from_bytes(format, bytes))
}

/// A favicon's raw bytes to a gpui image, sniffing the format by magic number
/// (SVG and anything unrecognized are left to the globe fallback).
fn image_from_favicon_bytes(bytes: Vec<u8>) -> Option<gpui::Image> {
    let format = match bytes.as_slice() {
        [0x89, b'P', b'N', b'G', ..] => gpui::ImageFormat::Png,
        [0xFF, 0xD8, 0xFF, ..] => gpui::ImageFormat::Jpeg,
        [b'G', b'I', b'F', b'8', ..] => gpui::ImageFormat::Gif,
        [b'B', b'M', ..] => gpui::ImageFormat::Bmp,
        [0x00, 0x00, 0x01, 0x00, ..] => gpui::ImageFormat::Ico,
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => gpui::ImageFormat::Webp,
        _ => return None,
    };
    Some(gpui::Image::from_bytes(format, bytes))
}

/// Turn what the person typed in the address bar into a URL to load: a real
/// address is navigated to (adding `https://` if it has no scheme); anything that
/// doesn't look like an address becomes a Google search.
fn web_address(raw: &str) -> String {
    let raw = raw.trim();
    if raw.contains("://") {
        return raw.to_owned();
    }
    // The host is everything before the first path/query/fragment, minus any port.
    let host_port = raw.split(['/', '?', '#']).next().unwrap_or(raw);
    let host = host_port.split(':').next().unwrap_or(host_port);
    let looks_like_url = !raw.contains(char::is_whitespace)
        && (host.eq_ignore_ascii_case("localhost")
            || host.parse::<std::net::IpAddr>().is_ok()
            || host.rsplit('.').next().is_some_and(is_known_tld));
    if looks_like_url {
        format!("https://{raw}")
    } else {
        format!("https://www.google.com/search?q={}", encode_query(raw))
    }
}

/// Whether `tld` is a top-level domain we recognise, so a dotted single token
/// like `google.com` navigates but `google.comaaa` falls through to search.
fn is_known_tld(tld: &str) -> bool {
    const TLDS: &[&str] = &[
        "com", "org", "net", "edu", "gov", "mil", "int", "io", "co", "ai", "app", "dev", "me",
        "info", "biz", "tv", "cc", "xyz", "online", "site", "tech", "store", "blog", "page",
        "cloud", "live", "news", "run", "sh", "so", "to", "gg", "fm", "ly", "us", "uk", "ca",
        "au", "de", "fr", "es", "it", "nl", "se", "no", "fi", "dk", "pl", "ru", "cn", "jp",
        "kr", "in", "br", "mx", "ch", "at", "be", "pt", "cz", "gr", "hk", "sg", "tw", "nz",
        "ie", "il", "tr", "za", "ar", "cl", "id", "th", "vn", "ph", "ua", "ro", "hu", "eu",
    ];
    let tld = tld.to_ascii_lowercase();
    TLDS.contains(&tld.as_str())
}

/// Percent-encode a search query for a URL (spaces become `+`).
fn encode_query(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Colors for the browser address bar's inline text input. The default editor
/// style is transparent, so the text would be invisible without this.
fn web_input_style() -> InputEditorStyle {
    InputEditorStyle {
        foreground: settings::color("foreground"),
        muted_foreground: settings::color("muted"),
        background: settings::color("raised"),
        border: settings::color("border"),
        selection: settings::color("selection"),
        caret: settings::color("foreground"),
        ..InputEditorStyle::default()
    }
}

fn file(name: &str) -> PathBuf {
    mods::app_dir().join(name)
}

fn is_dark(a: gpui::WindowAppearance) -> bool {
    matches!(a, gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark)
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
        None => (settings::DEFAULT_LIGHT.into(), settings::DEFAULT_DARK.into()),
    };
    if light { Pair { light: name, dark: d } } else { Pair { light: l, dark: name } }
}

fn mtime(p: &std::path::Path) -> Option<SystemTime> {
    std::fs::metadata(p).ok()?.modified().ok()
}

pub fn shell() -> String {
    if let Some(sh) = crate::wsl::shell() {
        return sh;
    }
    if cfg!(windows) {
        let path = std::env::var_os("PATH").unwrap_or_default();
        return std::env::split_paths(&path)
            .map(|dir| dir.join("pwsh.exe"))
            .find(|exe| exe.is_file())
            .map_or_else(|| "powershell.exe".into(), |exe| exe.to_string_lossy().into_owned());
    }
    std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/bin/sh".into())
}

fn unix_agent_argv(sh: String, cmd: Vec<String>, login: bool) -> Vec<String> {
    let name = std::path::Path::new(&sh).file_name().and_then(|s| s.to_str());
    if !matches!(name, Some("sh" | "bash" | "zsh" | "dash" | "ksh" | "fish")) {
        // Other shells cannot parse our wrapper: sh uses the same runtime PATH as the
        // installed check (`programs::installed_here`), then the person's shell takes over.
        // Under WSL, keep the inherited guest PATH instead of exporting the Windows PATH.
        let path = if crate::wsl::active().is_some() {
            String::new()
        } else {
            std::env::var("PATH").map(|p| format!("PATH='{}' ", p.replace('\'', "'\\''"))).unwrap_or_default()
        };
        let mut run = vec!["/bin/sh".into(), "-c".into(), format!("{path}\"$@\"; exec \"$0\" -i"), sh];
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
    let mut run = vec![sh.clone(), if login { "-lic" } else { "-ic" }.into(), script.into(), sh];
    run.extend(cmd);
    run
}

fn launch_failure(record: &Value, output: &str) -> Option<String> {
    let code = record["exit_code"].as_i64().filter(|c| *c != 0)?;
    let elapsed = record["finished_ms"].as_u64()?.checked_sub(record["created_ms"].as_u64()?)?;
    if record["reason"].as_str() != Some("exited") || elapsed > 2000 {
        return None;
    }
    let lines = output.lines().filter(|l| !l.trim().is_empty()).collect::<Vec<_>>();
    let tail = lines[lines.len().saturating_sub(5)..].join("\n");
    Some(if tail.is_empty() { format!("Exit code {code}") } else { format!("Exit code {code}\n{tail}") })
}

/// The shipped layouts (defaults/layouts): `main` is Herdr's window (spaces
/// sidebar, tab bar).
const LAYOUTS: &[(&str, &str)] = &[
    ("main", include_str!("../defaults/layouts/main.json")),
    ("terminals", include_str!("../defaults/layouts/terminals.json")),
    ("win98", include_str!("../defaults/layouts/win98.json")),
];

/// Pictures shipped layouts name as their `preview`, written beside them.
const LAYOUT_PREVIEWS: &[(&str, &str)] = &[("win98.svg", include_str!("../defaults/layouts/win98.svg"))];

pub fn shipped_layouts() -> Vec<&'static str> {
    LAYOUTS.iter().map(|(n, _)| *n).collect()
}

fn shipped_layout(name: &str) -> &'static str {
    LAYOUTS.iter().find(|(n, _)| *n == name).unwrap_or(&LAYOUTS[0]).1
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
        .filter_map(|e| e.file_name().to_str()?.strip_suffix(".json").map(str::to_owned))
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
    std::fs::read_to_string(state_path(name)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn state_text(s: &layout_sync::State) -> String {
    serde_json::to_string_pretty(s).unwrap_or_default() + "\n"
}

/// Where to set `path` aside: `<path>.<tag>-<time>`, with `-2`, `-3` ... when
/// that's taken, so an older one is never replaced.
pub(crate) fn aside(path: &std::path::Path, tag: &str) -> PathBuf {
    let stamp = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    (1..).map(|i| path.with_file_name(if i == 1 { format!("{name}.{tag}-{stamp}") } else { format!("{name}.{tag}-{stamp}-{i}") })).find(|p| !p.exists()).unwrap_or_else(|| path.to_path_buf())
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
    let Ok(text) = std::fs::read_to_string(layout_path(name)) else { return vec![] };
    let Ok(layout) = serde_json::from_str::<Value>(&text) else { return vec![] };
    if layout["options"].as_object().is_some_and(|options| options.values().any(|option| {
        matches!(option["kind"].as_str(), Some("switch" | "choice")) && option.get("set").is_some()
    })) {
        // Let the layout reader report an invalid set before checking its mods.
        let Ok(parsed) = serde_json::from_str::<Node>(&text) else { return vec![] };
        if parsed.has_option_sets() {
            let dir = mods::mods_dir();
            let missing: BTreeSet<_> = parsed.required_option_mods()
                .filter(|name| !name.starts_with("frame-") && !dir.join(name).is_dir())
                .map(str::to_owned).collect();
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

fn clone_destination(home: &std::path::Path, source: &str, requested: Option<String>, last_good: &Value) -> std::io::Result<String> {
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
    Ok(mods::available_name(&home.join("layouts"), &format!("{source}-copy"), ".json", reserved))
}

fn clone_layout(home: &std::path::Path, name: &str, to: &str) -> std::io::Result<Option<settings::CopyLayoutOptionsError>> {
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
    let mut node: Node = serde_json::from_str(&std::fs::read_to_string(dir.join(format!("{name}.json")))?)?;
    node.cloned_from = Some(crate::layout::ClonedFrom { name: name.into(), version: env!("CARGO_PKG_VERSION").into() });
    let text = layout_sync::text_of(&node);
    use std::io::Write;
    let dest = std::fs::OpenOptions::new().write(true).create_new(true).open(&destination)?;
    let result = (|| {
        let mut dest = dest;
        dest.write_all(text.as_bytes())?;
        mods::copy_layout_state(home, name, to)?;
        match settings::copy_layout_options(home, name, to) {
            Ok(()) => Ok(None),
            Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => Err(error.error),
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
    Keep { space: String, tab: String, pane: String, name: String, target: Option<String>, axis: Axis },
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
        message.contains("out of memory") || message.contains("Allocation failed while creating object")
    })
}

struct Copy {
    inst: Instance,
    /// Its number for commands (`mods::prepare_load`); 0 if it never loaded.
    id: u64,
    root: Option<Entity<ShellRoot>>,
    project_pane: Option<FocusHandle>,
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
    project: Option<String>,
    instance: Option<Instance>,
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

/// A system notification click brings Herdr forward and runs its action or
/// reaches the mod that posted it. Install this before opening a window so
/// a click that started Herdr can still reach the mod.
pub fn follow_notification_clicks(cx: &mut App) {
    cx.on_system_notification_response(|response, cx| {
        cx.activate(true);
        if let Some(main) = cx.windows().into_iter().find_map(|w| w.downcast::<AppWindow>()) {
            let _ = main.update(cx, |this, window, cx| {
                window.activate_window();
                if let Some(id) = response.tag.strip_prefix(&this.notification_prefix)
                    && let Some(action) = this.take_notification_action(id)
                {
                    cx.dismiss_system_notification(&response.tag).detach();
                    if let Some(name) = action["name"].as_str() {
                        this.run(name, action["args"].clone(), window, cx);
                    }
                }
            });
        }
        crate::alert::clicked(&response.tag);
    });
}

enum LaunchTarget {
    Space { name: String, tab_name: String },
    Tab { name: String },
    Split { target: String, axis: Axis },
}

struct TerminalLaunch {
    target: LaunchTarget,
    machine: Option<String>,
    space: String,
    tab: String,
    pane: String,
    focus: bool,
    argv: Option<Vec<String>>,
    cwd: String,
    follow: bool,
    size: Option<(u16, u16)>,
}

struct FreshLaunch<'a> {
    pane: String,
    address: &'a str,
    size: Option<(u16, u16)>,
}

#[derive(Default, PartialEq)]
struct LaunchView {
    space: Option<String>,
    tab: Option<String>,
    pane: Option<String>,
    block: Option<String>,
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
    float_select: Option<floats::FloatSelection>,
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
    projects: projects::Projects,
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
    person: settings::Person,
    notification_prefix: String,
    notification_actions: VecDeque<(String, Value)>,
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
    /// Launch labels keep a terminal list event from placing a pane before its run reply.
    pending_launches: HashSet<String>,
    launch_view: LaunchView,
    navigation_revision: u64,
    checking_closed: bool,
    checking_adoptions: HashSet<String>,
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
    blur_applied: bool,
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
    /// Browser panes: one native WKWebView per web-pane id, synced to its rect.
    #[cfg(target_os = "macos")]
    webviews: HashMap<String, crate::webview::WebView>,
    /// Only explicit previews may load sibling assets. Never infer this grant from a URL.
    #[cfg(target_os = "macos")]
    html_previews: HashMap<String, String>,
    /// The title each browser pane last showed in the mod snapshot.
    browser_titles: HashMap<String, String>,
    /// Current URL per web pane for this session, overriding the layout block's
    /// URL once the person navigates (via the toolbar). An empty or absent entry
    /// means the pane shows the start screen with no native view yet.
    web_urls: Rc<RefCell<HashMap<String, String>>>,
    /// The inline address bar's editable state, one per web *tab*. GPUI text
    /// input, so it keeps the keyboard (and Korean/IME); Enter navigates.
    web_inputs: HashMap<String, Entity<InputState>>,
    /// Tabs within each web pane: pane node id -> ordered tab ids. The first tab
    /// id equals the pane node id; extras are `"<pane>#<n>"`. Each tab id keys its
    /// own WebView, address input, and URL, so tabs are fully independent.
    web_tabs: HashMap<String, Vec<String>>,
    /// The active tab id per web pane (the one shown; others stay alive, hidden).
    web_active: HashMap<String, String>,
    /// Horizontal scroll state for each pane's tab strip (for overflow counts).
    web_tab_scroll: HashMap<String, ScrollHandle>,
    /// The active tab last scrolled into view per pane, so we only auto-scroll the
    /// strip when the active tab actually changes (not on every frame).
    web_scrolled: HashMap<String, String>,
    /// An open overflow menu, `(pane, left_side)`: the dropdown listing the tabs
    /// hidden off that side of the strip.
    web_tab_menu: Option<(String, bool)>,
    /// Last measured window bounds of each overflow pill, `(pane, left_side)`, so
    /// the dropdown can be anchored to the pill it belongs to.
    web_pill_bounds: Rc<RefCell<HashMap<(String, bool), Bounds<Pixels>>>>,
    /// The pane whose toolbar "⋯" (more) menu is open, if any.
    web_more_menu: Option<String>,
    /// When a popover menu was last dismissed by a click outside it. Lets the
    /// trigger button tell "the click that closed me" from a fresh open, so a
    /// second click on the button closes rather than reopens the menu.
    web_menu_dismiss_at: Option<std::time::Instant>,
    /// A GPUI focus handle per web pane. Focused when a toolbar menu opens or
    /// Point mode activates, so Esc reaches the pane's `WebEscape` handler instead
    /// of the native page (which otherwise holds the keyboard).
    web_pane_focus: HashMap<String, gpui::FocusHandle>,
    /// Last measured window bounds of each pane's "⋯" button, to anchor its menu.
    web_more_bounds: Rc<RefCell<HashMap<String, Bounds<Pixels>>>>,
    /// Which flyout submenu of the open "⋯" menu is expanded (e.g. "viewport"),
    /// opened by hovering its parent row. Cleared when the menu closes.
    web_more_sub: Option<String>,
    /// Last measured window bounds of the open menu's submenu-parent rows,
    /// keyed by submenu id, to anchor each flyout to the right of its row.
    web_more_sub_bounds: Rc<RefCell<HashMap<String, Bounds<Pixels>>>>,
    /// Per-tab viewport emulation (fill, device width, or aspect ratio).
    web_viewport: HashMap<String, Viewport>,
    /// The tab whose find-in-page bar is open, if any.
    web_find_open: Option<String>,
    /// Per-tab find-in-page query input.
    web_find_inputs: HashMap<String, Entity<InputState>>,
    /// Per-tab find match position/count `(current, total)`.
    web_find_count: HashMap<String, (usize, usize)>,
    /// The pane whose "allowed sites" manager popover is open, if any.
    web_allow_open: Option<String>,
    /// The "add a URL" text input for the open allowed-sites popover.
    web_allow_input: Option<Entity<InputState>>,
    /// Tabs whose "point at an element" picker is currently active.
    web_point: HashSet<String>,
    /// A grabbed element waiting for the person to choose which agent gets it.
    web_point_pick: Option<WebPointPick>,
    /// Last measured window bounds of each tab's Point button, to anchor its picker.
    web_point_bounds: Rc<RefCell<HashMap<String, Bounds<Pixels>>>>,
    /// Per-tab decoded favicon (shown in the tab instead of the globe).
    web_favicons: HashMap<String, Arc<gpui::Image>>,
    /// Per browser instance, a capped stack of closed tabs as `(index, url)`, so
    /// ⌘⇧T reopens the most recently closed tab at the slot it was closed from.
    web_closed: HashMap<String, Vec<(usize, String)>>,
    /// A web tab whose address bar should grab focus (select-all) on the next
    /// render — set when a new/reopened tab is created so the person can type.
    web_focus_addr: Option<String>,
    /// Whether the saved browser session has been restored yet (once, after the
    /// layout model with its tab ids is loaded).
    web_session_restored: bool,
    /// Last-saved session value, so a save only writes when something changed.
    web_session_cache: Option<Value>,
    /// When the session was last rebuilt, to throttle the per-frame rebuild.
    web_session_saved_at: Option<std::time::Instant>,
    /// Visited pages for address-bar autocomplete, loaded once from shared.json.
    web_history: Vec<HistEntry>,
    web_history_loaded: bool,
    /// Last committed URL recorded per tab, to add a history entry only on change.
    web_history_seen: HashMap<String, String>,
    /// The tab whose address-bar suggestion dropdown is open, its suggestions, and
    /// the keyboard-selected row (None = none selected; Enter then uses typed text).
    web_sugg_open: Option<String>,
    web_sugg: Vec<HistEntry>,
    web_sugg_sel: Option<usize>,
    web_sugg_query: String,
    /// The text the person actually typed per tab (not the inline-completed value),
    /// so autocompletion only extends on forward typing, never on delete.
    web_addr_typed: HashMap<String, String>,
    /// Each tab's address-bar bounds, so the dropdown can anchor under it.
    web_addr_bounds: Rc<RefCell<HashMap<String, Bounds<Pixels>>>>,
    /// Favicon per host for the autocomplete dropdown: the raw data URL (persisted
    /// to shared.json `web.favicons`) and its decoded image (cache).
    web_favicon_data: HashMap<String, String>,
    web_favicon_img: HashMap<String, Arc<gpui::Image>>,
    /// Local dev servers detected by the background scan, shown on the browser
    /// start page (filtered to the active Space's folder at render time).
    web_servers: Vec<crate::web_servers::DetectedServer>,
    /// Per `host:port`, what probing that dev server found (title/favicon, or
    /// that it isn't a web page). Keeps non-web listeners off the start page.
    web_server_probes: HashMap<String, WebServerProbe>,
    /// Whether the background web-activity poll loop is running.
    web_poll: bool,
    /// Monotonic counter for unique new-tab ids.
    web_tab_seq: usize,
}

impl AppWindow {
    pub fn new(core: Arc<Core>, requests: async_channel::Receiver<Request>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let file_events = crate::files::watch(&mods::app_dir(), #[cfg(test)] cx.background_executor().clone());
        Self::with_file_events(core, requests, file_events, window, cx)
    }

    fn with_file_events(core: Arc<Core>, requests: async_channel::Receiver<Request>, file_events: Option<crate::files::FileEvents>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let runtime = ShellRuntime::new(cx).map_err(|e| tracing::error!("script runtime failed, mods are off: {e:#}")).ok();
        if let (Some(runtime), Some(events)) = (&runtime, &file_events) {
            runtime.set_source_revision_provider(events.revision_provider());
        }
        mods::note_fonts(cx);
        let seen = std::fs::read_to_string(file("seen.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        let mut w = AppWindow {
            core,
            runtime,
            #[cfg(target_os = "macos")]
            webviews: HashMap::new(),
            #[cfg(target_os = "macos")]
            html_previews: HashMap::new(),
            browser_titles: HashMap::new(),
            web_urls: Rc::new(RefCell::new(HashMap::new())),
            web_inputs: HashMap::new(),
            web_tabs: HashMap::new(),
            web_active: HashMap::new(),
            web_tab_scroll: HashMap::new(),
            web_scrolled: HashMap::new(),
            web_tab_menu: None,
            web_pill_bounds: Rc::new(RefCell::new(HashMap::new())),
            web_more_menu: None,
            web_menu_dismiss_at: None,
            web_pane_focus: HashMap::new(),
            web_more_bounds: Rc::new(RefCell::new(HashMap::new())),
            web_more_sub: None,
            web_more_sub_bounds: Rc::new(RefCell::new(HashMap::new())),
            web_viewport: HashMap::new(),
            web_find_open: None,
            web_find_inputs: HashMap::new(),
            web_find_count: HashMap::new(),
            web_allow_open: None,
            web_allow_input: None,
            web_point: HashSet::new(),
            web_point_pick: None,
            web_point_bounds: Rc::new(RefCell::new(HashMap::new())),
            web_favicons: HashMap::new(),
            web_closed: HashMap::new(),
            web_focus_addr: None,
            web_session_restored: false,
            web_session_cache: None,
            web_session_saved_at: None,
            web_history: Vec::new(),
            web_history_loaded: false,
            web_history_seen: HashMap::new(),
            web_sugg_open: None,
            web_sugg: Vec::new(),
            web_sugg_sel: None,
            web_sugg_query: String::new(),
            web_addr_typed: HashMap::new(),
            web_addr_bounds: Rc::new(RefCell::new(HashMap::new())),
            web_favicon_data: HashMap::new(),
            web_favicon_img: HashMap::new(),
            web_servers: Vec::new(),
            web_server_probes: HashMap::new(),
            web_poll: false,
            web_tab_seq: 0,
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
            float_select: None,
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
            projects: Default::default(),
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
            notification_prefix: format!("herdr-app/{:x}/", SystemTime::UNIX_EPOCH.elapsed().unwrap_or_default().as_nanos()),
            notification_actions: VecDeque::new(),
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
            pending_launches: HashSet::new(),
            launch_view: LaunchView::default(),
            navigation_revision: 0,
            checking_closed: false,
            checking_adoptions: HashSet::new(),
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
            initial_view: std::fs::read_to_string(file("view.json")).ok().and_then(|s| serde_json::from_str(&s).ok()),
            pointer: Point::default(),
            drag_from: None,
            titlebar_applied: None,
            // Windows open opaque: leave the platform alone until a layout asks for blur.
            blur_applied: false,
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
        };
        w._focus_lost = Some(cx.on_focus_lost(window, |this, window, cx| this.restore_focus(window, cx)));
        w._place = Some(cx.observe_window_bounds(window, |this, window, cx| {
            if let Some(t) = crate::place::changed(window, cx) {
                this.place_write = Some(t);
            }
        }));
        // A hidden window draws no frames, so publish here rather than in render:
        // a mod's timer can see it and stop work nobody can see.
        w._visibility = Some(cx.observe_window_visibility(window, |this, _, window, cx| {
            if mods::publish_window(this.window_json(window)) {
                this.refresh_snapshot_mods(cx);
            }
        }));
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
                this.close_mods_now(std::time::Instant::now() + Duration::from_millis(250), window, cx);
            });
            crate::place::save(window, cx);
            true
        });
        settings::install_themes();
        crate::programs::install_icons();
        install_layouts();
        let missing = w.load_initial_layout(window, cx);
        #[cfg(target_os = "macos")]
        crate::macos::refresh_menus(cx);
        w.publish(cx);
        w.publish_layout_options();
        w.show_layout_notes(window, cx);
        w.restore_projects(window, cx);
        if let Some((n, gone)) = missing {
            let note = json!({ "title": format!("{n} needs mods that aren't here"), "body": format!("Showing Herdr instead. Missing: {}. Your {n} layout file is still there.", gone.join(", ")), "level": "info", "timeout": 12000 });
            w.open_overlay(mods::new_overlay_id(), json!({ "kind": "toast", "notification": note }), window, cx);
        }

        w._tasks.push(cx.spawn_in(window, async move |this, cx| {
            loop {
                if this.update_in(cx, |this, window, cx| this.poll(window, cx)).is_err() {
                    break;
                }
                cx.background_executor().timer(Duration::from_millis(400)).await;
            }
        }));
        // Detect local dev servers for the browser start page, and probe each
        // (HTTP GET /) for a title/favicon — which also filters out listeners
        // that aren't web pages. `lsof` and `curl` are blocking, so this runs on
        // a background thread, and only while a start page for a local Space is
        // on screen. Probe results are cached per host:port for 15s.
        w._tasks.push(cx.spawn_in(window, async move |this, cx| {
            const PROBE_TTL: Duration = Duration::from_secs(15);
            loop {
                let snapshot = this
                    .update(cx, |this, _| {
                        if !this.web_wants_server_scan() {
                            return None;
                        }
                        // Probe servers in any local Space's folder, so other
                        // Spaces' servers can be offered too.
                        let folders: Vec<String> =
                            this.local_space_folders().into_iter().map(|(_, f)| f).collect();
                        let now = std::time::Instant::now();
                        let fresh: std::collections::HashSet<String> = this
                            .web_server_probes
                            .iter()
                            .filter(|(_, p)| now.duration_since(p.at) < PROBE_TTL)
                            .map(|(k, _)| k.clone())
                            .collect();
                        Some((folders, fresh))
                    })
                    .ok()
                    .flatten();
                if let Some((folders, fresh)) = snapshot {
                    let (servers, probes) = cx
                        .background_executor()
                        .spawn(async move {
                            let servers = crate::web_servers::scan();
                            let folder_paths: Vec<std::path::PathBuf> =
                                folders.iter().map(std::path::PathBuf::from).collect();
                            let mut probes: Vec<(String, Option<crate::web_servers::PageProbe>)> = Vec::new();
                            for s in &servers {
                                if let Some(cwd) = s.cwd.as_deref()
                                    && folder_paths.iter().any(|f| cwd.starts_with(f))
                                {
                                    let key = format!("{}:{}", s.host, s.port);
                                    if !fresh.contains(&key) {
                                        probes.push((key, crate::web_servers::probe(&s.host, s.port)));
                                    }
                                }
                            }
                            (servers, probes)
                        })
                        .await;
                    if this
                        .update(cx, |this, cx| {
                            let now = std::time::Instant::now();
                            this.web_servers = servers;
                            for (key, result) in probes {
                                let probe = match result {
                                    Some(p) => WebServerProbe {
                                        at: now,
                                        is_page: true,
                                        title: p.title,
                                        favicon: p.favicon.and_then(image_from_favicon_bytes).map(Arc::new),
                                    },
                                    None => WebServerProbe { at: now, is_page: false, title: None, favicon: None },
                                };
                                this.web_server_probes.insert(key, probe);
                            }
                            // Forget probes for servers that are gone and long stale.
                            let live: std::collections::HashSet<String> = this
                                .web_servers
                                .iter()
                                .map(|s| format!("{}:{}", s.host, s.port))
                                .collect();
                            this.web_server_probes
                                .retain(|k, p| live.contains(k) || now.duration_since(p.at) < PROBE_TTL);
                            cx.notify();
                        })
                        .is_err()
                    {
                        break;
                    }
                }
                // Poll quickly so a freshly shown start page fills in fast; the
                // probe cache keeps this from re-probing each tick.
                cx.background_executor().timer(Duration::from_secs(2)).await;
            }
        }));
        if let Some(events) = w.file_events.clone() {
            w._tasks.push(cx.spawn_in(window, async move |this, cx| {
                while let Ok(mut changed) = events.changes.recv().await {
                    // An editor's save is several events: take them together.
                    cx.background_executor().timer(Duration::from_millis(80)).await;
                    while let Ok(more) = events.changes.try_recv() {
                        changed.extend(more);
                    }
                    if this.update_in(cx, |this, window, cx| this.files_changed(changed, window, cx)).is_err() {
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
                if this.update_in(cx, |this, window, cx| this.handle(req, window, cx)).is_err() {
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
                let Ok((core, generation)) = this.update(cx, |this, _| {
                    (this.core.clone(), this.core_generation)
                }) else { break };
                if generation != subscribed_generation {
                    drop(subscription.take());
                    event_lines = crate::hc::EventLines::default();
                    subscribed_generation = generation;
                    let local_core = core.clone();
                    let (sub, result) = cx.background_executor().spawn(async move {
                        let sub = local_core.subscribe().ok();
                        let result = crate::mirror_sync::round(&local_core, crate::mirror_sync::Work {
                            machine: String::new(), version: 0, write: None,
                        });
                        (sub, result)
                    }).await;
                    subscription = sub.map(|(channel, events, snapshot)| {
                        event_lines = crate::hc::EventLines::new(&snapshot);
                        (channel, events)
                    });
                    (tick, relist) = (0, true);
                    if this.update_in(cx, |this, window, cx| {
                        if generation != this.core_generation { return; }
                        this.documents.entry(String::new()).or_default().connection(true, None, None);
                        this.documents_updated(None, vec![result], window, cx);
                        this.sync(window, cx);
                    }).is_err() { break; }
                }
                let ask_machines = tick.is_multiple_of(5);
                tick += 1;
                let relisting = std::mem::take(&mut relist);
                let (sub, machines, refresh, listed, lines, machine_names) = cx.background_executor().spawn(async move {
                    // The local stream forwards remote doc events too.
                    let mut sub = subscription;
                    let (mut refresh, mut terminals) = (false, relisting);
                    if sub.is_none() && let Ok((channel, events, snapshot)) = core.subscribe() {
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
                            } else { (refresh, closed) = (true, true); }
                        }
                    }
                    // A stream that ended is subscribed to again, with a fresh snapshot.
                    if closed { sub = None; }
                    let machines = if ask_machines || terminals { core.call("machine.list", json!({})).ok() } else { None };
                    let machines_changed = machines.as_ref().is_some_and(|m| m != &known_machines);
                    if let Some(m) = &machines { known_machines = m.clone(); }
                    let listed = (terminals || machines_changed).then(|| event_lines.live_for(&core.hello, &known_machines));
                    (sub, machines, refresh, listed, event_lines, known_machines)
                }).await;
                let watching = sub.is_some();
                subscription = sub;
                event_lines = lines;
                known_machines = machine_names;
                let (seen, resynced) = event_lines.take_seen();
                if this.update_in(cx, |this, window, cx| {
                    if generation != this.core_generation { return; }
                    // Our seen writes the core has applied (or, after a fresh
                    // snapshot, can't tell): its labels decide again.
                    if resynced {
                        this.written_seen.clear();
                    } else {
                        this.written_seen.retain(|a, w| seen.get(a).is_none_or(|s| s < w));
                    }
                    this.documents_watching = watching;
                    if watching { this.documents.entry(String::new()).or_default().connection(true, None, None); }
                    let changed = this.documents_updated(machines, vec![], window, cx);
                    match listed {
                        Some(v) => this.terminals_listed(v, window, cx),
                        None => this.tend_terminals(false, window, cx),
                    }
                    let titles = this.web_tabs.keys().map(|pane| (pane.clone(), this.browser_title(pane))).collect();
                    if titles != this.browser_titles {
                        this.browser_titles = titles;
                        if !changed { this.publish_model(cx); }
                    }
                    if changed { this.sync(window, cx); }
                    this.fit_hidden_tabs(window, cx);
                    this.flush_documents(refresh, window, cx);
                }).is_err() { break; }
                cx.background_executor().timer(Duration::from_millis(500)).await;
            }
        }));
        w._tasks.push(cx.spawn_in(window, async move |this, cx| {
            // Cores restart (upgrades, crashes) and their programs survive: keep
            // the panes, reconnect, reattach the same terminals.
            loop {
                let Ok(core) = this.update(cx, |this, _| this.core.clone()) else { break };
                core.closed().await;
                tracing::warn!("lost the core; reconnecting");
                crate::telemetry::count("core_lost");
                let mut failures = 0u32;
                let notice = crate::wsl::active().map(|_| mods::new_overlay_id());
                let fresh = loop {
                    let (delay, message) = reconnect_wait(crate::wsl::active(), failures);
                    if failures == 3 && let (Some(message), Some(id)) = (message, notice.as_ref()) {
                        if this.update_in(cx, |this, window, cx| {
                            this.open_overlay(id.clone(), json!({"kind":"toast", "notification":{
                                "title":message, "body":"Herdr will reconnect automatically. Your last layout is kept.", "level":"warning"
                            }}), window, cx);
                        }).is_err() { return; }
                    }
                    cx.background_executor().timer(delay).await;
                    if let Ok(core) = cx.background_executor().spawn(async { Core::connect() }).await {
                        break core;
                    }
                    failures = failures.saturating_add(1);
                };
                if this.update_in(cx, |this, window, cx| {
                    if let Some(id) = &notice { this.close_overlay(id, window, cx); }
                    this.reconnected(fresh, cx);
                }).is_err() {
                    break;
                }
            }
        }));
        Self::note_core(&w.core);
        w.sync(window, cx);
        w.restore_focus(window, cx);
        // The first time the app opens: the frame's welcome (it sets
        // "frame.welcomed" when you start or skip).
        cx.defer_in(window, |this, window, cx| this.open_kept_windows(window, cx));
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
            cx.defer_in(window, |this, window, cx| this.open_whats_new(false, window, cx));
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
        let agents: Vec<&model::Agent> = m.agents.iter().filter(|(a, _)| self.live.contains_key(*a) && m.status(a).is_some()).map(|(_, a)| a).collect();
        crate::telemetry::observe(crate::telemetry::Observation {
            foreground: self.window_active,
            agents_working: agents.iter().filter(|a| a.word.as_deref() == Some("working")).count(),
            agents: agents.iter().map(|a| a.app.clone()).collect(),
            spaces: m.spaces.len(),
            tabs: m.spaces.iter().map(|p| p.tabs.len()).sum(),
            terminals: m.spaces.iter().flat_map(|p| &p.tabs).map(|c| model::addresses(&c.root).len()).sum(),
            layout: self.layout_name.clone(),
            mods: self.visible().1.into_iter().map(|(_, i)| i.name).collect(),
            theme: settings::get().theme.clone(),
            welcome: mods::shared("frame.welcomed").and_then(|v| v.as_str().map(str::to_owned)),
        });
    }

    /// After an update: unseen spotlights. Asked for: the pending range, or this version's notes.
    fn open_whats_new(&mut self, asked: bool, window: &mut Window, cx: &mut Context<Self>) {
        let notes = if asked { crate::update_notes::notes(crate::update::ready().as_deref()) } else { crate::update_notes::spotlights() };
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
                crate::update::set_core(text("version").map(|v| v.trim_start_matches("hc ").to_owned()), text("installed_by"));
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
        let _ = std::fs::write(file(&format!("{what}.error")), format!("{what}.json was not applied: {message}\n"));
    }

    // ---- config files ------------------------------------------------------

    /// Changes settings.json from inside the app (the zoom keys). If the file
    /// is broken mid-edit, the change applies for now without touching it.
    fn write_person(&mut self, change: impl FnOnce(&mut settings::Person), window: &mut Window, cx: &mut Context<Self>) {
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

    fn shown_chrome(&self) -> &Node {
        self.option_projection.as_ref().map_or(&self.chrome, |projection| &projection.tree)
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
            &self.chrome.resolve_options(&self.person.layouts[&self.layout_name]),
            |name| self.folders.get(name).is_some_and(|folder| folder.has_view),
        );
        let previous = self.option_projection.as_ref();
        let next_tree = next.as_ref();
        let effects_changed = crate::layout::Projection::effects_changed(previous, next_tree);
        let changed = effects_changed || next_tree.map(|p| &p.tree) != previous.map(|p| &p.tree);
        if effects_changed {
            // A terminal launched during sync must wait for the next measured context.
            let mut bounds = self.bounds.borrow_mut();
            for tree in [self.shown_chrome(), next.as_ref().map_or(&self.chrome, |p| &p.tree)] {
                for node in tree.walk().into_iter().filter(|node| matches!(node.content(), Some(Content::Context { .. }))) {
                    bounds.remove(&node.id);
                }
            }
            self.hidden_fit = Default::default();
        }
        self.option_projection = next;
        changed
    }

    fn option_binds(&self, id: &str, field: &str) -> bool {
        self.option_projection.as_ref().is_some_and(|projection| projection.binds(id, field))
    }

    /// Runs with the shown layout's look (its root node) at the person's zoom.
    fn apply_look(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.refresh_option_projection();
        // A layout's fonts arrive with its mod: added since the start, they load now.
        if settings::load_home_fonts(cx) {
            mods::note_fonts(cx);
        }
        let s = settings::Settings::compose(&self.person, &self.shown_chrome().look, self.system_dark);
        let problems = s.problems();
        if !problems.is_empty() {
            self.report_layout(&problems.join("; "));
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

    fn read_config(&mut self, cx: &mut Context<Self>) -> (bool, bool) {
        let s_time = mtime(&settings::path());
        let settings_changed = s_time.is_none() || s_time != self.watched.settings;
        if settings_changed {
            let loaded = settings::load_person();
            crate::telemetry::set_setting(settings::telemetry_setting(&loaded));
            if let Some(mode) = settings::updates_setting(&loaded) {
                crate::update::set_mode(mode);
            }
            match loaded {
                Ok(p) => {
                    self.option_projection_dirty = true;
                    self.person = p;
                    let _ = std::fs::remove_file(file("settings.error"));
                }
                Err(e) => self.report("settings", &e),
            }
            self.watched.settings = s_time;
        }
        let k_time = mtime(&crate::keys::path());
        if k_time.is_none() || k_time != self.watched.keys {
            match crate::keys::load(cx) {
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
        let programs_changed = p_time != self.watched.programs;
        if programs_changed {
            match crate::programs::load() {
                Ok(()) => {
                    let _ = std::fs::remove_file(file("programs.error"));
                }
                Err(e) => self.report("programs", &e),
            }
            self.watched.programs = p_time;
        }
        (settings_changed, programs_changed)
    }

    fn reload_config(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (settings_changed, programs_changed) = self.read_config(cx);
        if settings_changed {
            let changed = self.refresh_option_projection();
            self.apply_look(window, cx);
            if changed {
                self.reset_divider_interaction();
                self.sync(window, cx);
            } else if self.publish_layout_options() {
                self.refresh_snapshot_mods(cx);
            }
        }
        if programs_changed {
            self.publish(cx);
        }
    }

    fn load_initial_layout(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<(String, Vec<String>)> {
        let name = mods::shared("layout").and_then(|v| v.as_str().map(str::to_owned)).filter(|n| layout_path(n).exists());
        // A layout whose mods are gone starts on Herdr's instead of a wall of errors.
        let gone = name.as_deref().map(missing_mods).unwrap_or_default();
        self.load_layout(if gone.is_empty() { name.as_deref().unwrap_or("main") } else { "main" });
        // Prepare the look without mounting mods. The first sync uses these
        // options and the saved clicks on the selected layout.
        self.read_config(cx);
        self.apply_look(window, cx);
        name.filter(|_| !gone.is_empty()).map(|name| (name, gone))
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
            let message = format!("layouts/{}.json: {}\n", self.layout_name, skipped.join("; "));
            tracing::warn!("{}", message.trim_end());
            let _ = std::fs::write(path, message);
        }
    }

    fn report_layout(&self, message: &str) {
        let name = &self.layout_name;
        tracing::warn!("layouts/{name}.json not applied: {message}");
        let _ = std::fs::write(file("layout.error"), format!("layouts/{name}.json was not applied: {message}\n"));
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
                let i = names.iter().position(|n| *n == self.layout_name).map_or(0, |i| i + 1);
                match names.get(i % names.len().max(1)) {
                    Some(n) => n.clone(),
                    None => return,
                }
            }
        };
        self.save();
        self.float_drag = None;
        self.float_select = None;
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
        let Ok(text) = std::fs::read_to_string(layout_path(&self.layout_name)) else { return };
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
        let panes: Vec<(String, String)> =
            self.model.tabs().flat_map(|c| c.root.terminals()).filter_map(|n| Some((n.id.clone(), n.terminal()?.to_owned()))).collect();
        self.model.pane_folders.retain(|p, _| panes.iter().any(|(id, _)| id == p));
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
        if edited != self.file_chrome && self.layout_file_ok && !shipped_layouts().contains(&self.layout_name.as_str()) {
            let path = layout_path(&self.layout_name);
            // Someone (an agent) changed the file since we read it: theirs
            // wins; the watcher loads it next.
            let on_disk = std::fs::read_to_string(&path).unwrap_or_default();
            if !self.written_layout.is_empty() && on_disk != self.written_layout {
                tracing::info!("layouts/{}.json changed meanwhile: not overwritten", self.layout_name);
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
            view.preserve_unloaded(saved, |machine| self.documents.get(machine.unwrap_or("")).is_some_and(|s| s.document.is_some()));
        }
        let view = serde_json::to_string_pretty(&view).unwrap_or_default() + "\n";
        if self.documents.values().any(|s| s.document.is_some()) && view != self.written_view && write_atomic(&file("view.json"), &view) {
            self.written_view = view;
        }
    }

    /// What installing layouts kept of the person's own, as toasts.
    fn show_layout_notes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for clone in mods::take_sync_notes() {
            let n = json!({ "title": format!("Your edits are in {clone}"), "body": "Herdr's own layouts and mods can't be changed: clone one to make it yours.", "level": "info", "timeout": 12000 });
            self.open_overlay(mods::new_overlay_id(), json!({ "kind": "toast", "notification": n }), window, cx);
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
        let taken: std::collections::HashSet<String> = n.walk().iter().map(|x| x.id.clone()).collect();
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
        let visit = |n: &Node, terms: &mut Vec<(String, String)>, mods: &mut Vec<(String, Instance)>| match n.content() {
            Some(Content::Terminal { terminal }) => terms.push((n.id.clone(), terminal.clone())),
            Some(Content::Mod { name, props }) => mods.push((n.id.clone(), Instance { name: name.clone(), props: props.clone() })),
            _ => {}
        };
        let stacks = |root: &Node, mods: &mut Vec<(String, Instance)>| {
            for n in visible_nodes(root) {
                if let Kind::Stack { header: Some(h), .. } = &n.kind
                    && let HeaderContent::Mod { name, props } = &h.content
                {
                    mods.push((format!("{}#header", n.id), Instance { name: name.clone(), props: props.clone() }));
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
            for f in n.floating.iter().filter(|f| !f.hidden && !matches!(&f.content, Content::Mod {name, ..} if !self.project_shown(name))) {
                match &f.content {
                    Content::Mod { name, props } => mods.push(float_mod(&f.id, name, props)),
                    Content::Terminal { terminal } => terms.push((floats::slot(&f.id), terminal.clone())),
                    _ => {}
                }
            }
        }
        if self.shows_tab()
            && let Some(c) = self.model.active_tab()
        {
            let header = self.pane_frame().and_then(|f| f.style.header.as_ref()).and_then(|h| match &h.content {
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
        for o in self.shown_overlays() {
            if let Some(inst) = &o.instance {
                mods.push((o.slot.clone(), inst.clone()));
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
        let inst = |name: &String, props: &Value| Instance { name: name.clone(), props: props.clone() };
        for n in self.chrome.walk() {
            if let Some(Content::Mod { name, props }) = n.content() {
                out.insert(n.id.clone(), inst(name, props));
            }
            if let Kind::Stack { header: Some(h), .. } = &n.kind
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
            if let Some(inst) = &o.instance {
                out.insert(o.slot.clone(), inst.clone());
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
        let gone: Vec<_> = self.copies.keys().filter(|s| {
            self.model.tab_of(s).is_none() && !self.overlays.iter().any(|o| o.slot == **s || o.layout.as_ref().is_some_and(|l| l.find(s).is_some()))
        }).cloned().collect();
        for slot in gone {
            self.remove_copy(&slot, window, cx);
        }
    }

    fn remove_copy(&mut self, slot: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(task) = self.close_copy(slot, window, cx) { task.detach(); }
    }

    fn close_copy(&mut self, slot: &str, window: &mut Window, cx: &mut Context<Self>) -> Option<Task<()>> {
        let copy = self.copies.remove(slot)?;
        self.projects.inputs.remove(&projects::InputId::Mod(copy.id));
        let root = copy.root?;
        Some(self.runtime.as_ref()?.close(&root, Instant::now() + Duration::from_millis(250), window, cx))
    }

    pub(crate) fn close_mods_now(&self, deadline: std::time::Instant, window: &mut Window, cx: &mut Context<Self>) {
        let Some(runtime) = &self.runtime else { return };
        mods::final_cleanup(self.core.clone(), deadline, || {
            for root in self.copies.values().filter_map(|copy| copy.root.as_ref()) {
                runtime.close_now(root, deadline, window, cx);
            }
        });
    }

    fn shows_tab(&self) -> bool {
        self.shown_chrome().visible_blocks().iter().any(|n| matches!(n.content(), Some(Content::Context { .. })))
    }

    fn agent_block(&self) -> Option<String> {
        self.shown_chrome().visible_blocks().iter().find(|n| matches!(n.content(), Some(Content::Agent { .. }))).map(|n| n.id.clone())
    }

    fn shows_agent(&self) -> bool {
        self.agent_block().is_some()
    }

    /// The mod listing agents chooses navigation order; model order is the fallback.
    fn agent_order(&self) -> Vec<String> {
        let m = &self.model;
        mods::agent_order(m.all_addresses().into_iter().filter(|a| m.status(a).is_some()).collect())
    }

    /// The agent an agent block shows: the chosen one while it lives, else the
    /// focused pane if it's an agent, else the first agent.
    fn shown_agent(&self) -> Option<String> {
        let focused = self.model.focused_pane().and_then(|p| self.model.address_of(&p));
        self.agent
            .clone()
            .filter(|a| self.live.contains_key(a))
            .or_else(|| focused.filter(|a| self.model.status(a).is_some()))
            .or_else(|| self.agent_order().into_iter().next())
    }

    /// The terminal view showing `addr` in an agent block: its pane's, or the block's own.
    fn agent_view(&self, block: &str, addr: &str) -> Option<&Term> {
        self.model.pane_of(addr).and_then(|p| self.terms.get(&p)).or_else(|| self.terms.get(block).filter(|t| t.address == addr))
    }

    /// What's on screen now, for done-vs-seen.
    fn visible_addresses(&self) -> Vec<String> {
        let (terms, _) = self.visible();
        // A swapped-in terminal is drawn instead of its pane's own.
        let covered: HashSet<&str> = terms.iter().filter_map(|(slot, _)| slot.strip_suffix(SWAP)).collect();
        let mut out: Vec<String> = terms.iter().filter(|(slot, _)| !covered.contains(slot.as_str())).map(|(_, a)| a.clone()).collect();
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
            let parent = self.live.get(&cur).and_then(|r| r.get("parent")).and_then(Value::as_str);
            match parent {
                Some(p) if self.live.contains_key(p) => cur = p.to_owned(),
                _ => break,
            }
        }
        cur
    }

    fn unseen_link_handlers(&self) -> impl Iterator<Item = &String> {
        let eligible = self.runtime.is_some() && self.layout_file_ok && !shipped_layouts().contains(&self.layout_name.as_str());
        self.folders.iter().filter(move |(id, found)| {
            eligible && !found.link_rules.is_empty()
                && !self.failed_link_enrollments.contains(*id)
                && !self.seen.contains(&format!("links:{id}"))
        }).map(|(id, _)| id)
    }

    fn enroll_link_handlers(&mut self) {
        let pending: Vec<_> = self.unseen_link_handlers().cloned().collect();
        if pending.is_empty() || QUITTING.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        let added: Vec<_> = pending.iter().filter(|id| !self.chrome.link_handlers.contains(id)).cloned().collect();
        if !added.is_empty() {
            self.chrome_mut().link_handlers.extend(added.iter().cloned());
            self.save_layout();
        }

        // A write can fail or lose to an external edit. Remove any unsaved
        // additions and retry those IDs when the layout changes or reopens.
        let persisted = std::fs::read_to_string(layout_path(&self.layout_name)).ok()
            .and_then(|text| serde_json::from_str::<Node>(&text).ok())
            .map(|layout| layout.link_handlers)
            .unwrap_or_default();
        self.chrome.link_handlers.retain(|id| !added.contains(id) || persisted.contains(id));
        let seen_before = self.seen.len();
        for id in pending {
            if persisted.contains(&id) {
                self.seen.insert(format!("links:{id}"));
            } else {
                self.failed_link_enrollments.insert(id);
            }
        }
        if self.seen.len() != seen_before {
            write_atomic(&file("seen.json"), &serde_json::to_string(&self.seen).unwrap_or_default());
        }
    }

    fn refresh_link_handlers(&self) {
        *self.link_handlers.borrow_mut() = self.chrome.link_handlers.iter().filter_map(|id| {
            let rules = &self.folders.get(id)?.link_rules;
            (!rules.is_empty()).then(|| (id.clone(), rules.clone()))
        }).collect();
    }

    /// Creates what's visible, drops what isn't, publishes state, saves, focuses.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_with_launch(None, window, cx);
    }

    fn sync_with_launch(&mut self, launch: Option<FreshLaunch<'_>>, window: &mut Window, cx: &mut Context<Self>) {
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
        self.swapped.retain(|p, a| model.address_of(p).is_some() && live.contains_key(a));
        let (mut terms, mods_visible) = self.visible();
        let covered: HashSet<&str> = terms.iter().filter_map(|(slot, _)| slot.strip_suffix(SWAP)).collect();
        let mut displayed: HashSet<String> = terms.iter().filter(|(slot, _)| !covered.contains(slot.as_str())).map(|(slot, _)| slot.clone()).collect();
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
            let dim = |k: &str, d: u64| rec.and_then(|r| r.get(k)).and_then(Value::as_u64).unwrap_or(d) as u16;
            let fresh = launch.as_ref().filter(|l| l.pane == id && l.address == address);
            let size_hint = fresh.and_then(|l| l.size).unwrap_or_else(|| (dim("cols", 120), dim("rows", 40)));
            let view = cx.new(|cx| {
                let mut view = TerminalView::attach_with_mode(self.core.clone(), address.clone(), size_hint, fresh.is_none(), cx);
                if !displayed.contains(&id) {
                    view.blur();
                }
                view
            });
            self.tell_term(&view, &address, cx);
            mods::track_pane_view(id.clone(), &view);
            let (block, addr) = (id.clone(), address.clone());
            let sub = cx.subscribe_in(&view, window, move |this, _, ev: &TerminalEvent, window, cx| match ev {
                TerminalEvent::Peek(address) => this.peek_terminal(address, window, cx),
                TerminalEvent::Link(click) => this.handle_link(&block, &addr, click, window, cx),
                TerminalEvent::TitleChanged => this.publish(cx),
                TerminalEvent::ScrollChanged => {
                    mods::panes_scrolled();
                    this.refresh_snapshot_mods(cx);
                }
                TerminalEvent::SelectionChanged => this.publish_selection(&addr, window, cx),
                TerminalEvent::Ended => this.terminal_ended(&block, window, cx),
                TerminalEvent::ContextMenu(at) => {
                    this.open_menu("pane", json!({ "pane": block.trim_end_matches(SWAP), "terminal": addr }), Some(*at), window, cx)
                }
                TerminalEvent::Notice { title, body } => this.error_notice(title, body, window, cx),
            });
            let focus = view.read(cx).focus_handle().clone();
            if let Some(previous) = self.terms.insert(id, Term { view, address, focus, _sub: sub }) {
                self.publish_selection(&previous.address, window, cx);
            }
        }
        let gone: Vec<String> = self.terms.keys().filter(|id| !want_terms.contains(*id)).cloned().collect();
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
        let gone: Vec<_> = self.copies.iter().filter(|(slot, copy)| owned.get(*slot).is_none_or(|inst| *inst != copy.inst)).map(|(slot, _)| slot.clone()).collect();
        for slot in gone {
            self.remove_copy(&slot, window, cx);
        }
        let want: HashMap<String, Instance> = mods_visible.into_iter().collect();
        for (slot, inst) in want {
            if !self.copies.contains_key(&slot) {
                let copy = self.load(&slot, inst, window, cx);
                if (slot.starts_with("float:") || self.overlays.iter().any(|o| o.slot == slot && o.fit))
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
        let tab_shown = self.shows_tab();
        if pane_changed || (self.tab_shown && !tab_shown) {
            self.remember_project_input(window, cx);
        }
        // A pane focused some other way, or the block leaving, ends it.
        if (pane_changed && self.focused_block != focused) || self.focused_block.as_ref().is_some_and(|b| !self.mod_block_shown(b)) {
            self.focused_block = None;
        }
        // Mod blocks too, so `pane.go` goes back to a mod it came from.
        self.pane_history.retain(|id| {
            self.copies.contains_key(id) || self.model.spaces.iter().any(|s| s.tabs.iter().any(|t| t.root.find(id).is_some()))
        });
        if let Some(id) = self.focused_block.as_ref().or(model_pane.as_ref()) {
            remember_pane(&mut self.pane_history, id);
        }
        self.synced_model_pane = model_pane;
        self.focused_pane = focused.clone();
        let no_dialog = !self.shown_overlays().any(|o| o.kind.modal_keys());
        // The tab shown again (`layout.select` back from another stack child): its
        // focused pane gets the keyboard, which went to the window while it was hidden.
        let revealed = tab_shown && !self.tab_shown;
        self.tab_shown = tab_shown;
        if terminal_block(self.shown_chrome(), focused.as_deref()).is_some() {
            if pane_changed && no_dialog && let Some(f) = focused.as_deref().and_then(|p| self.pane_focus(p, cx)) {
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
                focused.and_then(|p| self.pane_focus(&p, cx)).unwrap_or_else(|| self.focus.clone()).focus(window, cx);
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
        let looking: HashSet<String> = if self.window_active { self.visible_addresses().into_iter().collect() } else { HashSet::new() };
        self.looked.retain(|a, _| looking.contains(a));
        let mut changed = false;
        for addr in looking {
            let Some(a) = self.model.agents.get(&addr) else { continue };
            let turn = a.turn;
            if a.word.is_none() || !self.live.contains_key(&addr) || self.looked.get(&addr) == Some(&turn) {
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
                let params = json!({ "terminal": addr, "labels": { "herdr.seen": turn.to_string() } });
                let Err(e) = cx.background_executor().spawn(async move { core.call("terminal.label", params) }).await else { return };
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
        let dialog = self.shown_overlays().rev().find(|o| o.kind.modal_keys()).map(|o| o.focus.clone());
        // A dialog whose mod already focused something inside it (its input) keeps that:
        // handing the keyboard to the frame would leave typing with nowhere to go.
        if dialog.as_ref().is_some_and(|d| d.contains_focused(window, cx)) {
            return;
        }
        // An explicit handoff ends the mod block's turn with the keyboard.
        if dialog.is_none() && window.focus_was_yielded() {
            self.focused_block = None;
        }
        // A mod block holding the keyboard gets it back (a popup over it closed).
        if dialog.is_none() && self.focused_block.as_ref().is_some_and(|b| self.mod_block_shown(b)) {
            self.focus.focus(window, cx);
            return self.hand_keyboard();
        }
        let shown = if terminal_block(self.shown_chrome(), self.focused_pane.as_deref()).is_some() {
            self.focused_pane.as_deref().and_then(|p| self.pane_focus(p, cx))
        } else if let Some(block) = self.agent_block() {
            self.shown_agent().and_then(|a| self.agent_view(&block, &a)).map(|t| t.focus.clone())
        } else if self.shows_tab() {
            self.model.focused_pane().and_then(|p| self.pane_focus(&p, cx))
        } else {
            None
        };
        dialog.or(shown).unwrap_or_else(|| self.focus.clone()).focus(window, cx);
    }

    /// The terminal view a pane shows: the swapped-in one, else its own.
    fn pane_term(&self, pane: &str) -> Option<&Term> {
        self.swapped.get(pane).and_then(|_| self.terms.get(&format!("{pane}{SWAP}"))).or_else(|| self.terms.get(pane))
    }

    /// Key path for `terminal.copy`. Copies and clears when there is a selection.
    /// Returns whether it copied. False means the key should reach the program.
    fn copy_key(&mut self, window: &Window, cx: &mut Context<Self>) -> bool {
        let Some(t) = self.focused_terminal(window, cx) else { return true };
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
        self.terms.values().find(|t| t.view.read(cx).owns_keyboard_focus(window, cx))
            .or_else(|| self.focused_pane.as_deref().and_then(|p| self.pane_term(p)))
            .or_else(|| self.model.focused_pane().and_then(|p| self.pane_term(&p)))
    }

    fn shown_terminal_view(&self, address: &str, window: &Window, cx: &App) -> Result<Entity<TerminalView>, String> {
        if !self.live.contains_key(address) {
            return Err(format!("no running terminal {address:?}"));
        }

        let own_pane = self.model.pane_of(address);
        // The view the person sees wins over a hidden one, such as a peek over its own tab's pane.
        let best = self.terms.iter().filter(|(_, t)| t.address == address).max_by_key(|(pane, t)| {
            let view = t.view.read(cx);
            (view.owns_keyboard_focus(window, cx), view.on_screen_this_frame(), own_pane.as_deref() == Some(pane.as_str()))
        });
        best.map(|(_, t)| t.view.clone()).ok_or_else(|| format!("terminal {address:?} is running but not shown in this window, so it has no view"))
    }

    fn publish_selection(&self, address: &str, window: &Window, cx: &mut Context<Self>) {
        let selection = self.shown_terminal_view(address, window, cx).ok().and_then(|view| view.read(cx).selection());
        let changed = mods::publish_selection(address, json!(selection));
        self.publish_focused_selection(window, cx);
        if changed {
            self.refresh_snapshot_mods(cx);
        }
    }

    fn publish_focused_selection(&self, window: &Window, cx: &mut Context<Self>) {
        let selection = self.focused_terminal(window, cx).and_then(|t| t.view.read(cx).selection());
        if mods::publish_focused_selection(json!(selection)) {
            self.refresh_snapshot_mods(cx);
        }
    }

    fn scroll_terminal(&self, args: &Value, window: &Window, cx: &mut Context<Self>) -> Result<(), String> {
        let target = scroll_target(args)?;

        let view = match Self::owned(args, "terminal") {
            Some(address) => self.shown_terminal_view(&address, window, cx)?,
            None => self.focused_terminal(window, cx).map(|t| t.view.clone()).ok_or("no focused terminal to scroll")?,
        };

        view.update(cx, |view, cx| view.scroll_history(target, cx));
        Ok(())
    }

    /// Gives the focused pane the keyboard, unless something other than the
    /// window holds it: a dialog, a mod block, an input.
    fn refocus_pane(&self, window: &mut Window, cx: &mut App) {
        let dialog = self.shown_overlays().any(|o| o.kind.modal_keys());
        let window_holds_keys = window.focused(cx).is_none() || self.focus.is_focused(window);
        if dialog || self.focused_block.is_some() || !window_holds_keys {
            return;
        }
        if let Some(f) = self.focused_pane.as_ref().and_then(|p| self.pane_focus(p, cx)) {
            f.focus(window, cx);
        }
    }

    fn pane_focus(&self, pane: &str, cx: &App) -> Option<FocusHandle> {
        self.pane_term(pane).map(|t| t.view.read(cx).focus_target(cx)).or_else(|| self.web_pane_focus.get(pane).cloned())
    }

    fn view_mod(&self, name: &str) -> Option<&Found> {
        self.folders.get(name).or_else(|| self.project_folder(name)).filter(|folder| folder.has_view)
    }

    fn load(&self, slot: &str, inst: Instance, window: &mut Window, cx: &mut Context<Self>) -> Copy {
        let project_pane = (self.project_folder(&inst.name).is_some() && self.model.tab_of(slot).is_some()
            || self.overlays.iter().any(|o| o.project.is_some() && (o.slot == slot || o.layout.as_ref().is_some_and(|l| l.find(slot).is_some()))))
            .then(|| cx.focus_handle());
        let mut copy = Copy { inst, id: 0, root: None, project_pane, _watch: None, error: None };
        let (Some(runtime), Some(folder)) = (&self.runtime, self.view_mod(&copy.inst.name)) else {
            copy.error = Some(format!("no mod folder ~/.config/herdr-app/mods/{}", copy.inst.name));
            return copy;
        };
        let project = copy.inst.props.get("overlay").and_then(Value::as_str)
            .and_then(|id| self.overlays.iter().find(|o| o.id == id)).and_then(|o| o.project.clone())
            .or_else(|| self.project_owner(&copy.inst.name));
        copy.id = mods::prepare_load(&copy.inst, project);
        self.mod_stamps.borrow_mut().entry(copy.inst.name.clone()).or_insert_with(|| crate::files::mod_stamp(&folder.dir));
        match runtime.try_load(&folder.dir, window, cx) {
            Ok(root) => {
                if self.file_events.is_none() {
                    copy._watch = runtime.watch(&root, window, cx).map_err(|e| tracing::warn!("{}: no hot reload: {e:#}", copy.inst.name)).ok();
                }
                copy.root = Some(root);
            }
            Err(e) => {
                tracing::warn!("mod {} failed to load: {e:#}", copy.inst.name);
                copy.error = Some(format!("{e:#}"));
                if !self.restarting_mods && (out_of_memory(&e) || runtime.memory_share() >= RESTART_MODS_AT) {
                    // Finish mounting before retrying all copies. Other failures on
                    // this VM must not restart the replacement again.
                    let failed = Rc::downgrade(runtime);
                    let name = copy.inst.name.clone();
                    cx.defer_in(window, move |this, window, cx| {
                        if failed.upgrade().is_some_and(|failed| this.runtime.as_ref().is_some_and(|current| Rc::ptr_eq(&failed, current))) {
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

    fn refresh_mods_matching(&self, changed: impl Fn(u64) -> bool, mut window: Option<&mut Window>, cx: &mut Context<Self>) {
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
        program_of(rec.and_then(|r| r.get("report")).unwrap_or(&Value::Null), rec.and_then(running_argv))
    }

    fn publish_layout_options(&self) -> bool {
        let values = self.chrome.resolve_options(&self.person.layouts[&self.layout_name]);
        let unavailable = self.option_projection.as_ref().map_or_else(|| json!({}), |p| p.unavailable.clone());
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
        if !self.pending_launches.is_empty() {
            self.track_launch_view();
        }
        self.sync_terminal_padding(cx);
        let m = &self.model;
        let home = home();
        let spaces: Vec<Value> = m
            .spaces
            .iter()
            .enumerate()
            .map(|(i, p)| {
                // The branch of the terminal the space shows first.
                let first = p.active_tab().and_then(|c| c.focused_pane()).and_then(|pane| m.address_of(&pane));
                let branch = first.and_then(|a| m.folder_info.get(&a)).and_then(|f| f.branch.clone());
                model::space_json(m, p, i, branch.as_deref(), &home)
            })
            .collect();
        // A window's terminal with the keyboard first, then a layout terminal block.
        let block = overlay_terminal_block(&self.overlays, self.window_terminal.as_deref())
            .or_else(|| terminal_block(self.shown_chrome(), self.focused_pane.as_deref()));
        let focused_pane = if block.is_some() { None } else { m.focused_pane() };
        let mut agents = Vec::new();
        let mut panes = Vec::new();
        for pr in &m.spaces {
            for (ci, ctx) in pr.tabs.iter().enumerate() {
                for p in ctx.root.panes() {
                    let focused = m.active.as_deref() == Some(pr.id.as_str()) && focused_pane.as_deref() == Some(p.id.as_str());
                    let zoomed = ctx.zoomed.as_deref() == Some(p.id.as_str());
                    // A web pane: a browser, no terminal; give its tab a globe icon.
                    if let Some(Content::Web { url }) = p.content() {
                        panes.push(json!({ "pane": p.id, "terminal": null, "web": url, "tab": ctx.id, "title": self.browser_title(&p.id), "name": p.title,
                            "program": { "icon": "icons/globe.svg", "tint": true },
                            "focused": focused, "zoomed": zoomed, "movable": self.pane_movable(&p.id) }));
                        continue;
                    }
                    // A mod pane: what it shows, no terminal.
                    if let Some(Content::Mod { name, .. }) = p.content() {
                        panes.push(json!({ "pane": p.id, "terminal": null, "mod": name, "tab": ctx.id, "title": name, "name": p.title, "focused": focused, "zoomed": zoomed, "movable": self.pane_movable(&p.id) }));
                        continue;
                    }
                    let Some(addr) = p.terminal() else { continue };
                    let a = m.agents.get(addr);
                    let title = self.terms.get(&p.id).map(|t| t.view.read(cx).title.clone()).or_else(|| {
                        self.live.get(addr).and_then(|r| r.get("title")).and_then(Value::as_str).map(str::to_owned)
                    });
                    panes.push(json!({
                        "pane": p.id, "terminal": addr, "tab": ctx.id, "title": title.clone().unwrap_or_default(), "name": p.title,
                        "cwd": self.cwds.get(addr), "branch": m.folder_info.get(addr).and_then(|f| f.branch.clone()),
                        "status": m.status(addr), "app": a.and_then(|a| a.app.clone()), "program": self.program(addr),
                        "focused": focused, "zoomed": zoomed, "movable": self.pane_movable(&p.id),
                    }));
                    let Some(status) = m.status(addr) else { continue };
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
        let machines = self.documents.iter().map(|(name, slot)| json!({
            "name": (!name.is_empty()).then_some(name), "layout": slot.layout(),
        })).collect();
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
                let Some(p) = self.live.get(&cur).and_then(|r| r.get("parent")).and_then(Value::as_str) else { break };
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
                let Err(e) = cx.background_executor().spawn(async move { core.call("terminal.label", params) }).await else { return };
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
        if self.draining || !self.documents_watching { return; }
        let generation = self.core_generation;
        for (machine, slot) in &mut self.documents {
            slot.dirty |= refresh;
            if !slot.ready() { continue; }
            let doc = crate::mirror::Document::capture(&self.model, (!machine.is_empty()).then_some(machine.as_str()));
            let write = (self.drag.is_none() && slot.available && slot.document.as_ref() != Some(&doc)).then_some(doc);
            if write.is_none() && slot.available && !slot.dirty { continue; }
            let (tx, rx) = std::sync::mpsc::channel();
            slot.pending = Some(rx);
            slot.dirty = false;
            let work = crate::mirror_sync::Work { machine: machine.clone(), version: slot.version, write };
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
                    if generation != this.core_generation || this.draining { return; }
                    let result = this.documents.get_mut(&machine).and_then(|s| s.pending.take()).and_then(|rx| rx.try_recv().ok());
                    if let Some(result) = result
                        && this.documents_updated(None, vec![(machine, result)], window, cx) { this.sync(window, cx); }
                });
            }).detach();
        }
    }

    fn layout_notice(&mut self, title: &str, body: &str, window: &mut Window, cx: &mut Context<Self>) {
        let spec = json!({"kind":"toast", "notification":{"title":title,"body":body,"level":"info"}});
        self.open_overlay(mods::new_overlay_id(), spec, window, cx);
    }

    /// Finish the accepted edit and any newer projection before the window goes.
    pub fn drain_documents(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.draining { return; }
        self.save();
        self.draining = true;
        QUITTING.store(true, std::sync::atomic::Ordering::SeqCst);
        while let Some(address) = self.pending_terminals.keys().next().cloned() {
            let pending = self.pending_terminals.remove(&address).unwrap();
            let timeout = Duration::from_secs(if address.contains('/') { 2 } else { 10 });
            let result = pending.reply.recv_timeout(timeout).unwrap_or_else(|e| Err(format!("terminal change did not finish before quit: {e}")));
            self.apply_terminal_change(address, pending.change, result, window, cx);
        }
        let machines = self.documents.keys().cloned().collect::<Vec<_>>();
        for machine in machines {
            let timeout = Duration::from_secs(if machine.is_empty() { 10 } else { 2 });
            let deadline = Instant::now() + timeout;
            let pending = self.documents.get_mut(&machine).and_then(|s| s.pending.take());
            if let Some(pending) = pending {
                match pending.recv_timeout(timeout) {
                    Ok(result) => { self.documents_updated(None, vec![(machine.clone(), result)], window, cx); }
                    Err(e) => {
                        tracing::error!("layout on {machine:?} could not finish saving before quit: {e}");
                        continue;
                    }
                }
            }
            let slot = &self.documents[&machine];
            let doc = crate::mirror::Document::capture(&self.model, (!machine.is_empty()).then_some(machine.as_str()));
            if slot.document.as_ref() == Some(&doc) { continue; }
            if !slot.available {
                tracing::error!("layout on {machine:?} could not save before quit: {}", slot.error.as_deref().unwrap_or("machine unavailable"));
                continue;
            }
            let work = crate::mirror_sync::Work { machine: machine.clone(), version: slot.version, write: Some(doc) };
            let result = crate::mirror_sync::round_timeout(&self.core, work, deadline.saturating_duration_since(Instant::now()));
            self.documents_updated(None, vec![result], window, cx);
        }
        self.save_view();
    }

    fn documents_updated(&mut self, machines: Option<Value>, results: Vec<(String, crate::mirror_sync::Outcome)>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        use crate::mirror_sync::Outcome;
        let mut changed = false;
        // The listing every 500 ms brings the machines alone: redraw only when
        // one's state moved, or the whole window draws twice a second for nothing.
        let shown = |d: &std::collections::BTreeMap<String, crate::mirror_sync::Slot>| {
            d.iter().map(|(m, s)| (m.clone(), s.connected, s.available, s.blocked, s.error.clone(), s.layout())).collect::<Vec<_>>()
        };
        let (listing, was) = (results.is_empty(), shown(&self.documents));
        for (machine, result) in results {
            let Some(slot) = self.documents.get_mut(&machine) else { continue };
            let first = slot.document.is_none();
            slot.read_attempted = true;
            let (document, version, replace, conflict) = match result {
                Outcome::Read(d, v) => {
                    let replace = !slot.available || slot.version != v || slot.document.is_none();
                    let projection = crate::mirror::Document::capture(&self.model, (!machine.is_empty()).then_some(machine.as_str()));
                    let unsent = slot.document.as_ref().is_some_and(|old| old != &projection);
                    let conflict = replace && unsent && projection != d;
                    (d, v, replace, conflict)
                }
                Outcome::Written(d, v) => (d, v, false, false),
                Outcome::Conflict(d, v) => {
                    let projection = crate::mirror::Document::capture(&self.model, (!machine.is_empty()).then_some(machine.as_str()));
                    let conflict = projection != d;
                    (d, v, true, conflict)
                }
                error @ (Outcome::Unavailable(_) | Outcome::Undecodable(_) | Outcome::Blocked(_)) => {
                    let blocked = !matches!(&error, Outcome::Unavailable(_));
                    let error = match error {
                        Outcome::Unavailable(e) | Outcome::Undecodable(e) | Outcome::Blocked(e) => e,
                        _ => unreachable!(),
                    };
                    let notify = slot.connected && blocked && slot.notified_error.as_ref() != Some(&error);
                    slot.available = false;
                    slot.blocked = blocked;
                    if slot.connected || slot.error.is_none() { slot.error = Some(error.clone()); }
                    if notify {
                        tracing::warn!("layout on {machine:?} unavailable: {error}");
                        slot.notified_error = Some(error.clone());
                        self.layout_notice("Layout unavailable", &format!("{}: {error}", if machine.is_empty() { "This machine" } else { &machine }), window, cx);
                    }
                    continue;
                }
            };
            slot.version = version;
            slot.available = slot.connected;
            slot.blocked = false;
            if slot.connected { slot.error = None; slot.notified_error = None; }
            slot.document = Some(document.clone());
            if replace {
                let on = (!machine.is_empty()).then_some(machine.as_str());
                document.replace(&mut self.model, on);
                if first && let Some(view) = &self.initial_view { view.apply_machine(&mut self.model, on); }
                changed = true;
            }
            if conflict {
                self.layout_notice("Layout changed elsewhere", "The other screen's layout is shown.", window, cx);
            }
        }
        if let Some(machines) = machines {
            // Temporary machines are agents' short-lived sandboxes: the app leaves them out.
            let kept = || machines["machines"].as_array().into_iter().flatten().filter(|m| m["temporary"] != true);
            let states = kept().filter_map(|m| Some((m["name"].as_str()?, m["state"].as_str()?))).collect::<HashMap<_, _>>();
            for machine in kept() {
                let Some(name) = machine["name"].as_str() else { continue };
                let state = machine["state"].as_str().unwrap_or("unavailable");
                let reason = (state != "connected").then(|| machine["why"].as_str().map(str::to_owned).unwrap_or_else(|| match state {
                    "needs_update" => format!("{name} needs a core update; run hc machine update {name}"),
                    "needs_login" => format!("{name} needs login; run hc machine login {name}"),
                    _ => format!("{name} is {state}"),
                }));
                let slot = self.documents.entry(name.to_owned()).or_default();
                slot.connection(state == "connected", machine["since_ms"].as_u64(), reason);
                slot.legacy_child_lifetime = crate::hc::legacy_child_lifetime(&machine["version"]);
            }
            if self.model.spaces.iter().any(|s| s.machine.as_deref().is_some_and(|m| !states.contains_key(m))) {
                let mut view = crate::mirror::View::capture(&self.model);
                if let Some(saved) = &self.initial_view {
                    view.preserve_unloaded(saved, |m| self.documents.get(m.unwrap_or("")).is_some_and(|s| s.document.is_some()));
                }
                self.initial_view = Some(view);
            }
            self.documents.retain(|m, _| m.is_empty() || states.contains_key(m.as_str()));
            let before = self.model.spaces.len();
            self.model.spaces.retain(|s| s.machine.as_deref().is_none_or(|m| states.contains_key(m)));
            changed |= before != self.model.spaces.len();
        }
        if !listing || changed || shown(&self.documents) != was {
            self.publish(cx);
            cx.notify();
        }
        changed
    }

    // ---- core facts --------------------------------------------------------

    fn handle_link(&mut self, block: &str, address: &str, click: &crate::links::Click, window: &mut Window, cx: &mut Context<Self>) {
        let pane = block.strip_suffix(SWAP).unwrap_or(block);
        let tab = self.model.tab_of(pane);
        let space = self.model.space_of(pane).or_else(|| self.model.active_space());
        let source = json!({
            "terminal": address,
            "machine": address.split_once('/').map(|(machine, _)| machine),
            "cwd": self.cwds.get(address),
            "pane": tab.map(|_| pane),
            "tab": tab.or_else(|| self.model.active_tab()).map(|t| &t.id),
            "space": space.map(|s| &s.id),
        });
        let handlers: Vec<_> = click.handlers.iter().map(|(id, link)| {
            (id.clone(), (self.folders.get(id).map(|f| f.dir.clone()), link.clone()))
        }).collect();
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
                    let call = call.map_err(|e| e.to_string())?.map_err(|e| format!("{e:#}"))?;
                    call.await.map_err(|e| format!("{e:#}"))
                }
            }).await;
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
                        this.error_notice(&format!("Link handler {name} failed"), &error, window, cx);
                        this.link_errors.insert(name, error);
                    }
                }
            });
        });
        self.link_tasks.insert(id, task);
    }

    fn tell_term(&self, view: &Entity<TerminalView>, addr: &str, cx: &mut Context<Self>) {
        let cwd = self.cwds.get(addr).map(std::path::PathBuf::from);
        let record = self.live.get(addr);
        let to_program = record.and_then(|r| r.pointer("/labels/herdr.right-click")).and_then(Value::as_str) == Some("program");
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
            let Some(obj) = t.as_object_mut() else { continue };
            let report = obj.remove("status").unwrap_or(Value::Null);
            let word = crate::hc::status_word(&report).clone();
            obj.insert("status".into(), word);
            obj.insert("program".into(), program_of(&report, running_argv(obj)));
            obj.insert("report".into(), report);
            // As the panes show it: a spinning title would change every listing.
            if let Some(title) = obj.get("title").and_then(Value::as_str).map(|t| crate::terminal::shown_title(t).into_owned()) {
                obj.insert("title".into(), title.into());
            }
            if let Some(a) = obj.get("address").and_then(Value::as_str) {
                live.insert(a.to_owned(), Value::Object(obj.clone()));
            }
            obj.remove(crate::hc::AGENT_SINCE);
        }
        self.live = live;
        self.closing_terminals.retain(|addr, completed| !*completed || self.live.contains_key(addr));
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
            let app = rec.get("report").and_then(|r| r.get("app")).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned);
            let looking = visible.contains(addr) && self.window_active;
            let prev = self.model.agents.get(addr).and_then(|a| a.word.clone());
            let child = rec.get("parent").and_then(Value::as_str).is_some_and(|p| !p.is_empty());
            if let Some(alert) = self.model.alert_for(addr, child, prev.as_deref(), word.as_deref(), looking) {
                alerts.push((addr.clone(), alert, looking));
            }
            changed |= self.model.set_word(addr, word, app, looking);
            let turn = rec.get("turn").and_then(Value::as_u64).unwrap_or(0);
            let label = rec.pointer("/labels/herdr.seen").and_then(Value::as_str).and_then(|s| s.parse::<u64>().ok());
            changed |= self.model.set_turn(addr, turn, label.max(self.written_seen.get(addr).copied()));
        }
        self.written_seen.retain(|a, _| self.live.contains_key(a));
        changed |= self.share_seen(cx);
        // Changes already made before Herdr started aren't news.
        if self.listed_once {
            for (addr, alert, looking) in alerts {
                self.alert(&addr, alert, looking, window, cx);
            }
        }
        self.track_folders(window, cx);
        for t in self.terms.values() {
            if self.live.get(&t.address).is_some_and(|r| r["pid"].as_u64().is_some()) {
                t.view.update(cx, |v, cx| v.reattach_if_needed(self.core.clone(), cx));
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

    /// Plays the attention sound and, unless the person is looking at that agent,
    /// posts a notification they can click to go there.
    fn alert(&mut self, addr: &str, alert: model::Alert, looking: bool, window: &mut Window, cx: &mut Context<Self>) {
        if settings::get().sounds.enabled {
            crate::sound::play(if alert == model::Alert::Blocked { "blocked" } else { "done" });
        }
        // Needing the person brings a settled tab back.
        if let Some(ctx) = self.model.pane_of(&self.root_agent(addr)).and_then(|p| self.model.tab_of(&p)).map(|c| c.id.clone())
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
            .and_then(|r| r.get("name").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned))
            .or_else(|| app.as_deref().map(crate::programs::name))
            .unwrap_or_else(|| "An agent".into());
        // A sub-agent lives where its top agent does.
        let home = self.root_agent(addr);
        let place = self.model.pane_of(&home).and_then(|pane| {
            let (p, c) = (self.model.space_of(&pane)?, self.model.tab_of(&pane)?);
            Some(format!("{} / {}", self.model.space_name(p, &self::home()), Model::tab_name(p, c)))
        });
        let (title, level) = match alert {
            model::Alert::Blocked => (format!("{name} needs you"), "error"),
            model::Alert::Done => (format!("{name} finished"), "info"),
        };
        let notification = json!({
            "title": title, "body": place, "level": level,
            "action": { "name": "agent.focus", "args": { "terminal": addr } },
        });
        self.open_overlay(mods::new_overlay_id(), json!({ "kind": "toast", "notification": notification }), window, cx);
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
        let missing = self.model.tabs().flat_map(|c| c.root.terminals()).chain(self.chrome.terminals())
            .filter_map(|n| n.terminal().filter(|a| !self.live.contains_key(*a) && !self.just_born(a)).map(|a| (n.id.clone(), a.to_owned())))
            .collect::<Vec<_>>();
        if !missing.is_empty() && !self.checking_closed {
            self.check_closed(missing, window, cx);
        }
        let mut orphans = BTreeMap::<String, Vec<Adoption>>::new();
        for (addr, record) in &self.live {
            let machine = addr.split_once('/').map(|(m, _)| m);
            let key = machine.unwrap_or("");
            if self.checking_adoptions.contains(key)
                || self.launch_pending(record)
                || !self.documents.get(key).is_some_and(|s| s.available)
                || self.model.pane_of(addr).is_some()
                || self.changing_terminals.contains(addr)
                || self.closing_terminals.contains_key(addr)
            {
                continue;
            }
            let Some(space) = record.pointer("/labels/herdr.space").and_then(Value::as_str).filter(|s| !s.is_empty()) else { continue; };
            let tab = record.pointer("/labels/herdr.tab").and_then(Value::as_str).filter(|s| !s.is_empty());
            orphans.entry(key.to_owned()).or_default().push((
                addr.clone(), crate::mirror::qualify(space, machine), tab.map(|t| crate::mirror::qualify(t, machine)),
            ));
        }
        for (machine, orphans) in orphans {
            self.start_adoptions(machine, orphans, window, cx);
        }
        false
    }

    fn start_adoptions(&mut self, machine: String, orphans: Vec<Adoption>, window: &mut Window, cx: &mut Context<Self>) {
        self.checking_adoptions.insert(machine.clone());
        let generation = self.core_generation;
        let mut checks = Vec::with_capacity(orphans.len());
        for (addr, space, tab) in orphans {
            self.changing_terminals.insert(addr.clone());
            let core = self.core.clone();
            checks.push(cx.background_executor().spawn(async move {
                let ready = (|| {
                    let record = core.call("terminal.get", json!({"terminal":addr}))?;
                    let machine = addr.split_once('/').map(|(m, _)| m);
                    if !adoptable(&record, &space, tab.as_deref(), machine) { return Ok(false); }
                    if record["keep"].as_bool() != Some(true) {
                        core.call("terminal.keep", json!({"terminal":addr,"keep":true}))?;
                    }
                    anyhow::Ok(true)
                })();
                ((addr, space, tab), matches!(ready, Ok(true)))
            }));
        }
        cx.spawn_in(window, async move |this, cx| {
            let mut checked = Vec::with_capacity(checks.len());
            for check in checks {
                checked.push(check.await);
            }
            let _ = this.update_in(cx, |this, window, cx| {
                this.checking_adoptions.remove(&machine);
                for ((addr, _, _), _) in &checked {
                    this.changing_terminals.remove(addr);
                }
                let on = (!machine.is_empty()).then_some(machine.as_str());
                if generation != this.core_generation || this.draining || this.require_document(on).is_err() { return; }
                let verified = checked.into_iter().filter_map(|((addr, space, tab), ready)| {
                    (ready && this.model.pane_of(&addr).is_none()
                        && this.live.get(&addr).is_some_and(|r| !this.launch_pending(r) && adoptable(r, &space, tab.as_deref(), on)))
                        .then_some((addr, space, tab))
                }).collect::<Vec<_>>();
                if !verified.is_empty() {
                    this.adopt(verified);
                    this.sync(window, cx);
                    this.flush_documents(false, window, cx);
                }
            });
        }).detach();
    }

    fn adopt(&mut self, verified: Vec<Adoption>) {
        adopt_layouts(&mut self.model, verified, |addr| {
            // Its live folder may not be read yet: the core's record has it.
            let rec = self.live.get(addr);
            self.cwds
                .get(addr)
                .cloned()
                .or_else(|| rec.and_then(|r| r.get("foreground").and_then(|f| f.get("cwd")).or_else(|| r.get("cwd"))).and_then(Value::as_str).map(str::to_owned))
                .unwrap_or_else(|| mods::home().to_string_lossy().into_owned())
        });
    }

    /// Reads each terminal's live folder, and its repo and branch for mods.
    fn track_folders(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
                // (a pid on another machine or inside WSL means nothing here)
                .or_else(|| rec.get("pid").and_then(Value::as_u64).filter(|_| !addr.contains('/') && crate::wsl::active().is_none()).and_then(crate::process_cwd::read).map(|p| p.to_string_lossy().into_owned()))
                .or_else(|| rec.get("cwd").and_then(Value::as_str).map(str::to_owned));
            let Some(cwd) = cwd else { continue };
            let busy = busy(rec);
            let last = self.folders_checked.get_mut(addr);
            if recheck(last.as_deref(), &cwd, busy, self.window_active) {
                moved |= self.cwds.get(addr) != Some(&cwd);
                self.cwds.insert(addr.clone(), cwd.clone());
                let repo = last.as_ref().is_none_or(|l| l.cwd != cwd || l.repo); // until git says otherwise
                self.folders_checked.insert(addr.clone(), FolderCheck { at: Instant::now(), cwd: cwd.clone(), busy, repo });
                // Another machine's terminal (`vps/t7`): git runs there.
                todo.entry((addr.split_once('/').map(|(m, _)| m.to_owned()), cwd)).or_insert_with(Vec::new).push(addr.clone());
            } else if let Some(last) = last {
                last.busy = busy;
            }
        }
        self.folders_checked.retain(|a, _| self.live.contains_key(a));
        // Refresh unnamed spaces when a terminal moves.
        if moved {
            self.save();
        }
        let check = self.focused_terminal(window, cx).is_some_and(|t| todo.values().any(|addrs| addrs.contains(&t.address)));
        self.track_projects(window, cx, check);
        // Once per machine and folder, however many terminals are there.
        for ((on, cwd), addrs) in todo {
            let home = home.clone();
            cx.spawn(async move |this, cx| {
                let asked = cwd.clone();
                let (info, repo) = cx.background_executor().spawn(async move { folder_info(&asked, &home, on.as_deref()) }).await;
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
        if let Some(o) = self.overlays.iter().find(|o| o.layout.as_ref().is_some_and(|l| l.find(block).is_some())) {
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
            if closed && self.chrome.find(block).and_then(Node::terminal) == Some(t.address.as_str()) {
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

    fn notify_launch_failure(&mut self, address: &str, window: &mut Window, cx: &mut Context<Self>) {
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
        let here = p.and_then(|p| p.active_tab()).and_then(|c| c.focused_pane()).and_then(|f| self.model.address_of(&f)).and_then(|a| self.cwds.get(&a).cloned());
        here.or_else(|| p.map(|p| p.folder.clone())).unwrap_or_else(home)
    }

    /// The machine a space's terminals run on, None for this one.
    fn require_document(&self, machine: Option<&str>) -> Result<(), String> {
        match self.documents.get(machine.unwrap_or("")) {
            Some(slot) if slot.available => Ok(()),
            Some(slot) => Err(slot.error.clone().unwrap_or_else(|| "This machine's layout is unavailable. Try again when it reconnects.".into())),
            None => Err(match machine {
                Some(m) => format!("Herdr has no machine called {m}. See hc machine ls; machines added with --temp stay out of Herdr."),
                None => "This machine's layout is unavailable. Try again when it reconnects.".into(),
            }),
        }
    }

    fn machine_of(&self, space: &str) -> Option<String> {
        self.model.space(space).and_then(|p| p.machine.clone())
    }

    fn track_launch_view(&mut self) {
        let view = LaunchView {
            space: self.model.active.clone(),
            tab: self.model.active_tab().map(|tab| tab.id.clone()),
            pane: self.focused_pane.clone(),
            block: self.focused_block.clone(),
        };
        if view != self.launch_view {
            self.launch_view = view;
            self.navigation_revision += 1;
        }
    }

    fn launch_pending(&self, record: &Value) -> bool {
        record.pointer("/labels/herdr.launch").and_then(Value::as_str)
            .is_some_and(|id| self.pending_launches.contains(id))
    }

    fn start_launch(&mut self, launch: TerminalLaunch, name: &str, reply: Option<std::sync::mpsc::Sender<Value>>, window: &mut Window, cx: &mut Context<Self>) {
        self.track_launch_view();
        if launch.focus {
            self.navigation_revision += 1;
        }
        let revision = self.navigation_revision;
        let generation = self.core_generation;
        let core = self.core.clone();
        let display = crate::terminal::initial_display(window);
        let name = name.to_owned();
        self.pending_launches.insert(launch.pane.clone());
        let job = cx.background_executor().spawn(async move {
            let on = launch.machine.as_deref();
            let argv = launch.argv.as_deref().unwrap_or_default();
            let labels = json!({
                "herdr.space": crate::mirror::local(&launch.space, on),
                "herdr.tab": crate::mirror::local(&launch.tab, on),
                "herdr.seen": "0",
                "herdr.launch": launch.pane,
            });
            let result = run_following_folder(launch.cwd.clone(), launch.follow, on, |cwd| {
                let run = |argv, cwd| core.run(argv, cwd, labels.clone(), on, launch.size, display.clone());
                match run(argv.to_vec(), cwd.clone()) {
                    // A machine without sh may have PowerShell instead.
                    Err(e) if on.is_some() && argv.first().map(String::as_str) == Some("sh")
                        && crate::hc::error_kind(&e) == Some("spawn_failed")
                        && format!("{e:#}").contains("not found") =>
                    {
                        run(Self::powershell_argv(argv), cwd)
                    }
                    result => result,
                }
            }).map_err(|e| format!("cannot start a terminal: {e:#}"));
            (launch, result)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (launch, result) = job.await;
            let result = this.update_in(cx, |this, window, cx| {
                this.pending_launches.remove(&launch.pane);
                let result = result.and_then(|(address, cwd)| {
                    let fresh = FreshLaunch { pane: launch.pane.clone(), address: &address, size: launch.size };
                    let committed = if generation != this.core_generation || this.draining {
                        Err("the core connection changed during launch".into())
                    } else {
                        this.track_launch_view();
                        this.commit_launch(launch, &address, cwd, revision == this.navigation_revision)
                    };
                    match committed {
                        Ok(value) => {
                            this.sync_with_launch(Some(fresh), window, cx);
                            this.flush_documents(false, window, cx);
                            Ok(value)
                        }
                        Err(error) => {
                            if this.model.pane_of(&address).is_none() {
                                this.kill(vec![address], cx);
                            }
                            Err(error)
                        }
                    }
                });
                if let Err(error) = &result {
                    tracing::warn!("{name} failed: {error}");
                    if reply.is_none() && !this.draining {
                        this.command_error(&name, error, window, cx);
                    }
                }
                result
            }).unwrap_or_else(|_| Err("the window closed during launch".into()));
            if let Some(reply) = reply {
                let _ = reply.send(result.unwrap_or_else(|error| json!({ "error": error })));
            }
        }).detach();
    }

    fn commit_launch(&mut self, launch: TerminalLaunch, address: &str, cwd: String, same_view: bool) -> Result<Value, String> {
        let TerminalLaunch { target, machine, space, tab, pane, focus, .. } = launch;
        self.require_document(machine.as_deref())?;
        if self.model.pane_of(address).is_some() {
            return Err("the terminal was already placed during launch".into());
        }
        let focus = focus && same_view;
        let result = match target {
            LaunchTarget::Space { name, tab_name } => {
                let first_tab = Tab::new(&tab, &tab_name, &pane, address);
                if focus { self.model.add_space(&space, &name, &cwd, first_tab) }
                else { self.model.add_space_unshown(&space, &name, &cwd, first_tab) }
                if let Some(new_space) = self.model.space_mut(&space) {
                    new_space.machine = machine;
                }
                json!({ "space": space, "tab": tab, "terminal": address })
            }
            LaunchTarget::Tab { name } => {
                if !self.model.space(&space).is_some_and(|s| s.machine == machine) {
                    return Err("the target space changed during launch".into());
                }
                self.add_new_tab(&space, Tab::new(&tab, &name, &pane, address), focus);
                json!({ "space": space, "tab": tab, "terminal": address })
            }
            LaunchTarget::Split { target, axis } => {
                let Some(target_space) = self.model.space_of(&target).filter(|s| s.id == space) else {
                    return Err("the target pane changed during launch".into());
                };
                self.require_document(target_space.machine.as_deref())?;
                if !self.model.tab_of(&target).is_some_and(|t| t.id == tab)
                    || self.split_machine(self.model.address_of(&target).as_deref(), &space) != machine
                {
                    return Err("the target pane changed during launch".into());
                }
                let split = if focus {
                    self.model.split(&target, axis, &pane, address)
                } else {
                    self.model.split_terminal_unfocused(&target, axis, &pane, address)
                };
                if !split {
                    return Err("the target pane changed during launch".into());
                }
                json!({ "pane": pane, "terminal": address })
            }
        };
        self.born.borrow_mut().insert(address.to_owned(), Instant::now());
        // Follow the launch folder until the first live folder report arrives.
        if !cwd.is_empty() {
            self.cwds.insert(address.to_owned(), cwd);
        }
        Ok(result)
    }

    /// The PowerShell form of a remote agent start (`agent_argv`): the program,
    /// then a shell that stays.
    fn powershell_argv(sh: &[String]) -> Vec<String> {
        let cmd = sh.get(4..).unwrap_or_default();
        vec!["powershell.exe".into(), "-NoLogo".into(), "-NoExit".into(), "-Command".into(), crate::programs::powershell_line(cmd)]
    }

    /// An agent with its first message, in a shell that stays when the agent exits
    /// (on another machine: that machine's shell).
    fn agent_argv(argv: Option<Vec<String>>, task: Option<&str>, on: Option<&str>) -> Option<Vec<String>> {
        let task = task.map(str::trim).filter(|t| !t.is_empty());
        argv.filter(|a| !a.is_empty()).map(|mut cmd| {
            cmd.extend(task.map(str::to_owned));
            if on.is_some() {
                return crate::remote_shell::launch(cmd);
            }
            let sh = shell();
            if cfg!(windows) && crate::wsl::active().is_none() {
                // PowerShell has no `-ic`: run it, then stay. `&` finds npm's `.cmd` shims too.
                return vec![sh, "-NoExit".into(), "-Command".into(), crate::programs::powershell_line(&cmd)];
            }
            // macOS and WSL terminal sessions load login profiles, including their PATH.
            unix_agent_argv(sh, cmd, cfg!(target_os = "macos") || crate::wsl::active().is_some())
        })
    }

    /// A space with its first tab and terminal, shown at once unless focus is false.
    /// `machine`: another machine (`hc machine ls`). Without `folder`, it starts in the
    /// focused pane's folder when that pane is on the same machine, else in that machine's home.
    fn prepare_space(&mut self, name: &str, folder: Option<String>, ctx_name: Option<&str>, argv: Option<Vec<String>>, task: Option<&str>, machine: Option<String>, focus: bool, window: &Window) -> TerminalLaunch {
        let follow = folder.is_none();
        let on = machine.as_deref();
        // The focused pane's folder only means something on its own machine.
        let here = || self.model.focused_pane().and_then(|p| self.model.address_of(&p))
            .filter(|a| a.split_once('/').map(|(m, _)| m) == on)
            .and_then(|a| self.cwds.get(&a).cloned());
        let folder = folder.or_else(here).unwrap_or_else(|| if on.is_some() { String::new() } else { home() });
        let (space, ctx, pane) = (self.model.fresh_id_on("sp", on), self.model.fresh_id_on("tb", on), self.model.fresh_id_on("p", on));
        let size = self.initial_size(&Tab::new(&ctx, "", &pane, "").root, &pane, window);
        TerminalLaunch {
            target: LaunchTarget::Space {
                name: name.trim().to_owned(),
                tab_name: ctx_name.unwrap_or_default().trim().to_owned(),
            },
            argv: Self::agent_argv(argv, task, on),
            machine, space, tab: ctx, pane, focus, cwd: folder, follow, size,
        }
    }

    /// A tab in a space (default: the shown one), shown at once unless focus is false.
    fn prepare_tab(&mut self, space: Option<String>, name: &str, folder: Option<String>, argv: Option<Vec<String>>, task: Option<&str>, focus: bool, window: &Window) -> Result<TerminalLaunch, String> {
        let space = space.or_else(|| self.model.active_space().map(|p| p.id.clone())).ok_or("no space yet: make one first (space.new)")?;
        if self.model.space(&space).is_none() {
            return Err(format!("no space {space:?}"));
        }
        let follow = folder.is_none();
        let folder = folder.unwrap_or_else(|| self.folder_for(&space));
        let on = self.machine_of(&space);
        let (ctx, pane) = (self.model.fresh_id_on("tb", on.as_deref()), self.model.fresh_id_on("p", on.as_deref()));
        let size = self.initial_size(&Tab::new(&ctx, "", &pane, "").root, &pane, window);
        Ok(TerminalLaunch {
            target: LaunchTarget::Tab { name: name.trim().to_owned() },
            argv: Self::agent_argv(argv, task, on.as_deref()),
            machine: on, space, tab: ctx, pane, focus, cwd: folder, follow, size,
        })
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
    fn new_mod_tab(&mut self, space: Option<String>, name: &str, m: String, props: Value, focus: bool) -> Result<Value, String> {
        let space = space.or_else(|| self.model.active_space().map(|p| p.id.clone())).ok_or("no space yet: make one first (space.new)")?;
        if self.model.space(&space).is_none() {
            return Err(format!("no space {space:?}"));
        }
        if self.view_mod(&m).is_none() {
            return Err(format!("no mod {m:?} in mods/"));
        }
        let machine = self.machine_of(&space);
        self.require_document(machine.as_deref())?;
        let (ctx, pane) = (self.model.fresh_id_on("tb", machine.as_deref()), self.model.fresh_id_on("p", machine.as_deref()));
        self.add_new_tab(&space, Tab::with_pane(&ctx, name.trim(), Node::block(pane.clone(), Content::Mod { name: m, props })), focus);
        Ok(json!({ "space": space, "tab": ctx, "pane": pane }))
    }

    /// A tab whose only pane is a web page (a browser pane), shown at once.
    fn new_web_tab(&mut self, space: Option<String>, name: &str, url: &str) -> Result<Value, String> {
        let space = space.or_else(|| self.model.active_space().map(|p| p.id.clone())).ok_or("no space yet: make one first (space.new)")?;
        if self.model.space(&space).is_none() {
            return Err(format!("no space {space:?}"));
        }
        let machine = self.machine_of(&space);
        self.require_document(machine.as_deref())?;
        let (ctx, pane) = (self.model.fresh_id_on("tb", machine.as_deref()), self.model.fresh_id_on("p", machine.as_deref()));
        let block = self.browser_block(&pane, url);
        self.add_new_tab(&space, Tab::with_pane(&ctx, name.trim(), block), true);
        Ok(json!({ "space": space, "tab": ctx, "pane": pane }))
    }

    /// A browser pane for a tab, opening `url`. Its own id keys its web tabs, so the
    /// pages follow it when it moves to another tab.
    fn browser_block(&mut self, pane: &str, url: &str) -> Node {
        self.web_urls.borrow_mut().insert(pane.to_owned(), url.to_owned());
        self.web_tabs.insert(pane.to_owned(), vec![pane.to_owned()]);
        self.web_active.insert(pane.to_owned(), pane.to_owned());
        self.web_tab_scroll.insert(pane.to_owned(), ScrollHandle::new());
        Node::block(pane.to_owned(), Content::Web { url: url.into() })
    }

    /// The browser panes in the selected tab, its focused one first.
    fn tab_browsers(&self) -> Vec<String> {
        let Some(tab) = self.model.active_tab() else { return vec![] };
        let focused = tab.focused_pane();
        let mut panes: Vec<String> = tab.root.panes().iter().map(|n| n.id.clone()).filter(|id| self.web_tabs.contains_key(id)).collect();
        panes.sort_by_key(|id| focused.as_ref() != Some(id));
        panes
    }

    /// Clicking a page or its toolbar selects its pane, as clicking a terminal does.
    fn select_browser_pane(&mut self, pane: &str, cx: &mut Context<Self>) {
        if self.focused_pane.as_deref() == Some(pane) || self.model.tab_of(pane).is_none() {
            return;
        }
        self.model.focus_pane(pane);
        self.focused_pane = Some(pane.to_owned());
        self.synced_model_pane = self.model.focused_pane();
        self.publish(cx);
        self.save();
        cx.notify();
    }

    /// The title of a browser pane's selected page, else its host and port.
    fn browser_title(&self, pane: &str) -> String {
        let Some(page) = self.web_active.get(pane) else { return address_label("") };
        #[cfg(target_os = "macos")]
        let (title, live) = self.webviews.get(page).map_or((None, None), |wv| (wv.title(), wv.current_url()));
        #[cfg(not(target_os = "macos"))]
        let (title, live): (Option<String>, Option<String>) = (None, None);
        let title = title.unwrap_or_default();
        let title = title.trim();
        if title.is_empty() || title.contains("://") || title.starts_with("about:") {
            return address_label(&live.or_else(|| self.web_urls.borrow().get(page).cloned()).unwrap_or_default());
        }
        title.chars().filter(|c| !c.is_control()).take(120).collect()
    }

    fn split_machine(&self, address: Option<&str>, space: &str) -> Option<String> {
        address.and_then(|a| a.split_once('/').map(|(m, _)| m.to_owned())).or_else(|| self.machine_of(space))
    }

    fn prepare_split(&mut self, pane: Option<String>, axis: Axis, argv: Option<Vec<String>>, folder: Option<String>, window: &Window) -> Result<TerminalLaunch, String> {
        let target = pane.or_else(|| self.model.focused_pane()).ok_or("no pane to split")?;
        let (Some(p), Some(c)) = (self.model.space_of(&target), self.model.tab_of(&target)) else { return Err(format!("no pane {target:?}")) };
        let (space, ctx, fallback) = (p.id.clone(), c.id.clone(), p.folder.clone());
        let target_addr = self.model.address_of(&target);
        let follow = folder.is_none();
        let cwd = folder.unwrap_or_else(|| target_addr.as_ref().and_then(|a| self.cwds.get(a).cloned()).unwrap_or(fallback));
        // A split stays on the machine of the pane it splits (else its space's).
        let on = self.split_machine(target_addr.as_deref(), &space);
        let new = self.model.fresh_id_on("p", on.as_deref());
        let mut root = self.model.tab(&ctx).expect("target tab").root.clone();
        root.split(&target, axis, Node::block(new.clone(), Content::Terminal { terminal: String::new() }), "initial-size".into());
        let size = self.model.active_tab().filter(|tab| tab.id == ctx)
            .and_then(|_| self.initial_size(&root, &new, window));
        Ok(TerminalLaunch {
            target: LaunchTarget::Split { target, axis },
            machine: on, space, tab: ctx, pane: new, focus: true, argv, cwd, follow, size,
        })
    }

    /// A mod as a pane beside the target (a viewer next to the shell).
    fn split_mod(&mut self, pane: Option<String>, axis: Axis, name: String, props: Value) -> Result<Value, String> {
        let target = pane.or_else(|| self.model.focused_pane()).ok_or("no pane to split")?;
        if self.model.tab_of(&target).is_none() {
            return Err(format!("no pane {target:?}"));
        }
        if self.view_mod(&name).is_none() {
            return Err(format!("no mod {name:?} in mods/"));
        }
        let machine = self.model.space_of(&target).and_then(|s| s.machine.clone());
        self.require_document(machine.as_deref())?;
        let new = self.model.fresh_id_on("p", machine.as_deref());
        self.model.split_with(&target, axis, Node::block(new.clone(), Content::Mod { name, props }));
        Ok(json!({ "pane": new }))
    }

    /// Ask only whether a missing terminal is closed. Core owns restarting it.
    fn check_closed(&mut self, missing: Vec<(String, String)>, window: &mut Window, cx: &mut Context<Self>) {
        self.checking_closed = true;
        let core = self.core.clone();
        let generation = self.core_generation;
        cx.spawn_in(window, async move |this, cx| {
            let checked = cx.background_executor().spawn(async move {
                missing.into_iter().map(|(pane, addr)| {
                    let result = core.call("terminal.get", json!({"terminal":addr}));
                    (pane, addr, result)
                }).collect::<Vec<_>>()
            }).await;
            let _ = this.update_in(cx, |this, window, cx| this.checked_closed(generation, checked, window, cx));
        }).detach();
    }

    fn checked_closed(&mut self, generation: u64, checked: Vec<(String, String, anyhow::Result<Value>)>, window: &mut Window, cx: &mut Context<Self>) {
        self.checking_closed = false;
        if generation != self.core_generation { return; }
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
        if changed { self.sync(window, cx); }
    }

    fn just_born(&self, addr: &str) -> bool {
        let mut born = self.born.borrow_mut();
        // Keep launch facts until hidden panes have passed through `check_closed`.
        born.retain(|_, t| t.elapsed() < Duration::from_secs(30));
        born.get(addr).is_some_and(|t| t.elapsed() < Duration::from_secs(5))
    }

    /// Gives a running terminal without a pane (a sub-agent, say) one in the
    /// shown space and focuses it; already in a pane: focuses that.
    fn keep_terminal(&mut self, addr: &str, place: &str, window: &mut Window, cx: &mut Context<Self>) -> Result<Value, String> {
        if let Some(p) = self.model.pane_of(addr) {
            self.model.focus_pane(&p);
            return Ok(json!({ "pane": p }));
        }
        if !self.live.contains_key(addr) { return Err(format!("no running terminal {addr:?}")); }
        if self.changing_terminals.contains(addr) { return Err("This terminal already has a pane change in progress.".into()); }
        let space = self.model.active_space().map(|p| p.id.clone()).ok_or("no space to keep it in")?;
        let machine = self.machine_of(&space);
        if addr.split_once('/').map(|(m, _)| m) != machine.as_deref() {
            return Err("A terminal's pane must stay on its own machine.".into());
        }
        self.require_document(machine.as_deref())?;
        let target = matches!(place, "right" | "down").then(|| self.model.focused_pane()).flatten();
        let ctx = target.as_deref().and_then(|p| self.model.tab_of(p)).map(|t| t.id.clone())
            .unwrap_or_else(|| self.model.fresh_id_on("tb", machine.as_deref()));
        let pane = self.model.fresh_id_on("p", machine.as_deref());
        let name = self.live.get(addr).and_then(|r| r["name"].as_str()).filter(|s| !s.is_empty()).map(str::to_owned)
            .or_else(|| self.model.agents.get(addr).and_then(|a| a.app.as_deref()).map(crate::programs::name)).unwrap_or_else(|| addr.to_owned());
        let (address, place) = (addr.to_owned(), place.to_owned());
        let reply = json!({"pending":true,"terminal":addr,"pane":pane,"tab":ctx});
        self.start_terminal_change(address, TerminalChange::Keep {
            space, tab: ctx, pane, name, target, axis: if place == "right" { Axis::Row } else { Axis::Column },
        }, window, cx);
        Ok(reply)
    }

    /// Parking changes labels/keep in the background; only a successful reply removes the pane.
    fn park_terminal(&mut self, addr: &str, window: &mut Window, cx: &mut Context<Self>) -> Result<Value, String> {
        self.require_document(addr.split_once('/').map(|(m, _)| m))?;
        if self.changing_terminals.contains(addr) { return Err("This terminal already has a pane change in progress.".into()); }
        self.start_terminal_change(addr.to_owned(), TerminalChange::Park, window, cx);
        Ok(json!({"pending":true,"terminal":addr}))
    }

    fn start_terminal_change(&mut self, address: String, change: TerminalChange, window: &mut Window, cx: &mut Context<Self>) {
        let machine = address.split_once('/').map(|(m, _)| m);
        let (keep, labels) = match &change {
            TerminalChange::Keep { space, tab, .. } => (true, json!({
                "herdr.space":crate::mirror::local(space, machine), "herdr.tab":crate::mirror::local(tab, machine),
            })),
            TerminalChange::Park => (false, json!({"herdr.space":"","herdr.tab":""})),
        };
        let (tx, rx) = std::sync::mpsc::channel();
        self.changing_terminals.insert(address.clone());
        self.pending_terminals.insert(address.clone(), PendingTerminalChange { change, reply: rx });
        let core = self.core.clone();
        let addr = address.clone();
        // The drain must not need the foreground continuation to start this work.
        let job = cx.background_executor().spawn(async move {
            let result = (|| {
                core.call("terminal.label", json!({"terminal":addr,"labels":labels}))?;
                core.call("terminal.keep", json!({"terminal":addr,"keep":keep}))?;
                anyhow::Ok(())
            })().map_err(|e| format!("{e:#}"));
            let _ = tx.send(result);
        });
        cx.spawn_in(window, async move |this, cx| {
            job.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.draining { return; }
                let Some(pending) = this.pending_terminals.remove(&address) else { return };
                let result = pending.reply.try_recv().unwrap_or_else(|e| Err(format!("terminal change reply missing: {e}")));
                this.apply_terminal_change(address, pending.change, result, window, cx);
            });
        }).detach();
    }

    fn apply_terminal_change(&mut self, address: String, change: TerminalChange, result: Result<(), String>, window: &mut Window, cx: &mut Context<Self>) {
        self.changing_terminals.remove(&address);
        if let Err(error) = result {
            tracing::error!("terminal change for {address} failed: {error}");
            if !self.draining { self.layout_notice("Could not change terminal pane", &error, window, cx); }
            return;
        }
        match change {
            TerminalChange::Keep { space, tab, pane, name, target, axis } => {
                if !self.live.contains_key(&address) { return; }
                if self.model.space(&space).is_none() {
                    if let Err(error) = self.park_terminal(&address, window, cx) {
                        tracing::error!("cannot undo pane placement into closed space: {error}");
                    }
                    return;
                }
                if self.model.pane_of(&address).is_none() {
                    let destination = target.filter(|p| self.model.tab_of(p).is_some_and(|t| t.id == tab))
                        .or_else(|| self.model.tab(&tab).and_then(|t| t.root.panes().first().map(|p| p.id.clone())));
                    if let Some(target) = destination {
                        self.model.split(&target, axis, &pane, &address);
                    } else {
                        self.model.add_tab(&space, Tab::new(&tab, &name, &pane, &address));
                    }
                }
                if let Some(pane) = self.model.pane_of(&address) { self.model.focus_pane(&pane); }
            }
            TerminalChange::Park => {
                if let Some(pane) = self.model.pane_of(&address) { self.model.remove_pane(&pane); }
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
        let legacy = |address: &str| legacy_terminal_core(address, &self.core.hello, &self.documents);
        let doomed = kill_targets(addresses, &self.model, &self.live, legacy);
        self.kill(doomed, cx);
    }

    fn kill(&mut self, addresses: Vec<String>, cx: &mut Context<Self>) {
        self.closing_terminals.extend(addresses.iter().cloned().map(|a| (a, false)));
        // Off the UI thread: a kill waits for the program to go, and for slow machines.
        let core = self.core.clone();
        cx.spawn(async move |this, cx| {
            for address in addresses {
                let core = core.clone();
                let addr = address.clone();
                let result = cx.background_executor().spawn(async move {
                    core.call("terminal.kill", json!({ "terminal": addr }))
                }).await;
                let _ = this.update(cx, |this, _| {
                    if result.is_ok() && this.live.contains_key(&address) {
                        // The live snapshot may still predate the kill's reply.
                        this.closing_terminals.insert(address, true);
                    } else {
                        this.closing_terminals.remove(&address);
                    }
                });
            }
        }).detach();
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
        if implicit_close && self.shown_overlays().any(|o| o.kind.modal_keys())
        {
            self.run("overlay.close", json!({}), window, cx);
        } else {
            self.run(name, args, window, cx);
        }
    }

    fn argv(args: &Value) -> Option<Vec<String>> {
        args.get("argv").and_then(|v| serde_json::from_value(v.clone()).ok())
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
        if let Some(error) = self.run_as(name, args, true, window, cx).get("error").and_then(Value::as_str) {
            self.command_error(name, error, window, cx);
        }
    }

    /// Drive a web pane's native view from its toolbar buttons. `#[cfg]`-gated to
    /// macOS, where the WebView lives; elsewhere the web pane has no toolbar.
    #[cfg(target_os = "macos")]
    fn web_nav(&mut self, id: &str, act: NavAct, cx: &mut Context<Self>) {
        if let Some(wv) = self.webviews.get(id) {
            match act {
                NavAct::Back => wv.back(),
                NavAct::Forward => wv.forward(),
                NavAct::Reload => wv.reload(),
                NavAct::Stop => wv.stop(),
            }
            self.close_web_menus();
            self.nudge_webview_present(cx);
        }
    }

    /// Close any open toolbar menu (⋯ or tab overflow). Called when navigating or
    /// switching tabs, so a menu never lingers over a different page (Chrome-style).
    fn close_web_menus(&mut self) {
        self.web_more_menu = None;
        self.web_more_sub = None;
        self.web_tab_menu = None;
        self.web_allow_open = None;
        self.web_allow_input = None;
        self.web_point_pick = None;
    }

    /// Move web tab `from` to where `to` sits in its pane (drag-to-reorder), so
    /// `from` lands on `to`'s slot in whichever direction it was dragged.
    fn web_reorder_tab(&mut self, pane: &str, from: &str, to: &str, cx: &mut Context<Self>) {
        if from == to {
            return;
        }
        if let Some(list) = self.web_tabs.get_mut(pane) {
            let Some(fi) = list.iter().position(|t| t == from) else { return };
            let Some(ti) = list.iter().position(|t| t == to) else { return };
            // Target's index in the ORIGINAL list: a forward drag then lands after
            // `to`, a backward drag before it — both put `from` where `to` was.
            let item = list.remove(fi);
            list.insert(ti.min(list.len()), item);
            cx.notify();
        }
    }

    /// Show a "Blocked" toast when a URL's host isn't in the allow-list.
    fn web_blocked_toast(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        let host = web_host(url).unwrap_or_default();
        self.open_overlay(crate::mods::new_overlay_id(), json!({"kind":"toast","notification":{"title":"Blocked","body":format!("{host} is not in your allowed sites."),"level":"error"}}), window, cx);
    }

    /// Zoom a tab's page in/out/reset.
    fn web_zoom(&self, tab: &str, op: ZoomOp) {
        #[cfg(target_os = "macos")]
        if let Some(wv) = self.webviews.get(tab) {
            let z = match op {
                ZoomOp::In => wv.zoom() + 0.1,
                ZoomOp::Out => wv.zoom() - 0.1,
                ZoomOp::Reset => 1.0,
            };
            wv.set_zoom(z);
        }
        #[cfg(not(target_os = "macos"))]
        let _ = (tab, op);
    }

    /// Give the web pane GPUI keyboard focus, so Esc reaches its `WebEscape`
    /// handler instead of the native page. `id` may be a tab id or a pane id.
    fn focus_web_pane(&self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let pane = id.split('#').next().unwrap_or(id);
        if let Some(fh) = self.web_pane_focus.get(pane) {
            fh.focus(window, cx);
        }
    }

    #[cfg(not(target_os = "macos"))]
    fn web_nav(&mut self, _id: &str, _act: NavAct, _cx: &mut Context<Self>) {}

    /// A native WebView loads asynchronously; GPUI only composites it when it
    /// presents a frame, so after a navigation nudge it to re-present for a short
    /// while — otherwise the new page doesn't appear until the next frame (e.g. a
    /// manual reload).
    #[cfg(target_os = "macos")]
    fn nudge_webview_present(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            // Re-present for ~3s always (so the page appears and its favicon drains),
            // and keep going while anything is still loading (so the progress bar
            // tracks it), up to a 30s cap.
            for i in 0..300 {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(100))
                    .await;
                let keep = this.update(cx, |this, cx| {
                    cx.notify();
                    i < 30 || this.any_web_loading()
                });
                if !matches!(keep, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    #[cfg(not(target_os = "macos"))]
    fn nudge_webview_present(&self, _cx: &mut Context<Self>) {}

    /// A light background loop (while any WebView exists) that re-renders only when a
    /// view has pending work — so spontaneous events like favicons and new-window
    /// links are handled promptly without constant idle redraws.
    #[cfg(target_os = "macos")]
    fn start_web_poll(&mut self, cx: &mut Context<Self>) {
        if self.web_poll {
            return;
        }
        self.web_poll = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
                let keep = this.update(cx, |this, cx| {
                    if this.webviews.is_empty() {
                        this.web_poll = false;
                        return false;
                    }
                    if this.webviews.values().any(|wv| wv.has_pending()) {
                        cx.notify();
                    }
                    true
                });
                if !matches!(keep, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    #[cfg(not(target_os = "macos"))]
    fn start_web_poll(&mut self, _cx: &mut Context<Self>) {}

    /// While any tab's "point" picker is active, re-render periodically so
    /// `drain_web_point` (which runs in render, where the window is available)
    /// can pick up a posted selection shortly after the user clicks an element.
    #[cfg(target_os = "macos")]
    fn poll_web_point(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(150)).await;
                let keep = this.update(cx, |this, cx| {
                    cx.notify();
                    !this.web_point.is_empty()
                });
                if !matches!(keep, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// Any tab currently loading or downloading (keeps the render loop ticking so
    /// the progress bar, favicons, and the download toast update).
    #[cfg(target_os = "macos")]
    fn any_web_loading(&self) -> bool {
        self.webviews.values().any(|wv| wv.is_loading() || wv.is_downloading())
    }

    /// Drain messages the page's injected JS posted: store favicons (any tab) and
    /// deliver point selections (active tabs) to the agent / clipboard.
    #[cfg(target_os = "macos")]
    fn drain_web_point(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Favicons, for any tab that reported one. Also cached by host for the
        // address-bar autocomplete dropdown.
        let favs: Vec<(String, String, Option<String>)> = self
            .webviews
            .iter()
            .filter_map(|(id, wv)| wv.take_favicon().map(|d| (id.clone(), d, wv.current_url().and_then(|u| web_host(&u)))))
            .collect();
        let mut fav_dirty = false;
        for (id, data_url, host) in favs {
            match decode_data_url_image(&data_url) {
                Some(img) => {
                    let arc = Arc::new(img);
                    self.web_favicons.insert(id, arc.clone());
                    if let Some(h) = host {
                        if self.web_favicon_data.get(&h) != Some(&data_url) {
                            fav_dirty = true;
                        }
                        self.web_favicon_img.insert(h.clone(), arc);
                        self.web_favicon_data.insert(h, data_url);
                    }
                }
                None => { self.web_favicons.remove(&id); }
            }
        }
        if fav_dirty {
            self.save_web_favicons();
        }
        // Find match counts.
        let finds: Vec<(String, String)> = self
            .webviews
            .iter()
            .filter_map(|(id, wv)| wv.take_find().map(|m| (id.clone(), m)))
            .collect();
        for (id, raw) in finds {
            let v: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
            let n = |k: &str| v.get(k).and_then(|x| x.as_u64()).unwrap_or(0) as usize;
            self.web_find_count.insert(id, (n("current"), n("total")));
        }
        // Download lifecycle events → a start / complete / failed toast.
        let dls: Vec<String> = self
            .webviews
            .values()
            .filter_map(|wv| wv.take_download())
            .collect();
        for raw in dls {
            let v: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
            let name = v.get("name").and_then(|s| s.as_str()).unwrap_or("A file");
            let note = match v.get("state").and_then(|s| s.as_str()) {
                Some("start") => json!({"title":"Downloading…","body":name,"level":"info"}),
                Some("fail") => json!({"title":"Download failed","body":format!("{name} couldn't be saved"),"level":"error"}),
                // "done" (or anything else): name is the saved path.
                _ => json!({"title":"Download complete","body":format!("Saved to {name}"),"level":"success"}),
            };
            self.open_overlay(crate::mods::new_overlay_id(), json!({"kind":"toast","notification":note}), window, cx);
        }
        // In-page navigations the allow-list stopped (links, redirects, scripts).
        let blocked: Vec<String> = self.webviews.values().filter_map(|wv| wv.take_blocked()).collect();
        for url in blocked {
            self.web_blocked_toast(&url, window, cx);
        }
        // New-window requests (target=_blank / window.open) → open a new browser tab.
        let news: Vec<(String, String)> = self
            .webviews
            .iter()
            .filter_map(|(id, wv)| wv.take_new_window().map(|u| (id.clone(), u)))
            .collect();
        for (id, url) in news {
            if !web_host_allowed(&url) {
                self.web_blocked_toast(&url, window, cx);
                continue;
            }
            let pane = id.split('#').next().unwrap_or(&id).to_string();
            self.run("web.tab.new", json!({ "pane": pane }), window, cx);
            // Navigate the *new* (now active) tab, not the pane's first tab.
            let active = self.web_active.get(&pane).cloned().unwrap_or_else(|| pane.clone());
            self.run("web.go", json!({ "id": active, "url": url }), window, cx);
        }
        // Point selections, for tabs with the picker active.
        let hits: Vec<(String, String)> = self
            .web_point
            .iter()
            .filter_map(|id| self.webviews.get(id).and_then(|wv| wv.take_point_message()).map(|m| (id.clone(), m)))
            .collect();
        for (id, raw) in hits {
            self.web_point.remove(&id);
            if let Some(wv) = self.webviews.get(&id) {
                wv.set_point_mode(false);
            }
            // Esc in the picker posts "__cancel__": just deactivate, send nothing.
            if raw == "__cancel__" {
                continue;
            }
            self.deliver_point(&id, &raw, window, cx);
        }
    }

    /// Agent sessions on screen now, as `(address, label)` in reading order, for
    /// the point picker to offer as targets. Deduped; the label is the session's
    /// title, else its folder name, else a generic.
    #[cfg(target_os = "macos")]
    fn web_point_targets(&self) -> Vec<(String, String)> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for addr in self.visible_addresses() {
            if self.model.status(&addr).is_none() || !seen.insert(addr.clone()) {
                continue;
            }
            let label = self
                .live
                .get(&addr)
                .and_then(|r| r.get("title"))
                .and_then(Value::as_str)
                .map(|t| crate::terminal::shown_title(t).into_owned())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .or_else(|| self.cwds.get(&addr).and_then(|c| c.trim_end_matches('/').rsplit('/').next().map(str::to_owned)))
                .unwrap_or_else(|| "Agent".into());
            out.push((addr, label));
        }
        out
    }

    /// Insert a grabbed element into one agent's input (unsent) and confirm.
    fn send_point_to(&mut self, addr: &str, msg: &str, label: &str, window: &mut Window, cx: &mut Context<Self>) {
        // Without bracketed paste the element's newlines would be typed as Enter,
        // sending page text line by line: copy it instead.
        let view = self.shown_terminal_view(addr, window, cx).ok().filter(|v| v.read(cx).pastes_unsent());
        if let Some(view) = view {
            view.update(cx, |v, _| v.send_text(msg, false));
            let body = format!("Added to {label}. Review and send it when ready.");
            self.open_overlay(crate::mods::new_overlay_id(), json!({"kind":"toast","notification":{"title":"Point","body":body,"level":"info"}}), window, cx);
        } else {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(msg.to_string()));
            self.open_overlay(crate::mods::new_overlay_id(), json!({"kind":"toast","notification":{"title":"Point","body":"That session can't take it unsent — element copied to the clipboard.","level":"info"}}), window, cx);
        }
        cx.notify();
    }

    #[cfg(target_os = "macos")]
    fn deliver_point(&mut self, id: &str, raw: &str, window: &mut Window, cx: &mut Context<Self>) {
        let v: Value = serde_json::from_str(raw).unwrap_or(Value::Null);
        let field = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
        let (url, title, tag, selector, text) = (field("url"), field("title"), field("tag"), field("selector"), field("text"));
        let (html, css) = (field("html"), field("css"));
        let mut msg = format!("From the herdr browser — {title} ({url})\nElement <{tag}> `{selector}`:\n{text}\n");
        if !html.is_empty() {
            msg.push_str(&format!("\nHTML:\n{html}\n"));
        }
        if !css.is_empty() {
            msg.push_str(&format!("\nComputed CSS:\n{css}\n"));
        }
        msg.push('\n');
        let brief = {
            let sel = if selector.is_empty() { String::new() } else { format!(" {selector}") };
            format!("<{tag}>{sel}")
        };
        let targets = self.web_point_targets();
        match targets.len() {
            // No agent on screen → the clipboard is the only place to put it.
            0 => {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(msg));
                self.open_overlay(crate::mods::new_overlay_id(), json!({"kind":"toast","notification":{"title":"Point","body":"No agent on screen — element copied to the clipboard.","level":"info"}}), window, cx);
                cx.notify();
            }
            // One agent → unambiguous; add it there (unsent), naming the session.
            1 => {
                let (addr, label) = targets.into_iter().next().unwrap();
                self.send_point_to(&addr, &msg, &label, window, cx);
            }
            // Several agents on screen → don't guess; ask which session it lands in.
            _ => {
                self.web_point_pick = Some(WebPointPick { id: id.to_string(), msg, brief, targets });
                self.focus_web_pane(id, window, cx);
                cx.notify();
            }
        }
    }

    /// Open a URL (a Cmd/Ctrl-clicked terminal link) in herdr's own browser
    /// panel: reveal it, select the browser pane, and navigate. Falls back to a
    /// new web tab if the layout has no browser pane.
    fn open_in_browser_panel(&mut self, url: &str, a: &Value, window: &mut Window, cx: &mut Context<Self>) {
        let web_id = self
            .shown_chrome()
            .walk()
            .into_iter()
            .find(|n| matches!(n.content(), Some(Content::Web { .. })))
            .map(|n| n.id.clone());
        match web_id {
            Some(node_id) => {
                // layout.select targets the raw layout node; the browser state is
                // keyed per active tab, so load into that scoped pane's active tab —
                // opening one if the pane is on its empty landing.
                let pane = self.web_pane_scope(&node_id);
                let tab = self.web_tab_for(&pane, window, cx);
                self.run_as("layout.select", json!({ "stack": "panel-body", "child": node_id }), true, window, cx);
                self.run_as("layout.show", json!({ "id": "panel" }), true, window, cx);
                self.run_as("web.go", json!({ "id": tab, "url": url }), true, window, cx);
            }
            None => {
                // Without a browser panel, put the page in its own tab.
                let r = self.new_web_tab(Self::owned(a, "space"), Self::arg(a, "title").unwrap_or_default(), url);
                self.answer(r);
            }
        }
    }

    /// Scroll each pane's tab strip to bring its active tab into view, but only
    /// when the active tab changed (so manual scrolling isn't fought each frame).
    fn sync_web_tab_scroll(&mut self) {
        let updates: Vec<(String, String, usize)> = self
            .web_tabs
            .iter()
            .filter_map(|(pane, tabs)| {
                let active = self.web_active.get(pane)?;
                if self.web_scrolled.get(pane) == Some(active) {
                    return None;
                }
                let idx = tabs.iter().position(|t| t == active)?;
                Some((pane.clone(), active.clone(), idx))
            })
            .collect();
        for (pane, active, idx) in updates {
            if let Some(h) = self.web_tab_scroll.get(&pane) {
                h.scroll_to_item(idx);
            }
            self.web_scrolled.insert(pane, active);
        }
    }

    /// Make sure each shown web pane has a tab list (starting with one tab whose
    /// id equals the pane node id). Call before touching `web_tabs`/`web_active`.
    /// The browser-instance key for a web block: the layout node id namespaced by
    /// the active center tab, so each tab keeps its own local browser (its own web
    /// tabs, history, and WebViews) while sharing the one panel-body block. The
    /// browser always runs locally — only its *identity* follows the focused tab,
    /// mirroring how the Files/Changes panels rebind to the focused tab's context.
    /// Falls back to the bare node id when no tab is active.
    fn web_pane_scope(&self, node_id: &str) -> String {
        if self.model.tab_of(node_id).is_some() {
            return node_id.to_string();
        }
        match self.model.active_tab() {
            Some(t) => format!("{node_id}@{}", t.id),
            None => node_id.to_string(),
        }
    }

    /// Whether the background dev-server scan should run: the active Space is on
    /// this machine, and some web tab is currently on its start page (no URL),
    /// so the result would actually be shown.
    fn web_wants_server_scan(&self) -> bool {
        if self.model.active_space().is_none_or(|s| s.machine.is_some()) {
            return false;
        }
        // Only a blank tab (no URL) in a browser pane that's on screen shows the
        // dev-server cards, so only scan then.
        let urls = self.web_urls.borrow();
        self.shown_chrome()
            .visible_blocks()
            .into_iter()
            .filter(|n| matches!(n.content(), Some(Content::Web { .. })))
            .filter_map(|n| self.web_active.get(&self.web_pane_scope(&n.id)))
            .any(|tab| urls.get(tab).map(|u| u.trim().is_empty()).unwrap_or(true))
    }

    /// Dev-server cards for the start page: servers whose process runs inside
    /// the active Space's folder and that probed as web pages, with their
    /// title/favicon. Non-pages and unprobed servers are left out.
    /// A renderable card for a server, but only if it probed as a web page.
    fn web_server_card(&self, s: &crate::web_servers::DetectedServer) -> Option<WebServerCard> {
        let probe = self.web_server_probes.get(&format!("{}:{}", s.host, s.port))?;
        probe.is_page.then(|| WebServerCard {
            server: s.clone(),
            title: probe.title.clone(),
            favicon: probe.favicon.clone(),
        })
    }

    /// Each local Space's display name and live folder (remote Spaces excluded).
    fn local_space_folders(&self) -> Vec<(String, String)> {
        let home = home();
        self.model
            .spaces
            .iter()
            .filter(|s| s.machine.is_none())
            .filter_map(|s| {
                let folder = self.model.space_folder(s);
                (!folder.is_empty()).then(|| (self.model.space_name(s, &home), folder))
            })
            .collect()
    }

    /// The active Space's live folder, or empty for none / a remote Space.
    fn active_space_folder(&self) -> String {
        self.model
            .active_space()
            .filter(|s| s.machine.is_none())
            .map(|s| self.model.space_folder(s))
            .unwrap_or_default()
    }

    /// Dev-server cards for the start page: servers whose process runs inside
    /// the active Space's folder and that probed as web pages, with their
    /// title/favicon. Non-pages and unprobed servers are left out.
    fn web_space_servers(&self) -> Vec<WebServerCard> {
        let space_folder = self.active_space_folder();
        if space_folder.is_empty() {
            return Vec::new();
        }
        let folder = std::path::Path::new(&space_folder);
        let mut cards: Vec<WebServerCard> = self
            .web_servers
            .iter()
            .filter(|s| s.cwd.as_deref().is_some_and(|cwd| cwd.starts_with(folder)))
            .filter_map(|s| self.web_server_card(s))
            .collect();
        cards.sort_by_key(|c| c.server.port);
        cards
    }

    /// Web-page servers running in *other* local Spaces (not the active one),
    /// each labeled with its owning Space, so this tab can reach them too.
    fn web_other_servers(&self) -> Vec<(String, WebServerCard)> {
        let active = self.active_space_folder();
        let active = std::path::Path::new(&active);
        let spaces = self.local_space_folders();
        let mut out: Vec<(String, WebServerCard)> = self
            .web_servers
            .iter()
            .filter_map(|s| {
                let cwd = s.cwd.as_deref()?;
                if cwd.starts_with(active) {
                    return None;
                }
                // The most specific local Space whose folder contains this server.
                let (name, _) = spaces
                    .iter()
                    .filter(|(_, folder)| cwd.starts_with(folder))
                    .max_by_key(|(_, folder)| folder.len())?;
                Some((name.clone(), self.web_server_card(s)?))
            })
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.server.port.cmp(&b.1.server.port)));
        out
    }

    /// Restore the saved browser session once the layout (with its tab ids) is
    /// loaded: for each remembered per-tab browser whose center tab still exists,
    /// recreate its web tabs and URLs so the WebViews reload lazily when shown.
    fn restore_web_session(&mut self) {
        if self.web_session_restored {
            return;
        }
        let live: std::collections::HashSet<String> = self.model.tabs().map(|t| t.id.clone()).collect();
        if live.is_empty() {
            return; // model not loaded yet — try again next render.
        }
        if let Some(Value::Object(obj)) = crate::mods::shared("web.session") {
            for (pane, data) in &obj {
                // Only per-tab browsers ("<node>@<tabid>") whose tab still exists.
                let has_tab = pane.rsplit_once('@').is_some_and(|(_, t)| live.contains(t));
                if !has_tab || self.web_tabs.contains_key(pane) {
                    continue;
                }
                let urls: Vec<String> = data.get("urls").and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect())
                    .unwrap_or_default();
                if urls.iter().all(|u| u.trim().is_empty()) {
                    continue;
                }
                let active_i = data.get("active").and_then(Value::as_u64).unwrap_or(0) as usize;
                let mut tab_ids = Vec::new();
                for (i, url) in urls.iter().enumerate() {
                    // Base tab id == the scoped pane; later tabs are "pane#seq".
                    let tid = if i == 0 {
                        pane.clone()
                    } else {
                        self.web_tab_seq += 1;
                        format!("{pane}#{}", self.web_tab_seq)
                    };
                    if !url.trim().is_empty() {
                        self.web_urls.borrow_mut().insert(tid.clone(), url.clone());
                    }
                    tab_ids.push(tid);
                }
                let active = tab_ids.get(active_i).or_else(|| tab_ids.first()).cloned().unwrap_or_else(|| pane.clone());
                self.web_active.insert(pane.clone(), active);
                self.web_tabs.insert(pane.clone(), tab_ids);
            }
        }
        self.web_session_restored = true;
    }

    /// Persist each per-tab browser's open tabs (current URLs) and active tab, so a
    /// restart can bring them back. Writes only when the session changed.
    fn save_web_session(&mut self) {
        if !self.web_session_restored {
            return; // don't overwrite the saved session before restoring it.
        }
        // Throttle the per-frame rebuild (it reads each tab's URL): at most ~1/s.
        if self.web_session_saved_at.is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(1)) {
            return;
        }
        self.web_session_saved_at = Some(std::time::Instant::now());
        let mut session = serde_json::Map::new();
        for (pane, tabs) in &self.web_tabs {
            if !pane.contains('@') {
                continue; // only per-tab browsers are session-scoped.
            }
            let urls: Vec<String> = tabs.iter().map(|t| {
                #[cfg(target_os = "macos")]
                let live = self.webviews.get(t).and_then(|wv| wv.current_url());
                #[cfg(not(target_os = "macos"))]
                let live: Option<String> = None;
                live.or_else(|| self.web_urls.borrow().get(t).cloned()).unwrap_or_default()
            }).collect();
            if urls.iter().all(|u| u.trim().is_empty()) {
                continue;
            }
            let active = self.web_active.get(pane).and_then(|a| tabs.iter().position(|t| t == a)).unwrap_or(0);
            session.insert(pane.clone(), json!({ "urls": urls, "active": active }));
        }
        let val = Value::Object(session);
        if self.web_session_cache.as_ref() != Some(&val) {
            self.web_session_cache = Some(val.clone());
            crate::mods::set_shared("web.session".to_string(), val);
        }
    }

    /// Load visited-page history once from shared.json.
    fn ensure_web_history(&mut self) {
        if self.web_history_loaded {
            return;
        }
        self.web_history_loaded = true;
        if let Some(Value::Array(arr)) = crate::mods::shared("web.history") {
            self.web_history = arr.iter().filter_map(|e| {
                Some(HistEntry {
                    url: e.get("url")?.as_str()?.to_string(),
                    title: e.get("title").and_then(Value::as_str).unwrap_or("").to_string(),
                    visits: e.get("visits").and_then(Value::as_u64).unwrap_or(1) as u32,
                    last: e.get("last").and_then(Value::as_u64).unwrap_or(0),
                })
            }).collect();
        }
        // Favicons by host, for the autocomplete dropdown (decode the saved data URLs).
        if let Some(Value::Object(obj)) = crate::mods::shared("web.favicons") {
            for (host, v) in &obj {
                if let Some(data) = v.as_str() {
                    if let Some(img) = decode_data_url_image(data) {
                        self.web_favicon_img.insert(host.clone(), Arc::new(img));
                        self.web_favicon_data.insert(host.clone(), data.to_string());
                    }
                }
            }
        }
    }

    /// Persist the per-host favicons, pruned to hosts still in history (bounds size).
    fn save_web_favicons(&self) {
        let hosts: std::collections::HashSet<String> = self.web_history.iter()
            .filter_map(|e| web_host(&e.url)).collect();
        let obj: serde_json::Map<String, Value> = self.web_favicon_data.iter()
            .filter(|(h, _)| hosts.contains(*h))
            .map(|(h, d)| (h.clone(), Value::String(d.clone())))
            .collect();
        crate::mods::set_shared("web.favicons".to_string(), Value::Object(obj));
    }

    /// Record a visit (http/https only): bump an existing entry or add a new one,
    /// cap the list, and persist.
    fn record_history(&mut self, url: &str, title: &str) {
        let u = url.trim();
        if !(u.starts_with("http://") || u.starts_with("https://")) {
            return;
        }
        let now = now_ms();
        if let Some(e) = self.web_history.iter_mut().find(|e| e.url == u) {
            e.visits = e.visits.saturating_add(1);
            e.last = now;
            if !title.trim().is_empty() {
                e.title = title.to_string();
            }
        } else {
            self.web_history.push(HistEntry { url: u.to_string(), title: title.to_string(), visits: 1, last: now });
        }
        if self.web_history.len() > 1500 {
            self.web_history.sort_by(|a, b| b.last.cmp(&a.last));
            self.web_history.truncate(1500);
        }
        let arr: Vec<Value> = self.web_history.iter()
            .map(|e| json!({ "url": e.url, "title": e.title, "visits": e.visits, "last": e.last }))
            .collect();
        crate::mods::set_shared("web.history".to_string(), Value::Array(arr));
    }

    /// Up to 8 history entries matching `query` (host/path or title contains it),
    /// ranked: host-prefix matches first, then most-visited, then most-recent.
    fn web_suggestions(&self, query: &str) -> Vec<HistEntry> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return Vec::new();
        }
        // Decorate each match with its host-prefix flag, lowercasing each url once,
        // so the comparator allocates nothing.
        let mut matches: Vec<(bool, &HistEntry)> = self.web_history.iter().filter_map(|e| {
            let url_l = e.url.to_lowercase();
            let u = url_l.split_once("://").map(|(_, r)| r).unwrap_or(&url_l);
            (u.contains(&q) || e.title.to_lowercase().contains(&q))
                .then(|| (u.trim_start_matches("www.").starts_with(&q), e))
        }).collect();
        matches.sort_by(|(ap, a), (bp, b)| {
            bp.cmp(ap).then(b.visits.cmp(&a.visits)).then(b.last.cmp(&a.last))
        });
        matches.into_iter().take(8).map(|(_, e)| e.clone()).collect()
    }

    fn ensure_web_tabs(&mut self) {
        self.restore_web_session();
        let panes: Vec<String> = self
            .shown_chrome()
            .walk()
            .into_iter()
            .filter(|n| matches!(n.content(), Some(Content::Web { .. })))
            .map(|n| self.web_pane_scope(&n.id))
            .collect();
        for p in panes {
            // No auto-created tab: a fresh pane starts with none and shows the start
            // page as the panel's landing (not a "New Tab" tab). A tab appears when
            // the person opens a URL, a server card, or presses ⌘T / "+".
            self.web_tabs.entry(p.clone()).or_default();
            self.web_tab_scroll.entry(p.clone()).or_insert_with(ScrollHandle::new);
        }
        self.prune_dead_web_panes();
    }

    /// The pane's active browser tab, creating one if it has none — so opening a URL
    /// or a server card from the empty landing lands in a real tab.
    fn web_tab_for(&mut self, pane: &str, window: &mut Window, cx: &mut Context<Self>) -> String {
        self.ensure_web_tabs();
        if let Some(t) = self.web_active.get(pane).cloned()
            && self.web_tabs.get(pane).is_some_and(|l| l.contains(&t))
        {
            return t;
        }
        self.run("web.tab.new", json!({ "pane": pane }), window, cx);
        // web.tab.new focuses the new tab's address bar for typing, but here we're
        // navigating straight away — leave focus off so the bar shows the loaded URL
        // (a focused, empty bar wouldn't be overwritten by the live-URL sync).
        self.web_focus_addr = None;
        self.web_active.get(pane).cloned().unwrap_or_else(|| pane.to_string())
    }

    /// Tear down the browser instance of any center tab that no longer exists, so
    /// closing a tab reclaims its WebViews and state (scoped panes look like
    /// `"<node>@<tabid>"`; bare, un-scoped panes are never pruned).
    /// Drop every per-tab map entry for a closed web tab, so no store keeps a stale
    /// WebView/input/url/favicon/find/point/viewport/history/typed entry around.
    fn drop_web_tab_state(&mut self, tab: &str) {
        #[cfg(target_os = "macos")]
        self.html_previews.remove(tab);
        #[cfg(target_os = "macos")]
        self.webviews.remove(tab);
        self.web_inputs.remove(tab);
        self.web_urls.borrow_mut().remove(tab);
        self.web_favicons.remove(tab);
        self.web_find_inputs.remove(tab);
        self.web_find_count.remove(tab);
        self.web_point.remove(tab);
        self.web_viewport.remove(tab);
        self.web_history_seen.remove(tab);
        self.web_addr_typed.remove(tab);
        if self.web_find_open.as_deref() == Some(tab) {
            self.web_find_open = None;
        }
    }

    fn prune_dead_web_panes(&mut self) {
        let live: std::collections::HashSet<String> = self.model.tabs().map(|t| t.id.clone()).collect();
        let dead: Vec<String> = self
            .web_tabs
            .keys()
            .filter(|p| self.model.tab_of(p).is_none() && match p.rsplit_once('@') {
                Some((_, tab)) => !live.is_empty() && !live.contains(tab),
                None => self.shown_chrome().find(p).is_none(),
            })
            .cloned()
            .collect();
        for pane in dead {
            if let Some(tabs) = self.web_tabs.remove(&pane) {
                for t in &tabs {
                    self.drop_web_tab_state(t);
                }
            }
            self.web_active.remove(&pane);
            self.web_tab_scroll.remove(&pane);
            self.web_scrolled.remove(&pane);
            self.web_pane_focus.remove(&pane);
            if self.web_more_menu.as_deref() == Some(pane.as_str()) {
                self.web_more_menu = None;
                self.web_more_sub = None;
            }
            if self.web_tab_menu.as_ref().is_some_and(|(p, _)| p == &pane) {
                self.web_tab_menu = None;
            }
        }
    }

    /// (tab id, effective url) for every tab of every shown web pane. The first
    /// tab of a pane falls back to the pane's layout-block URL; extra tabs only
    /// have a URL once navigated.
    /// The *active tab* of the first shown web pane — what toolbar/keyboard
    /// navigation (back/forward/reload/go) acts on when no tab id is given. (The
    /// pane's own id is only its first tab, so defaulting to it navigated the
    /// wrong, hidden tab.)
    fn shown_web_tab(&self) -> Option<String> {
        let node = self
            .shown_chrome()
            .walk()
            .into_iter()
            .find(|n| matches!(n.content(), Some(Content::Web { .. })));
        let pane = match node {
            Some(node) => self.web_pane_scope(&node.id),
            None => self.tab_browsers().into_iter().next()?,
        };
        Some(self.web_active.get(&pane).cloned().unwrap_or(pane))
    }

    fn web_tab_targets(&self) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for n in self.shown_chrome().walk() {
            let Some(Content::Web { url }) = n.content() else { continue };
            let pane = self.web_pane_scope(&n.id);
            for tab in self.web_tabs.get(&pane).cloned().unwrap_or_default() {
                let base = if tab == pane { url.clone() } else { String::new() };
                let eff = self.web_urls.borrow().get(&tab).cloned().unwrap_or(base);
                out.push((tab, eff));
            }
        }
        for tab in self.web_tabs.iter().filter(|(pane, _)| self.model.tab_of(pane).is_some()).flat_map(|(_, tabs)| tabs) {
            out.push((tab.clone(), self.web_urls.borrow().get(tab).cloned().unwrap_or_default()));
        }
        out
    }

    /// Create a native `WebView` for each web tab that has a URL, here in render
    /// where `NativeView` has the `Window` + `App` it needs. Start-screen tabs
    /// (no URL yet) get one once they're navigated.
    #[cfg(target_os = "macos")]
    fn ensure_webviews(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ensure_web_tabs();
        let mut created = false;
        for (id, url) in self.web_tab_targets() {
            if !url.trim().is_empty()
                && !self.webviews.contains_key(&id)
                && let Some(wv) = crate::webview::WebView::new(window, cx, &url, self.html_previews.get(&id) == Some(&url))
            {
                // Let the browser shortcuts fire before the native page eats the key.
                let el = wv.element();
                el.reserve_action::<WebFocusAddress>();
                el.reserve_action::<WebReloadPage>();
                el.reserve_action::<WebFindPage>();
                el.reserve_action::<WebNewTab>();
                el.reserve_action::<WebCloseTab>();
                el.reserve_action::<WebReopenTab>();
                el.reserve_action::<WebBack>();
                el.reserve_action::<WebForward>();
                el.reserve_action::<WebSelectTab>();
                el.reserve_action::<WebZoomIn>();
                el.reserve_action::<WebZoomOut>();
                el.reserve_action::<WebZoomReset>();
                self.webviews.insert(id, wv);
                created = true;
            }
        }
        if created {
            self.nudge_webview_present(cx);
        }
        if !self.webviews.is_empty() {
            self.start_web_poll(cx);
        }
    }

    #[cfg(not(target_os = "macos"))]
    fn ensure_webviews(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {
        self.ensure_web_tabs();
    }

    /// Make sure every web tab has an address-bar input, created here (render has
    /// the `Window` that `InputState::new` needs, which render_block does not).
    /// Enter in the bar navigates that tab.
    fn ensure_web_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ids: Vec<String> = self.web_tabs.values().flatten().cloned().collect();
        for id in ids {
            if self.web_inputs.contains_key(&id) {
                continue;
            }
            let state = cx.new(|cx| {
                let mut s = InputState::new(window, cx).placeholder("Search or enter address");
                s.set_editor_style(web_input_style());
                s
            });
            let pane = id.clone();
            cx.subscribe_in(&state, window, move |this, input, event: &InputEvent, window, cx| {
                match event {
                    InputEvent::PressEnter { .. } => {
                        // A keyboard-selected suggestion wins; otherwise the typed text.
                        let url = this.web_sugg_sel
                            .filter(|_| this.web_sugg_open.as_deref() == Some(pane.as_str()))
                            .and_then(|i| this.web_sugg.get(i))
                            .map(|e| e.url.clone())
                            .unwrap_or_else(|| input.read(cx).value().to_string());
                        this.web_sugg_open = None;
                        this.web_sugg_sel = None;
                        this.web_addr_typed.remove(&pane);
                        if !url.trim().is_empty() {
                            this.run("web.go", json!({ "id": pane, "url": url }), window, cx);
                            // Drop the caret out of the bar after navigating, so it
                            // stops blinking and the page can take over.
                            input.update(cx, |state, cx| state.blur(window, cx));
                        }
                    }
                    InputEvent::Change => {
                        let val = input.read(cx).value().to_string();
                        // Forward typing (a char added, incl. replacing the selected
                        // completion) vs. a delete — only forward typing autocompletes.
                        let prev = this.web_addr_typed.get(&pane).cloned().unwrap_or_default();
                        let forward = val.chars().count() > prev.chars().count();
                        this.web_addr_typed.insert(pane.clone(), val.clone());
                        // Recompute history suggestions.
                        let q = val.trim().to_string();
                        let sugg = this.web_suggestions(&q);
                        this.web_sugg_query = q.clone();
                        if q.is_empty() {
                            this.web_sugg_open = None;
                        } else {
                            this.web_sugg_open = Some(pane.clone());
                            this.web_sugg = sugg.clone();
                            this.web_sugg_sel = None;
                        }
                        // Inline autocomplete: fill the bar with the top match and
                        // select the completed suffix, so Enter accepts it.
                        if forward && !q.is_empty() {
                            let ql = q.to_lowercase();
                            let completion = sugg.first().and_then(|top| {
                                let d = top.url.trim_start_matches("https://").trim_start_matches("http://").to_string();
                                let dw = d.trim_start_matches("www.").to_string();
                                if d.to_lowercase().starts_with(&ql) {
                                    Some(d)
                                } else if dw.to_lowercase().starts_with(&ql) {
                                    Some(dw)
                                } else {
                                    None
                                }
                            });
                            if let Some(comp) = completion {
                                if comp.len() > q.len() {
                                    input.update(cx, |s, cx| s.set_value_with_selection(comp, q.len(), window, cx));
                                }
                            }
                        }
                        cx.notify();
                    }
                    InputEvent::Blur => {
                        this.web_addr_typed.remove(&pane);
                        if this.web_sugg_open.as_deref() == Some(pane.as_str()) {
                            this.web_sugg_open = None;
                            this.web_sugg_sel = None;
                            cx.notify();
                        }
                    }
                    _ => {}
                }
            })
            .detach();
            // Selecting the whole URL when the bar gains focus (click or tab-in), so
            // typing replaces it — Chrome's address-bar behavior. Deferred so the
            // click that focused it positions the caret first, then we select all.
            let fh = state.read(cx).focus_handle(cx).clone();
            let sel = state.clone();
            window
                .on_focus_in(&fh, cx, move |window, cx| {
                    let sel = sel.clone();
                    window.defer(cx, move |window, cx| {
                        sel.update(cx, |s, cx| s.select_all(window, cx));
                    });
                })
                .detach();
            self.web_inputs.insert(id, state);
        }
        // A focus handle per pane, so a menu or Point mode can take GPUI focus and
        // let Esc reach the pane (render_block only has `&self`, so make them here).
        let panes: Vec<String> = self.web_tabs.keys().cloned().collect();
        for p in panes {
            if self.web_pane_focus.contains_key(&p) {
                continue;
            }
            let focus = cx.focus_handle();
            let pane = p.clone();
            cx.on_focus_in(&focus, window, move |this, _, cx| this.select_browser_pane(&pane, cx)).detach();
            self.web_pane_focus.insert(p, focus);
        }
        // A freshly created tab asked for its address bar; focus + select it now
        // that its input exists.
        if let Some(tab) = self.web_focus_addr.take()
            && let Some(inp) = self.web_inputs.get(&tab).cloned()
        {
            inp.update(cx, |s, cx| {
                s.focus(window, cx);
                s.select_all(window, cx);
            });
        }
    }

    /// Open (or re-focus) the find-in-page bar for a tab, creating its query input
    /// on first use. Enter in the input jumps to the next match.
    #[cfg(target_os = "macos")]
    fn open_web_find(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.web_find_open = Some(id.to_string());
        if !self.web_find_inputs.contains_key(id) {
            let state = cx.new(|cx| {
                let mut s = InputState::new(window, cx).placeholder("Find in page");
                s.set_editor_style(web_input_style());
                s
            });
            let fid = id.to_string();
            cx.subscribe_in(&state, window, move |this, input, event: &InputEvent, _window, cx| {
                let q = input.read(cx).value().to_string();
                match event {
                    // Search as the person types, like Chrome/Safari: highlight the
                    // first match without advancing. An emptied field clears results.
                    InputEvent::Change => {
                        if let Some(wv) = this.webviews.get(&fid) {
                            if q.is_empty() {
                                wv.find_clear();
                                this.web_find_count.remove(&fid);
                            } else {
                                wv.find_from_start(&q);
                            }
                            this.nudge_webview_present(cx);
                        }
                    }
                    // Enter steps to the next match; Shift+Enter the previous, like Chrome.
                    InputEvent::PressEnter { shift, .. } => {
                        if let Some(wv) = this.webviews.get(&fid) {
                            wv.find(&q, *shift);
                            this.nudge_webview_present(cx);
                        }
                    }
                    _ => {}
                }
            })
            .detach();
            self.web_find_inputs.insert(id.to_string(), state);
        }
        if let Some(inp) = self.web_find_inputs.get(id).cloned() {
            // Focus and select any existing term, so ⌘F then typing replaces it (like ⌘L).
            inp.update(cx, |s, cx| { s.focus(window, cx); s.select_all(window, cx); });
        }
        cx.notify();
    }

    #[cfg(not(target_os = "macos"))]
    fn open_web_find(&mut self, _id: &str, _window: &mut Window, _cx: &mut Context<Self>) {}

    /// Open (or re-focus) the allowed-sites popover, creating its "add a URL"
    /// input on first use. Enter in the input adds the typed host to the list.
    #[cfg(target_os = "macos")]
    fn open_web_allow(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.web_allow_open = Some(id.to_string());
        if self.web_allow_input.is_none() {
            let state = cx.new(|cx| {
                let mut s = InputState::new(window, cx).placeholder("example.com");
                s.set_editor_style(web_input_style());
                s
            });
            cx.subscribe_in(&state, window, move |this, input, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    let raw = input.read(cx).value().to_string();
                    this.add_allowed_host(&raw, cx);
                    input.update(cx, |s, cx| s.set_value("", window, cx));
                }
            })
            .detach();
            self.web_allow_input = Some(state);
        }
        if let Some(inp) = self.web_allow_input.clone() {
            inp.update(cx, |s, cx| s.focus(window, cx));
        }
        cx.notify();
    }

    #[cfg(not(target_os = "macos"))]
    fn open_web_allow(&mut self, id: &str, _window: &mut Window, cx: &mut Context<Self>) {
        self.web_allow_open = Some(id.to_string());
        cx.notify();
    }

    /// Add a typed site to the browser's allow-list (host only; a scheme/path is
    /// stripped). A blank or duplicate host is a no-op.
    fn add_allowed_host(&mut self, raw: &str, cx: &mut Context<Self>) {
        if let Some(h) = web_host(raw) {
            let mut next = web_allowed_hosts();
            if !next.iter().any(|x| x.eq_ignore_ascii_case(&h)) {
                next.push(h);
                web_set_allowed_hosts(&next);
            }
        }
        cx.notify();
    }

    fn command_error(&mut self, name: &str, error: &str, window: &mut Window, cx: &mut Context<Self>) {
        let spec = json!({"kind":"toast", "notification":{"title":format!("{name} failed"),"body":error,"level":"error"}});
        self.open_overlay(mods::new_overlay_id(), spec, window, cx);
    }

    /// Runs a command and says what it made or why not. Scripts and agents
    /// (`person: false`) never get a dialog: a missing argument is an error.
    fn run_as(&mut self, name: &str, args: Value, person: bool, window: &mut Window, cx: &mut Context<Self>) -> Value {
        self.run_command(name, args, person, &mut None, window, cx)
    }

    fn run_command(&mut self, name: &str, mut args: Value, person: bool, reply: &mut Option<std::sync::mpsc::Sender<Value>>, window: &mut Window, cx: &mut Context<Self>) -> Value {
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
            return self.run_command(n, args, person, reply, window, cx);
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
        // web.open with no URL asks for one (the prompt returns it as `name`).
        if person
            && name == "web.open"
            && args.get("url").is_none_or(Value::is_null)
            && args.get("name").is_none_or(Value::is_null)
        {
            self.ask_url(args, window, cx);
            return json!({ "asked": "url" });
        }
        // web.go with no URL asks for one, then navigates the same pane in place.
        if person
            && name == "web.go"
            && args.get("url").is_none_or(Value::is_null)
            && args.get("name").is_none_or(Value::is_null)
        {
            self.ask_go(args, window, cx);
            return json!({ "asked": "url" });
        }
        if let Some(arg) = crate::commands::missing(command, &args) {
            return json!({ "error": format!("{name} needs {arg}") });
        }
        if person {
            crate::telemetry::command(command.name);
        }
        if name == "space.new" {
            let machine = new_space_machine(&args, person, &self.model);
            if !args.is_object() { args = json!({}); }
            args["machine"] = json!(machine);
        }
        if matches!(name, "space.new" | "space.close" | "space.rename" | "space.move" | "tab.new" | "tab.close" | "tab.rename" | "tab.move" | "pane.split" | "pane.close" | "pane.swap" | "pane.rename" | "pane.resize" | "terminal.keep" | "terminal.park") {
            let node = ["id", "space", "pane"].into_iter().find_map(|k| Self::arg(&args, k));
            let target = node.and_then(|id| self.model.space(id).or_else(|| self.model.space_of(id))).or_else(|| self.model.active_space());
            let machine = if name == "space.new" { Self::arg(&args, "machine") }
                else if name == "terminal.park" { Self::arg(&args, "terminal").and_then(|a| a.split_once('/').map(|(m, _)| m)) }
                else { target.and_then(|s| s.machine.as_deref()) };
            if let Err(error) = self.require_document(machine) { return json!({"error":error}); }
        }
        if name == "layout.resize"
            && let Some(space) = Self::arg(&args, "id").and_then(|id| self.model.space_of(id))
            && let Err(error) = self.require_document(space.machine.as_deref())
        { return json!({"error":error}); }
        match self.prepare_launch(name, &args, person, window) {
            Ok(Some(launch)) => {
                if let Err(error) = self.require_document(launch.machine.as_deref()) {
                    return json!({"error": error});
                }
                self.start_launch(launch, name, reply.take(), window, cx);
                return json!({"ok": true});
            }
            Ok(None) => {}
            Err(error) => return json!({"error": error}),
        }
        self.reply = None;
        self.dispatch(name, &args, person, window, cx);
        self.flush_documents(false, window, cx);
        self.reply.take().unwrap_or_else(|| json!({ "ok": true }))
    }

    fn split_axis(args: &Value) -> Result<Axis, String> {
        match Self::arg(args, "direction") {
            Some("right") => Ok(Axis::Row),
            Some("down") => Ok(Axis::Column),
            other => Err(format!("pane.split direction is \"right\" or \"down\", not {other:?}")),
        }
    }

    fn prepare_launch(&mut self, name: &str, args: &Value, person: bool, window: &Window) -> Result<Option<TerminalLaunch>, String> {
        let tab_args = || (
            Self::arg(args, "name").unwrap_or_default(),
            Self::owned(args, "folder"),
            Self::argv(args),
            Self::arg(args, "task"),
        );
        let launch = match name {
            "space.new" => {
                let (title, folder, argv, task) = tab_args();
                let focus = Self::focus(args).ok_or("space.new focus is true or false")?;
                let machine = Self::owned(args, "machine").filter(|m| !m.is_empty());
                self.prepare_space(title, folder, Self::arg(args, "tab"), argv, task, machine, focus, window)
            }
            "tab.new" if Self::arg(args, "mod").is_none() => {
                let (title, folder, argv, task) = tab_args();
                let focus = Self::focus(args).ok_or("tab.new focus is true or false")?;
                // A person's new tab with no space open starts one.
                if person && args.get("space").is_none() && self.model.active_space().is_none() {
                    self.prepare_space("", folder, Some(title), argv, task, None, focus, window)
                } else {
                    self.prepare_tab(Self::owned(args, "space"), title, folder, argv, task, focus, window)?
                }
            }
            "pane.split" if Self::arg(args, "mod").is_none() => {
                self.prepare_split(Self::owned(args, "pane"), Self::split_axis(args)?, Self::argv(args), None, window)?
            }
            "terminal.open" => {
                let folder = Self::owned(args, "folder");
                let argv = Self::argv(args);
                match Self::arg(args, "place").unwrap_or("tab") {
                    "right" => self.prepare_split(None, Axis::Row, argv, folder, window)?,
                    "down" => self.prepare_split(None, Axis::Column, argv, folder, window)?,
                    _ => {
                        let title = Self::arg(args, "name")
                            .or_else(|| argv.as_ref()?.first().map(|p| p.rsplit('/').next().unwrap_or(p)))
                            .unwrap_or("shell").to_owned();
                        self.prepare_tab(None, &title, folder, argv, None, true, window)?
                    }
                }
            }
            _ => return Ok(None),
        };
        Ok(Some(launch))
    }

    /// Asks the person for a new name (space.rename, tab.rename, pane.rename), then runs it with it.
    /// The prompt starts with the name someone gave, empty for an automatic one.
    fn ask_name(&mut self, name: &str, mut args: Value, window: &mut Window, cx: &mut Context<Self>) {
        if !args.is_object() {
            args = json!({});
        }
        let (title, hint, current) = match name {
            "space.rename" => {
                let id = Self::owned(&args, "id").or_else(|| self.model.active.clone());
                let current = id.as_deref().and_then(|i| self.model.space(i)).map(|p| p.name.clone());
                args["id"] = json!(id);
                ("rename space", "empty: named after its folder", current)
            }
            "pane.rename" => {
                let id = Self::owned(&args, "pane").or_else(|| self.model.focused_pane());
                let current = id.as_deref().and_then(|i| self.model.tab_of(i)?.root.find(i)?.title.clone());
                args["pane"] = json!(id);
                ("rename pane", "empty: unnamed", current)
            }
            _ => {
                let id = Self::owned(&args, "id").or_else(|| self.model.active_tab().map(|c| c.id.clone()));
                let current = id.as_deref().and_then(|i| self.model.tab(i)).map(|c| c.name.clone());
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

    /// Asks the person for a URL, then opens a browser tab to it (the prompt
    /// returns the typed value as `name`, which web.open reads as the URL).
    fn ask_url(&mut self, mut args: Value, window: &mut Window, cx: &mut Context<Self>) {
        if !args.is_object() {
            args = json!({});
        }
        let spec = json!({ "mod": "prompt", "kind": "dialog", "width": 460,
            "props": { "title": "Open URL", "value": "https://", "hint": "a web address", "command": { "name": "web.open", "args": args } } });
        self.open_overlay(mods::new_overlay_id(), spec, window, cx);
    }

    /// Asks for a URL, then navigates an existing web pane to it in place (the
    /// prompt returns the typed value as `name`, which web.go reads as the URL).
    fn ask_go(&mut self, mut args: Value, window: &mut Window, cx: &mut Context<Self>) {
        if !args.is_object() {
            args = json!({});
        }
        let spec = json!({ "mod": "prompt", "kind": "dialog", "width": 460,
            "props": { "title": "Go to URL", "value": "https://", "hint": "a web address", "command": { "name": "web.go", "args": args } } });
        self.open_overlay(mods::new_overlay_id(), spec, window, cx);
    }

    fn dispatch(&mut self, name: &str, a: &Value, person: bool, window: &mut Window, cx: &mut Context<Self>) {
        let active_ctx = self.model.active_tab().map(|c| c.id.clone());
        match name {
            // ---- spaces
            "space.close" => {
                let Some(id) = Self::owned(a, "id").or_else(|| self.model.active.clone()) else { return self.fail("no space to close") };
                let Some(p) = self.model.space(&id) else { return self.fail(format!("no space {id:?}")) };
                if a.get("confirmed").and_then(Value::as_bool) != Some(true) {
                    if !person {
                        return self.fail("space.close ends its terminals: pass confirmed: true");
                    }
                    let panes: usize = p.tabs.iter().map(|c| c.root.panes().len()).sum();
                    let detail = format!("{} \u{2014} {} tabs, {} terminals", self.model.space_name(p, &home()), p.tabs.len(), panes);
                    self.confirm("Close space?", &detail, "space.close", json!({ "id": id, "confirmed": true }), window, cx);
                    return;
                }
                let addrs = self.model.remove_space(&id);
                self.close_terminals(addrs, cx);
            }
            "space.rename" => {
                let Some(id) = Self::owned(a, "id").or_else(|| self.model.active.clone()) else { return self.fail("no space to rename") };
                let Some(name) = Self::arg(a, "name") else { return self.fail("space.rename needs name (empty: automatic)") };
                let Some(p) = self.model.space_mut(&id) else { return self.fail(format!("no space {id:?}")) };
                p.name = name.trim().to_owned();
            }
            "space.move" => {
                let (Some(id), Some(i)) = (Self::arg(a, "id"), a.get("index").and_then(Value::as_u64)) else { return self.fail("space.move needs id and index") };
                if !self.model.move_space(id, i as usize) { return self.fail(format!("no space {id:?}")); }
            }
            "space.select" => {
                let id = Self::owned(a, "id").or_else(|| {
                    let i = a.get("index").and_then(Value::as_u64)? as usize;
                    self.model.spaces.get(i.checked_sub(1)?).map(|p| p.id.clone())
                });
                match id.filter(|id| self.model.space(id).is_some()) {
                    Some(id) => self.model.active = Some(id),
                    None => return self.fail("no such space"),
                }
            }
            "space.next" | "space.prev" => {
                let n = self.model.spaces.len();
                if let Some(i) = self.model.active_index().filter(|_| n > 0) {
                    let j = if name == "space.next" { (i + 1) % n } else { (i + n - 1) % n };
                    self.model.active = Some(self.model.spaces[j].id.clone());
                }
            }
            // ---- tabs
            "tab.new" => {
                let Some(focus) = Self::focus(a) else { return self.fail("tab.new focus is true or false") };
                let name = Self::arg(a, "name").unwrap_or_default();
                let Some(m) = Self::owned(a, "mod") else { return };
                let r = self.new_mod_tab(Self::owned(a, "space"), name, m, a.get("props").cloned().unwrap_or(Value::Null), focus);
                self.answer(r);
            }
            "web.beside" => {
                if !cfg!(target_os = "macos") { return self.fail("web.beside requires macOS"); }
                let Some(url) = Self::arg(a, "url").map(str::trim) else { return self.fail("missing URL") };
                if !(url.starts_with("https://") || url.starts_with("http://")) || web_host(url).is_none() {
                    return self.fail("expected an HTTP or HTTPS address");
                }
                if !web_host_allowed(url) { return self.fail("this site is not in the browser's allowed sites"); }
                let target = match Self::arg(a, "terminal") {
                    Some(address) => self.model.pane_of(address),
                    None => self.model.focused_pane(),
                };
                let Some(target) = target else { return self.fail("no pane to split") };
                let Some(tab) = self.model.tab_of(&target).map(|t| t.id.clone()) else { return self.fail("missing tab") };
                let machine = self.model.space_of(&target).and_then(|s| s.machine.clone());
                if let Err(error) = self.require_document(machine.as_deref()) { return self.fail(error); }
                let pane = self.model.fresh_id_on("p", machine.as_deref());
                let block = self.browser_block(&pane, url);
                if !self.model.split_with(&target, Axis::Row, block) {
                    self.prune_dead_web_panes();
                    return self.fail("cannot split the pane");
                }
                self.answer(Ok(json!({ "tab": tab, "pane": pane })));
            }
            "web.open" => {
                let raw = Self::arg(a, "url")
                    .or_else(|| Self::arg(a, "name"))
                    .map(str::trim)
                    .filter(|u| !u.is_empty())
                    .unwrap_or("https://herdr.dev");
                // A bare host typed into the prompt gets a scheme so WKWebView loads it.
                let url = if raw.contains("://") { raw.to_owned() } else { format!("https://{raw}") };
                if !web_host_allowed(&url) {
                    self.web_blocked_toast(&url, window, cx);
                    return;
                }
                // Prefer the browser panel when the layout provides one.
                self.open_in_browser_panel(&url, a, window, cx);
            }
            "web.html" => {
                #[cfg(not(target_os = "macos"))]
                return self.fail("web.html requires macOS");
                #[cfg(target_os = "macos")]
                {
                    let Some(path) = Self::arg(a, "path") else { return self.fail("missing HTML path") };
                    let Some(url) = crate::webview::html_url(path) else {
                        return self.fail("choose an absolute path to a local HTML file, not a link");
                    };
                    if let Some(space) = self.model.active_space().filter(|s| s.machine.is_some()) {
                        return self.fail(format!("select a local space instead of {}", space.id));
                    }
                    let result = self.new_web_tab(None, Self::arg(a, "title").unwrap_or("Preview"), &url);
                    if let Ok(value) = &result && let Some(id) = value["pane"].as_str() {
                        self.html_previews.insert(id.to_owned(), url);
                    }
                    self.answer(result);
                }
            }
            "web.go" => {
                let raw = Self::arg(a, "url")
                    .or_else(|| Self::arg(a, "name"))
                    .map(str::trim)
                    .filter(|u| !u.is_empty());
                let Some(raw) = raw else { return self.fail("web.go needs a url") };
                // A real address navigates; anything else is a Google search, like
                // a browser's address bar (so "google.comaaa" or "cats" still does
                // something instead of silently failing).
                let url = web_address(raw);
                if !web_host_allowed(&url) {
                    self.web_blocked_toast(&url, window, cx);
                    return;
                }
                // Target the named tab, else the shown pane's active tab.
                let id = Self::owned(a, "id").or_else(|| self.shown_web_tab());
                let Some(id) = id else { return self.fail("no web pane to navigate") };
                // The live URL drives the start screen → page switch and WebView
                // creation on the next render; if the view already exists, load
                // now so the change is immediate.
                self.web_urls.borrow_mut().insert(id.clone(), url.clone());
                // Show the resolved address in the bar (what the person typed may
                // have been a bare host or a search term).
                if let Some(state) = self.web_inputs.get(&id) {
                    let url = url.clone();
                    state.update(cx, |s, cx| s.set_value(url, window, cx));
                }
                #[cfg(target_os = "macos")]
                if let Some(wv) = self.webviews.get(&id) {
                    wv.load(&url);
                }
                self.close_web_menus();
                self.nudge_webview_present(cx);
                cx.notify();
            }
            "web.back" | "web.forward" | "web.reload" => {
                let id = Self::owned(a, "id").or_else(|| self.shown_web_tab());
                let Some(id) = id else { return self.fail("no web pane to navigate") };
                let act = match name {
                    "web.back" => NavAct::Back,
                    "web.forward" => NavAct::Forward,
                    _ => NavAct::Reload,
                };
                self.web_nav(&id, act, cx);
            }
            "web.tab.new" => {
                let Some(pane) = Self::owned(a, "pane") else { return self.fail("web.tab.new needs pane") };
                self.ensure_web_tabs();
                self.web_tab_seq += 1;
                let tab = format!("{pane}#{}", self.web_tab_seq);
                self.web_tabs.entry(pane.clone()).or_default().push(tab.clone());
                self.web_active.insert(pane, tab.clone());
                // Put the caret in the new tab's address bar so the person can type.
                self.web_focus_addr = Some(tab);
                cx.notify();
            }
            "web.tab.select" => {
                let (Some(pane), Some(tab)) = (Self::owned(a, "pane"), Self::owned(a, "tab")) else {
                    return self.fail("web.tab.select needs pane and tab");
                };
                if self.web_tabs.get(&pane).is_some_and(|t| t.contains(&tab)) {
                    self.web_active.insert(pane, tab);
                    self.close_web_menus();
                    cx.notify();
                }
            }
            "web.tab.close" => {
                let (Some(pane), Some(tab)) = (Self::owned(a, "pane"), Self::owned(a, "tab")) else {
                    return self.fail("web.tab.close needs pane and tab");
                };
                self.ensure_web_tabs();
                let Some(i) = self.web_tabs.get(&pane).and_then(|l| l.iter().position(|t| *t == tab)) else {
                    return;
                };
                // A browser pane in a tab goes with its last page.
                if self.model.tab_of(&pane).is_some() && self.web_tabs[&pane].len() == 1 {
                    return self.dispatch("pane.close", &json!({ "pane": pane }), person, window, cx);
                }
                // Remember where the tab was, so ⌘⇧T can reopen it there (skip the
                // empty start screen — nothing to restore). Cap the stack so it
                // doesn't grow without bound over a long session.
                let closed_url = self.web_urls.borrow().get(&tab).cloned().filter(|u| !u.trim().is_empty());
                if let Some(url) = closed_url {
                    let stack = self.web_closed.entry(pane.clone()).or_default();
                    stack.push((i, url));
                    if stack.len() > WEB_CLOSED_CAP {
                        let excess = stack.len() - WEB_CLOSED_CAP;
                        stack.drain(0..excess);
                    }
                }
                let was_active = self.web_active.get(&pane) == Some(&tab);
                self.web_tabs.get_mut(&pane).expect("pane exists").remove(i);
                self.drop_web_tab_state(&tab);
                if self.web_tabs.get(&pane).is_some_and(|l| l.is_empty()) {
                    // Closing the last tab leaves the panel with no tabs at all: it
                    // shows the start screen and the "+" opens a new one. The pane
                    // keeps its (now empty) entry so ensure_web_tabs won't resurrect
                    // a tab; clearing web_active makes the render fall back to the
                    // bare pane (no page).
                    self.web_active.remove(&pane);
                } else if was_active {
                    // Activate the tab that shifted into the closed one's slot, else the last.
                    let neighbor = self.web_tabs.get(&pane)
                        .and_then(|l| l.get(i).or_else(|| l.last()).cloned());
                    if let Some(n) = neighbor {
                        self.web_active.insert(pane, n);
                    }
                }
                cx.notify();
            }
            "tab.close" => {
                let Some(id) = Self::owned(a, "id").or(active_ctx) else { return self.fail("no tab to close") };
                let Some(p) = self.model.space_of(&id) else { return self.fail(format!("no tab {id:?}")) };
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
                let Some(id) = Self::owned(a, "id").or(active_ctx) else { return self.fail("no tab to rename") };
                let Some(name) = Self::arg(a, "name") else { return self.fail("tab.rename needs name (empty: its number)") };
                let Some(c) = self.model.tab_mut(&id) else { return self.fail(format!("no tab {id:?}")) };
                c.name = name.trim().to_owned();
            }
            "tab.move" => {
                let Some(id) = Self::owned(a, "id").or(active_ctx) else { return self.fail("no tab") };
                let moved = match (a.get("index").and_then(Value::as_u64), a.get("by").and_then(Value::as_i64)) {
                    (Some(i), None) => self.model.move_tab(&id, i as usize),
                    (None, Some(by)) => self.model.shift_tab(&id, by),
                    _ => return self.fail("tab.move needs index or by"),
                };
                if !moved { return self.fail(format!("no tab {id:?}")); }
            }
            "pane.rename" => {
                let Some(pane) = Self::owned(a, "pane").or_else(|| self.model.focused_pane()) else { return self.fail("no pane to rename") };
                let Some(name) = Self::arg(a, "name") else { return self.fail("pane.rename needs name (empty: unnamed)") };
                let tab = self.model.tab_of(&pane).map(|c| c.id.clone());
                let Some(node) = tab.and_then(|t| self.model.tab_mut(&t)).and_then(|c| c.root.find_mut(&pane)).filter(|n| n.is_pane()) else {
                    return self.fail(format!("no pane {pane:?}"));
                };
                let name = name.trim();
                node.title = (!name.is_empty()).then(|| name.to_owned());
            }
            "tab.settle" | "tab.unsettle" => {
                let Some(id) = Self::owned(a, "id").or(active_ctx) else { return self.fail("no tab") };
                let found = if name == "tab.settle" { self.model.settle(&id, model::now_ms()) } else { self.model.tab(&id).is_some() && { self.model.unsettle(&id); true } };
                if !found {
                    return self.fail(format!("no tab {id:?}"));
                }
            }
            "tab.select" => {
                // By position among the tabs the lists show (settled ones are put away).
                let id = Self::owned(a, "id").or_else(|| {
                    let i = a.get("index").and_then(Value::as_u64)? as usize;
                    self.model.active_space()?.tabs.iter().filter(|c| c.settled.is_none()).nth(i.checked_sub(1)?).map(|c| c.id.clone())
                });
                if !id.is_some_and(|id| self.model.select_tab(&id)) {
                    return self.fail("no such tab");
                }
            }
            "tab.next" | "tab.prev" => {
                if let Some(p) = self.model.active_space()
                    && let Some(i) = active_ctx.as_ref().and_then(|c| p.tabs.iter().position(|x| x.id == *c))
                {
                    let n = p.tabs.len();
                    let step = |k: usize| if name == "tab.next" { (i + k) % n } else { (i + n * k - k) % n };
                    if let Some(id) = (1..n).map(|k| &p.tabs[step(k)]).find(|c| c.settled.is_none()).map(|c| c.id.clone()) {
                        self.model.select_tab(&id);
                    }
                }
            }
            // ---- panes
            "pane.split" => {
                let axis = match Self::split_axis(a) {
                    Ok(axis) => axis,
                    Err(error) => return self.fail(error),
                };
                let Some(name) = Self::owned(a, "mod") else { return };
                let r = self.split_mod(Self::owned(a, "pane"), axis, name, a.get("props").cloned().unwrap_or(Value::Null));
                self.answer(r);
            }
            "pane.close" => {
                let Some(pane) = Self::owned(a, "pane").or_else(|| self.model.focused_pane()) else { return self.fail("no pane to close") };
                let Some(c) = self.model.tab_of(&pane) else { return self.fail(format!("no pane {pane:?}")) };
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
                    && let Some(block) = self.shown_chrome().visible_blocks().into_iter().find(|n| n.terminal() == Some(terminal))
                {
                    let id = block.id.clone();
                    self.focused_block = None;
                    self.focused_pane = Some(id.clone());
                    self.synced_model_pane = self.model.focused_pane();
                    if !self.shown_overlays().any(|o| o.kind.modal_keys()) && let Some(f) = self.pane_focus(&id, cx) {
                        f.focus(window, cx);
                    }
                    self.publish(cx);
                    cx.notify();
                    return;
                }
                let pane = Self::owned(a, "pane").or_else(|| Self::arg(a, "terminal").and_then(|t| self.model.pane_of(t)));
                let Some(p) = pane.filter(|p| self.model.tab_of(p).is_some()) else { return self.fail("no such pane") };
                self.focused_block = None;
                self.model.focus_pane(&p);
                self.focused_pane = None;
                self.agent = self.model.address_of(&p);
                self.swapped.remove(&p);
            }
            "pane.go" => {
                let dir = Self::arg(a, "direction").unwrap_or_default();
                if !matches!(dir, "left" | "right" | "up" | "down") {
                    return self.fail(format!("{name} direction is left, right, up or down, not {dir:?}"));
                }
                return self.go(dir, window, cx);
            }
            "pane.resize" => {
                let dir = Self::owned(a, "direction").unwrap_or_default();
                let amount = a.get("px").and_then(Value::as_f64).unwrap_or(40.0) as f32;
                let Some(pane) = Self::owned(a, "pane").or_else(|| self.model.focused_pane()) else {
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
            "terminal.keep" => {
                let r = self.keep_terminal(Self::arg(a, "terminal").unwrap_or_default(), Self::arg(a, "place").unwrap_or("tab"), window, cx);
                self.answer(r);
            }
            "terminal.park" => {
                let r = self.park_terminal(Self::arg(a, "terminal").unwrap_or_default(), window, cx);
                self.answer(r);
            }
            "terminal.right_click" => {
                let to = match Self::arg(a, "to") {
                    Some("program") => "program",
                    Some("menu") => "",
                    other => return self.fail(format!("terminal.right_click to is \"program\" or \"menu\", not {other:?}")),
                };
                let t = Self::owned(a, "terminal").or_else(|| self.focused_terminal(window, cx).map(|t| t.address.clone()));
                let Some(t) = t.filter(|t| self.live.contains_key(t)) else { return self.fail("no such running terminal") };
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
                let Some(pinned) = a.get("pinned").and_then(Value::as_bool) else { return self.fail("terminal.pin pinned is true or false") };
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
                let target = Self::arg(a, "terminal").filter(|t| self.live.contains_key(*t)).map(str::to_owned);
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
                let Some(keys) = Self::arg(a, "keys") else { return self.fail("terminal.send_key keys must be a string") };
                let view = match Self::arg(a, "terminal") {
                    Some(address) => self.shown_terminal_view(address, window, cx),
                    None => self.focused_terminal(window, cx).map(|t| t.view.clone()).ok_or_else(|| "no focused terminal to send a key to".into()),
                };
                if let Err(error) = view.and_then(|view| view.update(cx, |view, cx| view.send_key(keys, cx))) {
                    self.fail(error);
                }
                return;
            }
            "terminal.search" => {
                let Some(t) = self.focused_terminal(window, cx) else { return self.fail("no focused terminal to search") };
                t.view.update(cx, |view, cx| view.open_search(window, cx));
                return;
            }
            "terminal.copy" | "terminal.paste" | "terminal.paste_image" => {
                if let Some(t) = self.focused_terminal(window, cx) {
                    t.view.update(cx, |v, cx| match name {
                        "terminal.paste" => v.paste(cx),
                        "terminal.paste_image" => v.paste_image(cx),
                        // A command, not a key: copy and leave the selection.
                        _ => { let _ = v.copy(cx); }
                    });
                }
                return;
            }
            "terminal.select_all" => {
                let view = match Self::owned(a, "terminal") {
                    Some(address) => self.shown_terminal_view(&address, window, cx),
                    None => self.focused_terminal(window, cx).map(|t| t.view.clone()).ok_or_else(|| "no focused terminal to select".into()),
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
                    None => self.focused_terminal(window, cx).map(|t| t.view.clone()).ok_or_else(|| "no focused terminal to select".into()),
                };
                let result = view.and_then(|view| view.update(cx, |view, cx| view.selection_command(name, a, cx)));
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
                let Some(index) = a.get("index").and_then(Value::as_u64).and_then(|i| i.checked_sub(1)) else {
                    return self.fail("agent.select needs an index (1 = first)");
                };
                let Some(addr) = usize::try_from(index).ok().and_then(|i| self.agent_order().into_iter().nth(i)) else {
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
                let to = match clone_destination(&home, &name, Self::owned(a, "as"), &self.person.layouts) {
                    Ok(to) => to,
                    Err(e) => return self.fail(format!("cannot clone layout: {e}")),
                };
                let had_choices = self.person.layouts[&name].as_object().is_some_and(|saved| !saved.is_empty());
                let warning = match clone_layout(&home, &name, &to) {
                    Ok(warning) => warning,
                    Err(e) => return self.fail(format!("cannot clone layout: {e}")),
                };
                self.watched.settings = None;
                self.reload_config(window, cx);
                if warning.is_some() && let Some(layouts) = self.person.layouts.as_object_mut() {
                    layouts.remove(&to);
                }
                self.switch_layout(Some(&to), window, cx);
                if let Some(warning) = warning && warning.has_choices.unwrap_or(had_choices) {
                    tracing::warn!("cannot copy layout options from {name} to {to}: {}", warning.error);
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
                let n = match serde_json::from_value::<Node>(a.get("layout").cloned().unwrap_or_default()) {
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
            "layout.set" => match serde_json::from_value::<Node>(a.get("layout").cloned().unwrap_or_default()) {
                Ok(mut n) => {
                    fill_ids(&mut n, &mut self.model);
                    let text = layout_sync::text_of(&n);
                    if !write_atomic(&layout_path(&self.layout_name), &text) {
                        return self.fail(format!("cannot write layouts/{}.json", self.layout_name));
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
            },
            "layout.toggle" | "layout.show" | "layout.hide" => {
                let id = Self::arg(a, "id").unwrap_or_default();
                if let Some(mod_name) = self.option_projection.as_ref().and_then(|p| p.missing_mod(id)) {
                    return self.fail(format!("{id:?} needs the mod {mod_name}"));
                }
                if self.option_binds(id, "hidden") {
                    return self.fail(format!("{id:?} visibility is set by a layout option in Settings → Look"));
                }
                let Some(n) = self.chrome_mut().find_mut(id) else { return self.fail(format!("no node {id:?} in the shown layout")) };
                n.hidden = match name {
                    "layout.toggle" => !n.hidden,
                    "layout.show" => false,
                    _ => true,
                };
            }
            "layout.resize" => {
                let id = Self::arg(a, "id").unwrap_or_default();
                if self.option_binds(id, "size") {
                    return self.fail(format!("{id:?} size is set by a layout option in Settings → Look"));
                }
                let Some(n) = self.find_node_mut(id) else { return self.fail(format!("no node {id:?}")) };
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
                    if let Err(e) = std::fs::rename(layout_path(&name), aside(&layout_path(&name), "old")) {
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
                let (s, ch) = (Self::arg(a, "stack").unwrap_or_default(), Self::arg(a, "child").unwrap_or_default());
                if !self.chrome_mut().select(s, ch) {
                    return self.fail(format!("no stack {s:?} with a child {ch:?}"));
                }
            }
            "mod.open" => {
                let name = Self::arg(a, "name").unwrap_or_default();
                let Some(f) = self.view_mod(name) else { return self.fail(format!("no mod folder {name:?}")) };
                if !self.project_shown(name) {
                    return self.fail(format!("{name} belongs to another project. Switch to that project first."));
                }
                let mut spec = self.overlay_defaults(name, f);
                if self.project_owner(name).is_some() && spec["kind"].is_null() { spec["kind"] = json!("window"); }
                spec["mod"] = json!(name);
                // One popup per mod: running mod.open again toggles it, like app.settings.
                let id = match &self.projects.opener {
                    Some(owner) if self.project_owner(name).is_none() => format!("mod-{owner}/{name}"),
                    _ => format!("mod-{name}"),
                };
                if self.overlays.iter().any(|o| o.id == id) {
                    self.close_overlay(&id, window, cx);
                } else {
                    self.open_overlay(id, spec, window, cx);
                }
            }
            "overlay.close" => {
                let id = Self::owned(a, "id").or_else(|| self.shown_overlays().rev().find(|o| o.kind.modal_keys()).map(|o| o.id.clone()));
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
                    let spec = json!({ "mod": "frame-palette", "props": {"projects": self.project_palette(window, cx)}, "kind": "popup", "at": "top", "offset": 60, "width": 620, "height": 0.85 });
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
                let section = Self::owned(a, "section");
                if self.overlays.iter().any(|o| o.id == "settings") {
                    self.raise_window("settings", cx);
                    if let Some(copy) = self.copies.get("overlay:settings") {
                        let command = section.map_or_else(|| "focus".into(), |section| format!("section:{section}"));
                        mods::send_command_to(copy.id, &command);
                    }
                } else {
                    let width = (f32::from(window.viewport_size().width) / settings::zoom() - 24.0).clamp(1.0, 920.0);
                    let spec = json!({ "mod": "frame-settings", "kind": "window", "key": "settings", "frame": true,
                        "width": width, "props": { "section": section } });
                    self.open_overlay("settings".into(), spec, window, cx);
                }
                return;
            }
            "app.check_updates" | "app.download_update" => {
                if crate::update::disabled_by_env() {
                    return self.fail("updates are disabled by HERDR_APP_NO_UPDATE");
                }
                let result = if name == "app.check_updates" { crate::update::check_now() } else { crate::update::download() };
                if let Err(error) = result {
                    return self.fail(error);
                }
            }
            "app.test_notification" => cx.show_system_notification(crate::alert::test_notification()),
            "app.update_core" => {
                if crate::update::disabled_by_env() {
                    return self.fail("updates are disabled by HERDR_APP_NO_UPDATE");
                }
                if crate::update::core().ready.is_none() && crate::update::core().error.is_none() {
                    return self.fail("herdr-core is up to date");
                }
                crate::update::update_core();
            }
            "app.help" => {
                if self.overlays.iter().any(|o| o.id == "help") {
                    self.close_overlay("help", window, cx);
                } else {
                    let spec = json!({ "mod": "help", "kind": "dialog", "width": 640, "height": 520 });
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
            "app.update" | "app.restart" => {
                let updating = name == "app.update";
                if updating {
                    if crate::update::disabled_by_env() {
                        return self.fail("updates are disabled by HERDR_APP_NO_UPDATE");
                    }
                    match crate::update::apply(crate::update::Apply::Explicit) {
                        Ok(true) => {}
                        Ok(false) => return self.fail("no update is ready yet"),
                        Err(error) => {
                            let reason = format!("Couldn't replace Herdr's files: {error}.");
                            return self.fail(if cfg!(windows) { format!("Close Herdr's terminals (or restart Windows) and try again. {reason}") } else { reason });
                        }
                    }
                    self.drain_documents(window, cx);
                }
                if !crate::update::relaunch() && !updating {
                    return self.fail("cannot restart Herdr; close and reopen it to switch");
                }
                cx.quit();
            }
            "window.close" | "window.minimize" | "window.maximize" => return self.window_command(name, window, cx),
            // Hiding apps is macOS's (bound natively there).
            "app.hide" | "app.hide_others" | "app.show_all" => return,
            other => {
                tracing::warn!("command {other:?} is listed but not handled");
                return;
            }
        }
        self.sync(window, cx);
        // Selecting a particular tab or pane wins over a project window.
        self.projects.selecting_space = matches!(name, "space.select" | "space.next" | "space.prev");
        if self.projects.selecting_space || !self.projects.inputs.is_empty() {
            self.track_projects(window, cx, false);
        }
    }

    fn find_node_mut(&mut self, id: &str) -> Option<&mut Node> {
        if self.chrome.find(id).is_some() {
            return self.chrome_mut().find_mut(id);
        }
        self.model.spaces.iter_mut().flat_map(|p| p.tabs.iter_mut()).find_map(|c| c.root.find_mut(id))
    }

    /// The nearest visible pane, also considering focusable mods for `pane.go`.
    fn neighbor(&self, from: &str, dir: &str, use_history: bool) -> Option<String> {
        let bounds = self.bounds.borrow();
        let cur = *bounds.get(from)?;
        let mut candidates: Vec<String> = self.model.active_tab().into_iter()
            .flat_map(|c| c.shown().visible_blocks().into_iter().filter(|n| n.is_pane()).map(|n| n.id.clone()))
            .collect();
        if use_history {
            candidates.extend(self.shown_chrome().visible_blocks().into_iter().filter(|n| self.focusable(&n.id)).map(|n| n.id.clone()));
        }
        let candidates = candidates.into_iter().filter(|id| id != from).filter_map(|id| Some((id.clone(), *bounds.get(&id)?)));
        nearest(cur, dir, candidates, if use_history { &self.pane_history } else { &[] })
    }

    /// `pane.go`: the nearest pane or focusable mod.
    fn go(&mut self, dir: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(from) = self.focused_block.clone().or_else(|| self.model.focused_pane()) else { return };
        let to = self.model.active_tab().filter(|tab| tab.zoomed.as_deref() == Some(from.as_str()))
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
        if !self.shown_overlays().any(|o| o.kind.modal_keys()) {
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
            && (self.shown_chrome().visible_blocks().iter().any(|n| n.id == id && matches!(n.content(), Some(Content::Mod { .. })))
                || self.model.active_tab().is_some_and(|t| t.shown().visible_blocks().iter().any(|n| n.id == id)))
    }

    /// Its mod.json says `"focusable": true` (`go` asks only of visible blocks).
    fn focusable(&self, id: &str) -> bool {
        self.copies.get(id).and_then(|c| self.view_mod(&c.inst.name)).is_some_and(|f| f.hint.focusable)
    }

    /// Moves the divider nearest a pane along `dir`'s axis, as a mouse drag would.
    /// The border moves in `dir` whichever side of it the pane is on (like tmux).
    fn resize_pane(&mut self, pane: &str, dir: &str, amount: f32) -> Result<(), String> {
        let (axis, sign) = match dir {
            "left" => (Axis::Row, -1.0),
            "right" => (Axis::Row, 1.0),
            "up" => (Axis::Column, -1.0),
            "down" => (Axis::Column, 1.0),
            _ => return Err(format!("direction must be left, right, up or down, not {dir:?}")),
        };
        let found = {
            let tab = self.model.tab_of(pane).ok_or_else(|| format!("no pane {pane:?}"))?;
            // Measurements of a tab not drawn now are stale (or missing).
            if !self.shows_tab() || self.model.active_tab().map(|t| &t.id) != Some(&tab.id) {
                return Err("that pane isn't on screen".into());
            }
            if !tab.shown().visible_blocks().iter().any(|node| node.id == pane && node.is_pane()) {
                return Err("that pane isn't on screen".into());
            }
            if tab.zoomed.is_some() {
                return Ok(());
            }
            let root = &tab.root;
            let path = root.path_to(pane).ok_or_else(|| format!("no pane {pane:?}"))?;
            let mut found = None;
            for i in (0..path.len().saturating_sub(1)).rev() {
                let Some(node) = root.find(&path[i]) else { continue };
                if node.axis() != Some(axis) || !node.resizable() {
                    continue;
                }
                let shown: Vec<&Node> = node.children().iter().filter(|c| !c.hidden).collect();
                if shown.len() < 2 {
                    continue;
                }
                let Some(idx) = shown.iter().position(|c| c.id == path[i + 1]) else { continue };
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
        let Some((container, index, a_id)) = found else { return Ok(()) };
        let b = self.bounds.borrow().get(&a_id).copied().ok_or("that pane isn't on screen")?;
        let delta = px(sign * amount * settings::zoom());
        let pos = match axis {
            Axis::Row => point(b.right() + delta, b.top()),
            Axis::Column => point(b.left(), b.bottom() + delta),
        };
        self.drag = Some(Drag { container, index, axis });
        self.drag_to(pos);
        self.drag = None;
        Ok(())
    }

    fn swap_pane(&mut self, from: &str, explicit: bool, dir: &str) -> Result<(), String> {
        let neighbor = self.neighbor(from, dir, false);
        swap_with_neighbor(&mut self.model, from, explicit, neighbor)
    }

    // ---- overlays ----------------------------------------------------------

    fn confirm(&mut self, title: &str, detail: &str, command: &str, args: Value, window: &mut Window, cx: &mut Context<Self>) {
        let spec = json!({ "mod": "confirm", "kind": "dialog", "width": 380,
            "props": { "title": title, "detail": detail, "command": { "name": command, "args": args } } });
        self.open_overlay(mods::new_overlay_id(), spec, window, cx);
    }

    #[allow(clippy::too_many_arguments)]
    fn open_menu(&mut self, tab: &str, target: Value, at: Option<Point<Pixels>>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = at {
            self.pointer = p;
        }
        let requested = self.chrome.terminal_menu.as_deref().unwrap_or("menu");
        let name = if self.view_mod(requested).is_some() {
            requested
        } else {
            tracing::warn!(mod_name = requested, "terminal menu mod not found; using menu");
            "menu"
        };
        let defaults = self.view_mod(name).map(|f| self.overlay_defaults(name, f)).unwrap_or_else(|| json!({}));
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

    fn error_notice(&mut self, title: &str, body: &str, window: &mut Window, cx: &mut Context<Self>) {
        let spec = json!({"kind":"toast", "notification":{"title":title, "body":body, "level":"error"}});
        self.open_overlay(mods::new_overlay_id(), spec, window, cx);
    }

    fn open_overlay(&mut self, id: String, spec: Value, window: &mut Window, cx: &mut Context<Self>) {
        let frame = spec["mod"].as_str().is_some_and(|name| name.starts_with("frame-"));
        let project = if frame || id == "help" || id == "settings" {
            None
        } else {
            self.projects.opener.clone().or_else(|| spec["mod"].as_str().and_then(|name| self.project_owner(name)))
        };
        let shown = project.as_ref().is_none_or(|owner| self.project_shown(owner));
        let kind = match spec.get("kind").and_then(Value::as_str) {
            Some("popup") => OverlayKind::Popup,
            Some("toast") => OverlayKind::Toast,
            Some("window") => OverlayKind::Window,
            _ => OverlayKind::Dialog,
        };
        if kind == OverlayKind::Toast && !shown { return; }
        if kind == OverlayKind::Toast && self.person.notifications == settings::NotificationDelivery::System {
            let note = &spec["notification"];
            let tag = format!("{}{id}", self.notification_prefix);
            self.take_notification_action(&id);
            // The platform only reports clicks. Bound the history of alerts that can still run an action.
            if self.notification_actions.len() == 256
                && let Some((old_id, _)) = self.notification_actions.pop_front()
            {
                cx.dismiss_system_notification(&format!("{}{old_id}", self.notification_prefix)).detach();
            }
            self.notification_actions.push_back((id, note["action"].clone()));
            cx.show_system_notification(gpui::SystemNotification {
                tag: tag.into(),
                title: note["title"].as_str().unwrap_or_default().to_owned().into(),
                body: note["body"].as_str().unwrap_or_default().to_owned().into(),
                actions: Vec::new(),
            });
            return;
        }
        let key = spec.get("key").and_then(Value::as_str).filter(|k| !k.is_empty() && kind == OverlayKind::Window)
            .map(|k| project.as_ref().map_or_else(|| k.to_owned(), |owner| format!("{owner}/{k}")));
        // One window per name: opening it again replaces it, in its place.
        let mut place = key.as_deref().and_then(movable::place_of);
        if let Some(k) = &key
            && let Some(old) = self.overlays.iter().find(|o| o.key.as_ref() == Some(k)).map(|o| (o.id.clone(), o.place))
        {
            place = old.1.or(place);
            self.remove_overlay(&old.0, window, cx);
        }
        let layout = spec.get("layout").filter(|_| kind != OverlayKind::Toast).and_then(|l| match serde_json::from_value::<Node>(l.clone()) {
            Ok(n) => Some(overlay_layout(n, &id)),
            Err(e) => {
                tracing::warn!("overlay layout: {e}");
                None
            }
        });
        let (name, mut props) = if kind == OverlayKind::Toast {
            (self.toast_mod().to_owned(), spec.get("notification").cloned().unwrap_or(Value::Null))
        } else {
            (spec.get("mod").and_then(Value::as_str).unwrap_or_default().to_owned(), spec.get("props").cloned().unwrap_or(json!({})))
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
        let top = (spec.get("at").and_then(Value::as_str) == Some("top")).then(|| num("offset", 0.0));
        let fit = fit_toast || (layout.is_none() && (kind == OverlayKind::Popup || (matches!(kind, OverlayKind::Dialog | OverlayKind::Window) && spec.get("height").is_none())));
        if kind == OverlayKind::Window && place.is_none() && spec.get("at").is_some_and(|v| v.get("x").is_some()) {
            place = Some(at);
        }
        let timeout = props.get("timeout").and_then(Value::as_f64).unwrap_or(match props.get("level").and_then(Value::as_str) {
            Some("error" | "warning") => 8000.0,
            _ => 5000.0,
        });
        let slot = format!("overlay:{id}");
        // The frame takes the keyboard first, so a mod that focuses itself while loading wins.
        let focus = cx.focus_handle();
        if shown && (kind.modal_keys() || id == "settings") {
            focus.focus(window, cx);
        }
        let instance = layout.is_none().then_some(Instance { name, props });
        let first_term = layout.as_ref().and_then(|l| l.visible_blocks().into_iter().find(|n| matches!(n.content(), Some(Content::Terminal { .. }))).map(|n| n.id.clone()));
        let has_layout = layout.is_some();
        self.overlays.push(Overlay {
            project: project.clone(),
            instance: instance.clone(),
            id,
            kind,
            slot: slot.clone(),
            at,
            size,
            expires: (kind == OverlayKind::Toast).then(|| Instant::now() + Duration::from_millis(timeout as u64)),
            focus,
            layout,
            top,
            fit,
            modal: spec.get("modal").and_then(Value::as_bool).unwrap_or(false),
            bare: spec.get("frame").and_then(Value::as_str) == Some("none"),
            place,
            key: key.clone(),
            frame,
        });
        if !shown { return; }
        if let Some(inst) = instance {
            let copy = self.load(&slot, inst, window, cx);
            if fit && let Some(root) = &copy.root {
                root.update(cx, |r, cx| r.set_fit_content(true, cx));
            }
            self.copies.insert(slot, copy);
        }
        if let Some(k) = &key && project.is_none() {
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
        mods::set_shown_copies(shown.iter().filter_map(|(s, i)| self.copies.get(s).filter(|c| c.inst == *i)).map(|c| c.id).collect());
    }

    fn take_notification_action(&mut self, id: &str) -> Option<Value> {
        let index = self.notification_actions.iter().position(|(key, _)| key == id)?;
        self.notification_actions.remove(index).map(|(_, action)| action)
    }

    /// Closes an overlay; a kept window stays closed on the next start too.
    fn close_overlay(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.take_notification_action(id).is_some() {
            cx.dismiss_system_notification(&format!("{}{id}", self.notification_prefix)).detach();
            return;
        }
        if id == "core-update-error" {
            self.core_update_error_dismissed = crate::update::core().error;
            cx.notify();
            return;
        }
        if let Some(k) = self.overlays.iter().find(|o| o.id == id).and_then(|o| o.key.clone()) {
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
            if let Some(layout) = &o.layout {
                for n in layout.terminals() { self.projects.inputs.remove(&projects::InputId::Terminal(n.id.clone())); }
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
            Request::FromProject { owner, request } => {
                if self.project_owner(&owner).is_none() { return; }
                self.projects.opener = Some(owner);
                self.handle(*request, window, cx);
                self.projects.opener = None;
            }
            Request::Run { name, args } => self.run(&name, args, window, cx),
            Request::OpenOverlay { id, spec } => self.open_overlay(id, spec, window, cx),
            Request::CloseOverlay { id } => self.close_overlay(&id, window, cx),
            Request::SetWindowTitle(title) => window.set_window_title(title.as_deref().unwrap_or("Herdr")),
            Request::SetBadge(text) => crate::badge::set(text.as_deref()),
            Request::SystemNotify(notification) => cx.show_system_notification(notification),
            Request::WithdrawSystemNotification(tag) => cx.dismiss_system_notification(&tag).detach(),
            Request::Refresh => self.refresh_mods(cx),
            Request::Changed => self.refresh_snapshot_mods(cx),
            Request::Control { cmd, reply } => {
                let mut reply = Some(reply);
                let value = if let Some(name) = cmd.get("do").and_then(Value::as_str) {
                    let args = cmd.get("args").cloned().unwrap_or(Value::Null);
                    self.run_command(name, args, false, &mut reply, window, cx)
                } else {
                    self.control(cmd, window, cx)
                };
                if let Some(reply) = reply {
                    let _ = reply.send(value);
                }
            }
        }
    }

    fn control(&mut self, cmd: Value, window: &mut Window, cx: &mut Context<Self>) -> Value {
        if cmd.get("commands").is_some() {
            return crate::commands::listing();
        }
        // Herdr was launched again: this window comes to the front instead.
        if cmd.get("raise").is_some() {
            cx.activate(true);
            window.activate_window();
            return json!({ "ok": true });
        }
        if cmd.get("ls").is_some() {
            return self.world();
        }
        if cmd.get("status").is_some() {
            let round = |v: f32| (v as f64 * 100.0).round() / 100.0;
            let errors: Vec<String> = ["settings", "keys", "layout", "programs"]
                .iter()
                .filter_map(|w| std::fs::read_to_string(file(&format!("{w}.error"))).ok())
                .chain(self.copies.values().filter_map(|c| Some(format!("mod {}: {}", c.inst.name, c.error.as_ref()?))))
                .chain(self.folders.iter().filter_map(|(id, f)| Some(format!("mod {id}: {}", f.manifest_error.as_ref()?))))
                .chain(self.link_errors.iter().map(|(id, err)| format!("mod {id}: link.js: {err}")))
                .chain(self.documents.iter().filter_map(|(m, s)| s.error.as_ref().map(|e| format!("layout {}: {e}", if m.is_empty() { "local" } else { m }))))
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
                "overlays": self.shown_overlays().map(|o| match &o.layout {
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
            reconcile_core_update_error(&mut self.core_update_error_dismissed, &crate::update::core());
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
        let expired: Vec<String> = self.overlays.iter().filter(|o| o.expires.is_some_and(|e| e <= now)).map(|o| o.id.clone()).collect();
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
    fn files_changed(&mut self, changed: Vec<std::path::PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        for path in changed_asset_paths(&mods::app_dir(), &changed) {
            invalidate_asset(&path, window, cx);
        }
        let top = |p: &std::path::PathBuf| p.components().next().and_then(|c| c.as_os_str().to_str().map(str::to_owned)).unwrap_or_default();
        if changed.iter().any(|p| matches!(top(p).as_str(), "settings.json" | "keys.json" | "programs.json" | "themes")) {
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
        if changed.iter().any(|p| p.parent() == Some(std::path::Path::new("layouts"))) {
            crate::macos::refresh_menus(cx);
        }
        let changed_mods: BTreeSet<String> = changed.iter().filter_map(|p| crate::files::mod_of(p)).collect();
        let edited: BTreeSet<String> = changed_mods.into_iter().filter(|name| {
            let Some(folder) = self.folders.get(name) else { return true };
            let stamp = crate::files::mod_stamp(&folder.dir);
            // An incomplete scan cannot prove that the source is unchanged.
            stamp.is_none() || self.mod_stamps.borrow_mut().insert(name.clone(), stamp.clone()).as_ref() != Some(&stamp)
        }).collect();
        if edited.is_empty() {
            return;
        }
        self.failed_loads.retain(|name| !edited.contains(name));
        // Copies that load now (a new folder, a fixed failed load) already run the
        // saved code: reloading them too would start them twice.
        let loaded: BTreeSet<u64> = self.copies.values().filter(|c| c.root.is_some()).map(|c| c.id).collect();
        let count = self.copies.len();
        self.copies.retain(|_, c| c.root.is_some() || !edited.contains(&c.inst.name));
        let retry = self.copies.len() != count;
        self.sync_folders(window, cx);
        if retry {
            self.sync(window, cx);
        }
        let Some(runtime) = self.runtime.clone() else { return };
        // A reload keeps the code it replaces: QuickJS frees evaluated modules
        // only with the whole context. Before the window's VM runs out, start a
        // new one, which also loads the saved code.
        if runtime.memory_share() >= RESTART_MODS_AT
            && self.copies.values().any(|c| edited.contains(&c.inst.name) && loaded.contains(&c.id))
        {
            if self.load_recovery.is_none_or(|last| last.elapsed() >= Duration::from_secs(60)) && self.copies.values().all(|c| c.error.is_none()) {
                self.restart_mods(window, cx);
                return;
            }
            if self.recover_mods(&edited, window, cx) {
                return;
            }
        }
        let mut exhausted = BTreeSet::new();
        for copy in self.copies.values_mut().filter(|c| edited.contains(&c.inst.name) && loaded.contains(&c.id)) {
            let Some(root) = &copy.root else { continue };
            let near_limit = runtime.memory_share() >= RESTART_MODS_AT;
            let error = runtime.reload_now(root, window, cx).err();
            if error.as_ref().is_some_and(|e| near_limit || out_of_memory(e) || runtime.memory_share() >= RESTART_MODS_AT) {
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

    fn recover_mods(&mut self, names: &BTreeSet<String>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.load_recovery.is_some_and(|last| last.elapsed() < Duration::from_secs(60))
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
        let toasts: Vec<String> = self.overlays.iter().filter(|o| o.kind == OverlayKind::Toast).map(|o| o.id.clone()).collect();
        for id in toasts {
            self.remove_overlay(&id, window, cx);
        }
        // An overlay's own mod loads when it opens, not in `sync`: it loads
        // again here, in its frame.
        let reopen: Vec<(String, Instance, bool)> = self
            .overlays
            .iter()
            .filter(|o| o.layout.is_none())
            .filter_map(|o| self.copies.get(&o.slot).map(|c| (o.slot.clone(), c.inst.clone(), o.fit)))
            .collect();
        let slots: Vec<String> = self.copies.keys().cloned().collect();
        for slot in slots {
            self.remove_copy(&slot, window, cx);
        }
        self.runtime = Some(fresh);
        // A failure in the fresh VM gets reported, not retried forever.
        self.restarting_mods = true;
        // The frame takes the keyboard first, as when it opened.
        if let Some(focus) = self.shown_overlays().rev().find(|o| o.kind.modal_keys()).map(|o| o.focus.clone()) {
            focus.focus(window, cx);
        }
        for (slot, inst, fit) in reopen {
            let copy = self.load(&slot, inst, window, cx);
            if fit
                && let Some(root) = &copy.root
            {
                root.update(cx, |r, cx| r.set_fit_content(true, cx));
            }
            self.copies.insert(slot, copy);
        }
        self.sync(window, cx);
        self.restarting_mods = false;
        if self.copies.values().any(|c| c.error.is_some()) {
            self.load_recovery = Some(Instant::now());
            self.failed_loads.extend(self.copies.values().filter(|c| c.error.is_some()).map(|c| c.inst.name.clone()));
        }
        true
    }

    fn sync_folders(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.runtime.is_none() {
            return;
        }
        let found = mods::scan(&self.folders);
        let edited: BTreeSet<String> = found.iter().filter_map(|(id, f)| {
            self.folders.get(id).filter(|old| old.stamp != f.stamp || old.has_view != f.has_view).map(|_| id.clone())
        }).collect();
        let added = found.keys().any(|k| !self.folders.contains_key(k));
        let removed = self.folders.keys().any(|k| !found.contains_key(k));
        self.mod_stamps.borrow_mut().retain(|name, _| found.contains_key(name));
        self.link_errors.retain(|name, _| found.contains_key(name) && !edited.contains(name));
        let view_changed = edited.iter().any(|name| self.folders[name].has_view != found[name].has_view);
        self.folders = found;
        if added || removed || view_changed {
            self.option_projection_dirty = true;
        }

        // Copies that failed get another try when their folder changes; loaded ones hot-reload.
        let retry: Vec<String> = self.copies.iter().filter(|(_, c)| c.root.is_none() && (edited.contains(&c.inst.name) || added)).map(|(s, _)| s.clone()).collect();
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
            let shown = self.chrome.walk().iter().any(|n| matches!(n.content(), Some(Content::Mod { name, .. }) if name == id));
            if !shown && place != "none" {
                let mut block = Node::block(self.model.fresh_id("b"), Content::Mod { name: id.clone(), props: Value::Null });
                block.size = Some(Span::Px { px: f.hint.size.unwrap_or(320.0) });
                let wrapper = self.model.fresh_id("r");
                dock(&mut self.chrome, block, place, wrapper);
                layout_changed = true;
            }
        }
        if layout_changed {
            self.option_projection_dirty = true;
        }
        if self.seen.len() != seen_before {
            write_atomic(&file("seen.json"), &serde_json::to_string(&self.seen).unwrap_or_default());
        }
        if !retry.is_empty() || added || removed || view_changed || layout_changed || self.unseen_link_handlers().next().is_some() {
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
        if let Some(path) = self.focused_block.as_ref().and_then(|b| self.shown_chrome().path_to(b)) {
            out.extend(path);
            return out;
        }
        if let Some(p) = &self.focused_pane {
            // Pane selection survives an input, float or dialog taking the keyboard.
            if self.pane_term(p).is_some_and(|t| !t.view.read(cx).owns_keyboard_focus(window, cx)) {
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
        self.shown_chrome().visible_blocks().into_iter().find_map(|n| match n.content() {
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
        let agent = self.agent_block().and_then(|block| self.agent_view(&block, &self.shown_agent()?));
        // An agent block can show the same terminal with different framing.
        if let Some(agent) = agent {
            TerminalView::set_padding_extension(&agent.view, false, cx);
        }
        let mut backgrounds = HashMap::new();
        if let Some(tab) = self.model.active_tab().filter(|_| self.shows_tab()) {
            let frame = self.pane_frame();
            let square_frame = frame.is_some_and(|frame| frame.style.radius.unwrap_or(0.) == 0.);
            let paints_header = frame.and_then(|frame| frame.style.header.as_ref()).is_some_and(|header| header.program_background);
            for pane in tab.shown().visible_blocks().into_iter().filter(|pane| pane.terminal().is_some()) {
                if let Some(terminal) = self.pane_term(&pane.id) {
                    let extend = square_frame && pane.radius.unwrap_or(0.) == 0.
                        && !agent.is_some_and(|agent| agent.view == terminal.view);
                    let color = TerminalView::set_padding_extension(&terminal.view, extend, cx);
                    if paints_header && let Some(color) = color {
                        backgrounds.insert(pane.id.clone(), Self::veiled_program_background(color, self.veil(frame.and_then(|f| f.style.veil), &pane.id)));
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
        let tint = |base, theme| (f32::from(base) * (1. - veil) + f32::from(theme) * veil).round() as u8;
        crate::vt::Rgb(tint(color.0, theme.0), tint(color.1, theme.1), tint(color.2, theme.2))
    }

    /// A pane in its frame: the look, and the header mod above or below it
    /// (on hover: drawn over the terminal, so it never resizes).
    fn frame_pane(&self, n: &Node, frame: pane_size::TabFrame<'_>, on: bool, inner: AnyElement, scope: corners::Scope<'_>, cx: &mut Context<Self>) -> AnyElement {
        let own_cover = scope.pane_cover();
        let cover = own_cover.as_ref().or_else(|| scope.active());
        let line = frame.border(on);
        let f = frame.style;
        let group = SharedString::from(format!("pane-{}", n.id));
        let mut el = div().size_full().relative().flex().flex_col().overflow_hidden().group(group.clone());
        if let Some(r) = f.radius {
            el = el.rounded(settings::z(r));
        }
        if let Some(bg) = &f.background {
            el = paint(el, bg);
        }
        if let Some(l) = line {
            el = el.border(settings::z(l.width)).border_color(c(&l.color));
        }
        // A resting border in the frame's own opaque color is spacing, not a line. While a
        // program colors the header, that strip takes the program's color too, so nothing
        // shows between the tab, the header and the terminal. Drawn over the border only,
        // and only then: otherwise the frame draws exactly as before.
        let rim = match (&f.background, &f.border, &f.header, line) {
            (Some(Paint::Color(bg)), Some(border), Some(h), Some(l)) if *bg == border.color && l == border && border.width > 0.
                && h.program_background && c(bg).a >= 1. && f.radius.unwrap_or(0.) == 0. && n.radius.unwrap_or(0.) == 0. =>
                self.pane_term(&n.id).map(|term| (term.view.clone(), border.width)),
            _ => None,
        };
        if let Some(cover) = cover {
            // The rim's corners are cut with the rest; a line in the frame color has no arc to draw.
            el = cover.with_frame(el, f, if rim.is_some() { None } else { line });
        }
        let veil = self.veil(f.veil, &n.id);
        let finish = |el: Div| {
            let el = match rim {
                // After the frame, so the terminal has fitted this frame's grid when its color is read.
                Some((terminal, width)) => div().size_full().relative().child(el).child(canvas(
                    move |_, _, cx| terminal.read(cx).program_background(),
                    move |b, color, window, _| {
                        use crate::terminal::hsla;
                        let Some(color) = color else { return };
                        let scale = window.scale_factor();
                        // GPUI's own border rounding, so the strip is exactly the border.
                        let w = gpui::px((corners::stroke_pixels(settings::z(width), scale) / scale).min(f32::from(b.size.width) / 2.));
                        let edges = [
                            gpui::Bounds::new(b.origin, gpui::size(b.size.width, w)),
                            gpui::Bounds::new(gpui::point(b.origin.x, b.origin.y + b.size.height - w), gpui::size(b.size.width, w)),
                            gpui::Bounds::new(gpui::point(b.origin.x, b.origin.y + w), gpui::size(w, b.size.height - w - w)),
                            gpui::Bounds::new(gpui::point(b.origin.x + b.size.width - w, b.origin.y + w), gpui::size(w, b.size.height - w - w)),
                        ];
                        for edge in edges {
                            window.paint_quad(gpui::fill(edge, hsla(color)));
                            if let Some(v) = veil {
                                window.paint_quad(gpui::fill(edge, hsla(crate::vt::theme().bg).opacity(v)));
                            }
                        }
                    },
                ).absolute().inset_0()),
                None => el,
            };
            match own_cover {
                Some(cover) => cover.wrap(el),
                None => el.into_any_element(),
            }
        };
        el = shadow(el, f.shadow.as_deref());
        let mut body = div().flex_1().min_h_0().flex().relative().child(inner);
        // No listeners, so no hitbox: clicks still reach the terminal below.
        // Use the terminal's opaque theme color even for transparent layouts.
        let veil_layer = |v| div().absolute().inset_0().bg(crate::terminal::hsla(crate::vt::theme().bg).opacity(v));
        if let Some(v) = veil {
            body = body.child(veil_layer(v));
        }
        let Some(h) = &f.header else { return finish(el.child(body)) };
        let mut head = div().flex_none().h(settings::z(pane_size::header_height(h))).w_full().flex();
        if h.program_background && f.radius.unwrap_or(0.) == 0. && n.radius.unwrap_or(0.) == 0.
            && let Some(term) = self.pane_term(&n.id)
        {
            let terminal = term.view.clone();
            let app = cx.entity().downgrade();
            let pane = n.id.clone();
            let body_view = terminal.clone();
            body = body.on_children_prepainted(move |_, window, cx| {
                let color = body_view.read(cx).program_background().map(|color| Self::veiled_program_background(color, veil));
                if mods::publish_pane_program_background(&pane, color) {
                    let _ = app.update(cx, |this, cx| this.refresh_mods_matching(mods::snapshot_changed, Some(window), cx));
                }
            });
            head = head.relative().child(canvas(
                move |_, _, cx| terminal.read(cx).program_background(),
                move |bounds, color, window, _| {
                    if let Some(color) = color {
                        use crate::terminal::hsla;
                        window.paint_quad(gpui::fill(bounds, hsla(color)));
                        if let Some(v) = veil {
                            window.paint_quad(gpui::fill(bounds, hsla(crate::vt::theme().bg).opacity(v)));
                        }
                    }
                },
            ).absolute().inset_0());
            if !h.bottom() && !h.hover() {
                // Only the prepaint order changes: the body sizes its terminal
                // before the header needs the background for that frame.
                let image = matches!(f.background, Some(Paint::Image { .. }));
                el = el.with_dynamic_prepaint_order(move |_, _| {
                    if image { smallvec::smallvec![0, 2, 1] } else { smallvec::smallvec![1, 0] }
                });
            }
        }
        let head = head.child(self.render_slot(&format!("{}#frame", n.id), cx));
        if h.hover() {
            let head = head.absolute().left_0().right_0().opacity(0.).group_hover(group, |s| s.opacity(1.));
            let head = if h.bottom() { head.bottom_0() } else { head.top_0() };
            return finish(el.child(body).child(head));
        }
        finish(if h.bottom() { el.child(body).child(head) } else { el.child(head).child(body) })
    }

    /// How much a frame's `veil` fades this pane: the shown tab's panes but
    /// its selected one, none while it is zoomed.
    fn veil(&self, veil: Option<f32>, pane: &str) -> Option<f32> {
        let v = veil?;
        let tab = self.model.active_tab()?;
        (tab.zoomed.is_none() && tab.focused_pane().as_deref() != Some(pane)).then_some(v.clamp(0., 1.))
    }

    /// `frame`: how panes are wrapped here (inside a framed tab), else None.
    fn render_node(&self, n: &Node, focused: &HashSet<String>, frame: Option<pane_size::TabFrame<'_>>, scope: corners::Scope<'_>, rendered_dividers: &mut HashSet<(String, usize)>, cx: &mut Context<Self>) -> AnyElement {
        let own_cover = corners::Cover::new(n, scope);
        let scope = own_cover.as_ref().map_or_else(|| scope.below(n), corners::Scope::Active);
        let mut el = div().relative().overflow_hidden().size_full().flex();
        let bounds_map = self.bounds.clone();
        let id = n.id.clone();
        el = el.child(canvas(move |b, _, _| { bounds_map.borrow_mut().insert(id, b); }, |_, _, _, _| {}).absolute().size_full());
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
                        Some(f) => el.child(self.frame_pane(n, f, focused.contains(&n.id), inner, scope, cx)),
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
                el = if axis == Axis::Row { el.flex_row() } else { el.flex_col() };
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
                    el = el.child(slot.child(self.render_node(child, focused, frame, scope, rendered_dividers, cx)));
                }
                el
            }
            Kind::Stack { header, .. } => {
                el = el.flex_col();
                let head = header.as_ref().map(|h| {
                    let height = pane_size::header_height(h);
                    let head: AnyElement = match &h.content {
                        HeaderContent::Mod { .. } => self.render_slot(&format!("{}#header", n.id), cx),
                        HeaderContent::Builtin(_) => self.builtin_tabs(n, cx),
                    };
                    (h.bottom(), div().flex_none().h(settings::z(height)).w_full().flex().child(head))
                });
                let body = match n.active_child() {
                    Some(child) => self.render_node(child, focused, frame, scope, rendered_dividers, cx),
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
        let row = frame.and_then(|f| f.style.header.as_ref()).filter(|h| !h.bottom() && !h.hover()).map(pane_size::header_height);
        let el = el.children(self.render_floats(n, cx)).children(self.pane_grip(&n.id, row, cx));
        match own_cover {
            Some(cover) => cover.wrap(el),
            None => el.into_any_element(),
        }
    }

    /// A tab's display label: its page title, else its host, else "New Tab".
    fn web_tab_label(&self, pane: &str, tab_id: &str, block_url: &str) -> String {
        #[cfg(target_os = "macos")]
        let title = self.webviews.get(tab_id).and_then(|wv| wv.title());
        #[cfg(not(target_os = "macos"))]
        let title: Option<String> = None;
        title.filter(|s| !s.trim().is_empty()).unwrap_or_else(|| {
            let u = self.web_urls.borrow().get(tab_id).cloned()
                .or_else(|| (tab_id == pane).then(|| block_url.to_string())).unwrap_or_default();
            web_host(&u).unwrap_or_else(|| "New Tab".to_string())
        })
    }

    /// One tab chip in the strip: favicon/spinner, label, and a close ×, with
    /// click-to-select and drag-to-reorder. `block_url` is the layout node's URL
    /// (the base tab's start URL).
    fn render_web_tab_chip(&self, pane: &str, tab_id: &str, active: bool, block_url: &str, cx: &Context<Self>) -> AnyElement {
        use settings::z;
        let label = self.web_tab_label(pane, tab_id, block_url);
        let ink = if active { c("foreground") } else { c("muted") };
        let (p_sel, t_sel) = (pane.to_string(), tab_id.to_string());
        let (p_cl, t_cl) = (pane.to_string(), tab_id.to_string());
        let (p_drag, t_drag) = (pane.to_string(), tab_id.to_string());
        let (p_drop, t_drop) = (pane.to_string(), tab_id.to_string());
        let tip = SharedString::from(label.clone());
        let drag_label = SharedString::from(label.clone());
        let tgroup = SharedString::from(format!("webtab-g-{tab_id}"));
        // A spinner in the favicon slot while the tab is loading.
        #[cfg(target_os = "macos")]
        let loading = self.webviews.get(tab_id).is_some_and(|wv| wv.is_loading());
        #[cfg(not(target_os = "macos"))]
        let loading = false;
        let mut tab = div()
            .id(SharedString::from(format!("webtab-{tab_id}")))
            .group(tgroup.clone())
            // Like herdr's Space tabs: each tab hugs its label (capped, then
            // truncated) rather than stretching to share the bar width. Left-
            // aligned; when they overflow the strip scrolls (‹N / N› pills).
            .flex_none().flex().items_center().gap(z(6.0))
            .h(z(26.0)).px(z(9.0))
            .rounded(z(7.0)).text_size(z(12.5)).text_color(ink)
            .cursor_pointer()
            // The full title as a tooltip (useful when the label is truncated).
            .tooltip(move |_w, cx| cx.new(|_| TextTooltip(tip.clone())).into());
        if active {
            // The active tab is marked like herdr's panel selector button:
            // a subtle `selected` fill with brighter, medium-weight text.
            tab = tab.bg(c("selected")).font_weight(FontWeight::MEDIUM);
        } else {
            // Inactive tabs carry no fill — just muted text, with a hover affordance.
            tab = tab.hover(|s| s.bg(c("hover")));
        }
        // Loading spinner, else the site's favicon, else the globe placeholder.
        let icon = if loading {
            gpui::svg().path("mods/workspace-chrome/spinner.svg")
                .size(z(14.0)).flex_none().text_color(ink)
                .with_timed_transformation(gpui::TimedTransformation::rotation(
                    std::time::Duration::from_millis(800),
                    gpui::Transformation::default(),
                ))
                .into_any_element()
        } else {
            match self.web_favicons.get(tab_id) {
                Some(img) => gpui::img(img.clone()).size(z(14.0)).flex_none().into_any_element(),
                None => gpui::svg().path("mods/my-sheet-tabs/globe.svg").size(z(14.0)).flex_none().text_color(ink).into_any_element(),
            }
        };
        // Close × — always on the active tab, on hover for the rest.
        let close_x = div()
            .id(SharedString::from(format!("webtab-x-{tab_id}")))
            .flex_none().size(z(16.0)).flex().items_center().justify_center()
            .cursor_pointer()
            .when(!active, |d| d.opacity(0.0).group_hover(tgroup.clone(), |s| s.opacity(1.0)))
            .tooltip(|_window, cx| cx.new(|_| TextTooltip("Close tab".into())).into())
            .child(gpui::svg().path("mods/pane/close.svg").size(z(12.0)).text_color(c("dim")))
            .on_click(cx.listener(move |this, _, w, cx| {
                cx.stop_propagation();
                this.run("web.tab.close", json!({ "pane": p_cl, "tab": t_cl }), w, cx)
            }));
        tab
            .on_click(cx.listener(move |this, _, w, cx| {
                this.run("web.tab.select", json!({ "pane": p_sel, "tab": t_sel }), w, cx)
            }))
            // Drag to reorder within the strip; drop a tab onto this one to move it
            // here. A faint insertion highlight marks the target.
            .on_drag(WebTabDrag { pane: p_drag, tab: t_drag }, move |_drag, _pos, _w, cx| {
                cx.new(|_| WebTabDragPreview(drag_label.clone()))
            })
            .drag_over::<WebTabDrag>(|style, _drag, _w, _cx| style.bg(c("hover")))
            .on_drop::<WebTabDrag>(cx.listener(move |this, drag: &WebTabDrag, _w, cx| {
                if drag.pane == p_drop {
                    this.web_reorder_tab(&p_drop, &drag.tab, &t_drop, cx);
                }
            }))
            .child(icon)
            // Page titles run long (github.com's is a full sentence), so the label
            // is capped tighter than a Space tab's — the tab hugs a compact width
            // instead of stretching to the cap on every content site. Full title in
            // the tooltip.
            .child(div().max_w(z(130.0)).truncate().child(label))
            .child(close_x)
            .into_any_element()
    }

    /// A "‹N / N›" overflow pill for off-screen tabs; clicking opens a dropdown of
    /// the hidden tabs. `elem` is a stable element id, `left` which edge.
    fn render_web_overflow_pill(&self, pane: &str, elem: &'static str, text: String, left: bool, hidden: Vec<String>, block_url: &str, cx: &Context<Self>) -> AnyElement {
        use settings::z;
        let open = self.web_tab_menu.as_ref() == Some(&(pane.to_string(), left));
        let p_tog = pane.to_string();
        // Record this pill's window bounds each frame so an open dropdown can anchor
        // to the exact pill it belongs to.
        let bounds_store = self.web_pill_bounds.clone();
        let bkey = (pane.to_string(), left);
        let probe = gpui::canvas(
            move |bounds, _w, _cx| { bounds_store.borrow_mut().insert(bkey.clone(), bounds); },
            |_, _: (), _, _| {},
        ).absolute().top_0().left_0().size_full();
        let n = hidden.len();
        let tip = SharedString::from(if n == 1 { "1 more tab".to_string() } else { format!("{n} more tabs") });
        let mut ind = div()
            .id(SharedString::from(elem))
            .relative()
            .flex_none()
            // Capture clicks here: the pill is an absolute overlay above the
            // horizontally-scrollable tab row, which would otherwise swallow them.
            .occlude()
            .h(z(22.0)).px(z(7.0)).flex().items_center()
            .rounded(z(11.0)).text_size(z(11.5)).font_weight(FontWeight::MEDIUM)
            .bg(c("raised")).cursor_pointer()
            .text_color(if open { c("foreground") } else { c("muted") })
            .hover(|s| s.bg(c("hover")).text_color(c("foreground")))
            .tooltip(move |_w, cx| cx.new(|_| TextTooltip(tip.clone())).into())
            .child(probe)
            .child(text)
            .on_click(cx.listener(move |this, _, window, cx| {
                let now = Some((p_tog.clone(), left));
                let just_dismissed = this.web_menu_dismiss_at.is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(300));
                this.web_menu_dismiss_at = None;
                this.web_tab_menu = if this.web_tab_menu == now || just_dismissed {
                    None
                } else {
                    this.focus_web_pane(&p_tog, window, cx);
                    now
                };
                cx.notify();
            }));
        if open {
            let items: Vec<_> = hidden.iter().map(|t| {
                let (pp, tt) = (pane.to_string(), t.clone());
                div()
                    .id(SharedString::from(format!("webmenu-{t}")))
                    .flex().items_center().gap(z(9.0)).px(z(8.0)).h(z(31.0)).min_w_0()
                    .rounded(z(7.0)).cursor_pointer().text_color(c("foreground"))
                    .hover(|s| s.bg(c("hover")))
                    .child(match self.web_favicons.get(t) {
                        Some(img) => gpui::img(img.clone()).size(z(14.0)).flex_none().into_any_element(),
                        None => gpui::svg().path("mods/my-sheet-tabs/globe.svg").size(z(14.0)).flex_none().text_color(c("muted")).into_any_element(),
                    })
                    .child(div().flex_1().min_w_0().truncate().child(self.web_tab_label(pane, t, block_url)))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.run("web.tab.select", json!({ "pane": pp, "tab": tt }), w, cx)
                    }))
            }).collect();
            // Anchor the dropdown to the pill's measured bounds: top edge of the menu
            // on the pill's bottom corner (left pill drops left-aligned, right pill
            // right-aligned). `attach` flips above and the snap margin slides it in.
            let pill = self.web_pill_bounds.borrow().get(&(pane.to_string(), left)).cloned();
            let (corner, anchor) = if left {
                (gpui::Anchor::BottomLeft, gpui::Anchor::TopLeft)
            } else {
                (gpui::Anchor::BottomRight, gpui::Anchor::TopRight)
            };
            let mut anchored = gpui::anchored().anchor(anchor).snap_to_window_with_margin(px(8.0)).offset(gpui::point(px(0.0), z(4.0)));
            anchored = match pill {
                Some(b) => anchored.attach(b, corner),
                None => anchored.position_mode(gpui::AnchoredPositionMode::Local).offset(gpui::point(px(0.0), z(30.0))),
            };
            ind = ind.child(
                gpui::deferred(
                    anchored.child(
                        div().id("webtab-menu-list")
                            .flex().flex_col().w(z(260.0)).max_h(z(310.0)).overflow_y_scroll()
                            .bg(c("popover")).border_1().border_color(c("border"))
                            .rounded(z(10.0)).shadow_lg().p(z(5.0)).text_size(z(12.5))
                            // Any click outside the menu closes it.
                            .on_mouse_down_out(cx.listener(|this, _, _w, cx| {
                                this.web_tab_menu = None;
                                this.web_menu_dismiss_at = Some(std::time::Instant::now());
                                cx.notify();
                            }))
                            .children(items),
                    ),
                )
                .with_priority(1),
            );
        }
        ind.into_any_element()
    }

    /// The "⋯" more menu for tab `id`, when open: find/copy/screenshot, a zoom
    /// stepper, a Viewport Size flyout, open-external, allowed-sites, reload, and
    /// clear data. Rows that act on the current page are disabled (grayed, no
    /// hover) on an empty start tab, where there is no page to act on.
    fn render_web_more_menu(&self, id: &str, effective: &str, has_page: bool, cx: &Context<Self>) -> Option<AnyElement> {
        use settings::z;
        if self.web_more_menu.as_deref() != Some(id) {
            return None;
        }
        // An action row. `enabled` grays it and drops its hover when the row acts
        // on a page an empty tab lacks; call sites attach `.on_click` only when
        // enabled. Every row clears any open flyout when hovered, so moving off
        // the Viewport row onto another closes its submenu.
        let row = |key: &str, text: &str, enabled: bool| {
            let base = div().id(SharedString::from(format!("webmore-{id}-{key}")))
                .flex().items_center().h(z(31.0)).px(z(8.0)).min_w_0().rounded(z(7.0))
                .on_hover(cx.listener(|this, hovered, _w, cx| {
                    if *hovered && this.web_more_sub.is_some() { this.web_more_sub = None; cx.notify(); }
                }))
                .child(text.to_string());
            if enabled {
                base.text_color(c("foreground")).cursor_pointer().hover(|s| s.bg(c("hover")))
            } else {
                base.text_color(c("dim")).opacity(0.5)
            }
        };
        let sep = || div().h(px(1.0)).my(z(4.0)).mx(z(6.0)).bg(c("border"));
        let ext_u = effective.to_string();
        let copy_u = effective.to_string();
        let (zreload, hrid) = (id.to_string(), id.to_string());
        let (fid, sid, clid, aid) = (id.to_string(), id.to_string(), id.to_string(), id.to_string());
        #[cfg(not(target_os = "macos"))]
        let _ = (&hrid, &sid, &clid);

        // Zoom stepper: one row with − / percentage / + / reset, à la Orca. The
        // steppers keep the menu open so the page can be zoomed in place.
        #[cfg(target_os = "macos")]
        let cur_zoom = self.webviews.get(id).map(|wv| wv.zoom()).unwrap_or(1.0);
        #[cfg(not(target_os = "macos"))]
        let cur_zoom = 1.0_f64;
        let pct = (cur_zoom * 100.0).round() as i32;
        let zbtn = |key: &str, icon: &str, op: ZoomOp| {
            let zid = id.to_string();
            let base = div().id(SharedString::from(format!("webz-{id}-{key}")))
                .size(z(22.0)).flex_none().flex().items_center().justify_center().rounded(z(5.0));
            let ink = if has_page { c("muted") } else { c("dim") };
            let glyph = gpui::svg().path(format!("mods/workspace-chrome/{icon}")).size(z(13.0)).flex_none().text_color(ink);
            if has_page {
                base.cursor_pointer().hover(|s| s.bg(c("hover"))).child(glyph)
                    .on_click(cx.listener(move |this, _, _w, cx| { this.web_zoom(&zid, op); cx.notify(); }))
            } else {
                base.opacity(0.5).child(glyph)
            }
        };
        let zoom_row = div().id(SharedString::from(format!("webmore-{id}-zoomrow")))
            .flex().items_center().justify_between().h(z(31.0)).pl(z(8.0)).pr(z(5.0)).min_w_0().rounded(z(7.0))
            .on_hover(cx.listener(|this, hovered, _w, cx| {
                if *hovered && this.web_more_sub.is_some() { this.web_more_sub = None; cx.notify(); }
            }))
            .child(div().text_color(if has_page { c("foreground") } else { c("dim") }).child("Zoom"))
            .child(div().flex().items_center().gap(z(1.0))
                .child(zbtn("out", "minus.svg", ZoomOp::Out))
                .child(div().min_w(z(42.0)).flex().justify_center().text_size(z(12.0))
                    .text_color(if has_page { c("muted") } else { c("dim") }).child(format!("{pct}%")))
                .child(zbtn("in", "plus.svg", ZoomOp::In))
                .child(zbtn("reset", "rotate-cw.svg", ZoomOp::Reset)));

        // Viewport Size: a parent row with a chevron that opens a hover flyout of
        // device-width presets (Responsive, Mobile, Tablet, …), à la Orca.
        let cur_vp = self.web_viewport.get(id).copied().unwrap_or(Viewport::Responsive);
        let presets: [(&str, Viewport); 8] = [
            ("Responsive", Viewport::Responsive),
            ("Mobile S — 320", Viewport::Width(320.0)),
            ("Mobile M — 375", Viewport::Width(375.0)),
            ("Mobile L — 425", Viewport::Width(425.0)),
            ("Tablet — 768", Viewport::Width(768.0)),
            ("Laptop — 1024", Viewport::Width(1024.0)),
            ("Laptop L — 1440", Viewport::Width(1440.0)),
            ("Desktop — 1920", Viewport::Width(1920.0)),
        ];
        let vp_open = self.web_more_sub.as_deref() == Some("viewport");
        let vp_parent = {
            let base = div().id(SharedString::from(format!("webmore-{id}-viewport")))
                .relative().flex().items_center().justify_between().h(z(31.0)).px(z(8.0)).min_w_0().rounded(z(7.0))
                .child(div().child("Viewport Size"))
                .child(gpui::svg().path("mods/workspace-chrome/chevron-right.svg").size(z(14.0)).flex_none()
                    .text_color(c("dim")));
            if !has_page {
                base.text_color(c("dim")).opacity(0.5)
            } else {
                // A probe so the flyout can anchor to this row's right edge.
                let sub_store = self.web_more_sub_bounds.clone();
                let vp_probe = gpui::canvas(
                    move |b, _w, _cx| { sub_store.borrow_mut().insert("viewport".into(), b); },
                    |_, _: (), _, _| {},
                ).absolute().top_0().left_0().size_full();
                // The flyout, rendered only while this row (or itself) is hovered.
                let flyout = vp_open.then(|| {
                    let rows: Vec<_> = presets.into_iter().map(|(label, v)| {
                        let vid = id.to_string();
                        let active = cur_vp == v;
                        div().id(SharedString::from(format!("webvp-{id}-{label}")))
                            .flex().items_center().justify_between().gap(z(14.0)).h(z(30.0)).px(z(8.0)).min_w_0()
                            .rounded(z(7.0)).cursor_pointer().text_color(c("foreground"))
                            .hover(|s| s.bg(c("hover")))
                            .child(label.to_string())
                            .child(if active {
                                gpui::svg().path("mods/workspace-chrome/check.svg").size(z(14.0)).flex_none().text_color(c("muted")).into_any_element()
                            } else {
                                div().size(z(14.0)).flex_none().into_any_element()
                            })
                            // Mouse-down, not click: the flyout is a separate deferred
                            // layer outside the menu's hitbox, so the menu's capture-phase
                            // `on_mouse_down_out` tears it down on press — a mouse-up
                            // `on_click` would never land. The bubble-phase handler here
                            // still fires from the same event (listeners were collected
                            // the prior frame), so the viewport change applies.
                            .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, _, _w, cx| {
                                this.web_viewport.insert(vid.clone(), v);
                                this.web_more_menu = None;
                                this.web_more_sub = None;
                                this.nudge_webview_present(cx);
                                cx.notify();
                            }))
                    }).collect();
                    let panel = div().id(SharedString::from(format!("webvp-menu-{id}")))
                        .flex().flex_col().min_w(z(188.0))
                        .bg(c("popover")).border_1().border_color(c("border"))
                        .rounded(z(10.0)).shadow_lg().p(z(5.0)).text_size(z(12.5))
                        .on_hover(cx.listener(|this, hovered, _w, cx| {
                            if *hovered { this.web_more_sub = Some("viewport".into()); cx.notify(); }
                        }))
                        .children(rows);
                    let sub_bounds = self.web_more_sub_bounds.borrow().get("viewport").cloned();
                    let mut a = gpui::anchored().anchor(gpui::Anchor::TopLeft)
                        .snap_to_window_with_margin(px(8.0)).offset(gpui::point(z(5.0), z(-6.0)));
                    a = match sub_bounds {
                        Some(b) => a.attach(b, gpui::Anchor::TopRight),
                        None => a.position_mode(gpui::AnchoredPositionMode::Local).offset(gpui::point(z(222.0), z(-6.0))),
                    };
                    gpui::deferred(a.child(panel)).with_priority(3).into_any_element()
                });
                base.text_color(c("foreground")).cursor_pointer()
                    .when(vp_open, |d| d.bg(c("hover")))
                    .hover(|s| s.bg(c("hover")))
                    .on_hover(cx.listener(|this, hovered, _w, cx| {
                        if *hovered { this.web_more_sub = Some("viewport".into()); cx.notify(); }
                    }))
                    .child(vp_probe)
                    .children(flyout)
            }
        };

        let red = div().id(SharedString::from(format!("webmore-{id}-clear")))
            .flex().items_center().h(z(31.0)).px(z(8.0)).min_w_0()
            .rounded(z(7.0)).cursor_pointer().text_color(c("ansi1"))
            .hover(|s| s.bg(c("hover")))
            .on_hover(cx.listener(|this, hovered, _w, cx| {
                if *hovered && this.web_more_sub.is_some() { this.web_more_sub = None; cx.notify(); }
            }))
            .child("Clear browsing data")
            .on_click(cx.listener(move |this, _, _w, cx| {
                #[cfg(target_os = "macos")]
                if let Some(wv) = this.webviews.get(&clid) { wv.clear_data(); }
                this.web_more_menu = None; this.web_more_sub = None; cx.notify();
            }));
        let menu = div().id(SharedString::from(format!("webmore-menu-{id}")))
            .flex().flex_col().min_w(z(224.0)).max_h(z(440.0)).overflow_y_scroll()
            .bg(c("popover")).border_1().border_color(c("border"))
            .rounded(z(10.0)).shadow_lg().p(z(5.0)).text_size(z(12.5))
            .on_mouse_down_out(cx.listener(move |this, _, _w, cx| { this.web_more_menu = None; this.web_more_sub = None; this.web_menu_dismiss_at = Some(std::time::Instant::now()); cx.notify(); }))
            .child(row("find", "Find in page", has_page).when(has_page, |d| d.on_click(cx.listener(move |this, _, w, cx| {
                this.web_more_menu = None; this.web_more_sub = None; this.open_web_find(&fid, w, cx);
            }))))
            .child(row("copy", "Copy URL", has_page).when(has_page, |d| d.on_click(cx.listener(move |this, _, _w, cx| {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy_u.clone())); this.web_more_menu = None; this.web_more_sub = None; cx.notify();
            }))))
            .child(row("shot", "Save screenshot", has_page).when(has_page, |d| d.on_click(cx.listener(move |this, _, w, cx| {
                #[cfg(target_os = "macos")]
                let saved = this.webviews.get(&sid).and_then(|wv| wv.screenshot());
                #[cfg(not(target_os = "macos"))]
                let saved: Option<std::path::PathBuf> = None;
                this.web_more_menu = None; this.web_more_sub = None;
                if let Some(p) = saved {
                    let body = format!("Saving to {}", p.display());
                    this.open_overlay(crate::mods::new_overlay_id(), json!({"kind":"toast","notification":{"title":"Screenshot","body":body,"level":"info"}}), w, cx);
                }
                cx.notify();
            }))))
            .child(sep())
            .child(zoom_row)
            .child(vp_parent)
            .child(sep())
            .child(row("ext", "Open in external browser", has_page).when(has_page, |d| d.on_click(cx.listener(move |this, _, _w, cx| {
                crate::links::open(&crate::links::Target::Url(ext_u.clone())); this.web_more_menu = None; this.web_more_sub = None; cx.notify();
            }))))
            .child(row("allow", "Manage allowed sites…", true).on_click(cx.listener(move |this, _, window, cx| {
                this.web_more_menu = None;
                this.web_more_sub = None;
                this.open_web_allow(&aid, window, cx);
            })))
            .child(sep())
            .child(row("reload", "Reload", has_page).when(has_page, |d| d.on_click(cx.listener(move |this, _, _w, cx| {
                this.web_more_menu = None; this.web_more_sub = None; this.web_nav(&zreload, NavAct::Reload, cx); cx.notify();
            }))))
            .child(row("hardreload", "Hard Reload", has_page).when(has_page, |d| d.on_click(cx.listener(move |this, _, _w, cx| {
                this.web_more_menu = None; this.web_more_sub = None;
                #[cfg(target_os = "macos")]
                if let Some(wv) = this.webviews.get(&hrid) { wv.hard_reload(); }
                cx.notify();
            }))))
            .child(red);
        let menu_bounds = self.web_more_bounds.borrow().get(id).cloned();
        let mut anchored = gpui::anchored().anchor(gpui::Anchor::TopRight)
            .snap_to_window_with_margin(px(8.0)).offset(gpui::point(px(0.0), z(4.0)));
        anchored = match menu_bounds {
            Some(b) => anchored.attach(b, gpui::Anchor::BottomRight),
            None => anchored.position_mode(gpui::AnchoredPositionMode::Local).offset(gpui::point(px(0.0), z(28.0))),
        };
        Some(gpui::deferred(anchored.child(menu)).with_priority(1).into_any_element())
    }

    /// The "which agent?" picker for a grabbed element, shown (anchored under the
    /// Point button) only when the window has several agents and so can't tell
    /// which one the person means. Picking a session adds the element there
    /// unsent; "Copy to clipboard" and clicking out both leave the agents alone.
    fn render_web_point_pick(&self, id: &str, cx: &Context<Self>) -> Option<AnyElement> {
        use settings::z;
        let pick = self.web_point_pick.as_ref().filter(|p| p.id == id)?;
        let header = div().flex().flex_col().gap(z(1.0)).px(z(8.0)).pt(z(5.0)).pb(z(4.0))
            .child(div().text_size(z(11.5)).text_color(c("dim")).child("Add page element to"))
            .child(div().text_size(z(12.0)).text_color(c("muted")).truncate().child(pick.brief.clone()));
        let rows: Vec<_> = pick.targets.iter().map(|(addr, label)| {
            let (a, l) = (addr.clone(), label.clone());
            div().id(SharedString::from(format!("webpick-{id}-{addr}")))
                .flex().items_center().gap(z(8.0)).h(z(32.0)).px(z(8.0)).min_w_0()
                .rounded(z(7.0)).cursor_pointer().text_color(c("foreground"))
                .hover(|s| s.bg(c("hover")))
                .child(gpui::svg().path("mods/workspace-chrome/terminal.svg").size(z(14.0)).flex_none().text_color(c("muted")))
                .child(div().flex_1().min_w_0().truncate().child(l.clone()))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(pick) = this.web_point_pick.take() {
                        this.send_point_to(&a, &pick.msg, &l, window, cx);
                    }
                }))
        }).collect();
        let copy = div().id(SharedString::from(format!("webpick-{id}-copy")))
            .flex().items_center().gap(z(8.0)).h(z(32.0)).px(z(8.0)).min_w_0()
            .rounded(z(7.0)).cursor_pointer().text_color(c("muted"))
            .hover(|s| s.bg(c("hover")).text_color(c("foreground")))
            .child(gpui::svg().path("mods/workspace-chrome/files.svg").size(z(14.0)).flex_none().text_color(c("muted")))
            .child(div().flex_1().min_w_0().truncate().child("Copy to clipboard"))
            .on_click(cx.listener(move |this, _, _w, cx| {
                if let Some(pick) = this.web_point_pick.take() {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(pick.msg));
                }
                cx.notify();
            }));
        let panel = div().id(SharedString::from(format!("webpick-menu-{id}")))
            .flex().flex_col().min_w(z(230.0)).max_w(z(320.0)).max_h(z(360.0)).overflow_y_scroll()
            .bg(c("popover")).border_1().border_color(c("border"))
            .rounded(z(10.0)).shadow_lg().p(z(5.0)).text_size(z(12.5))
            .on_mouse_down_out(cx.listener(|this, _, _w, cx| { this.web_point_pick = None; cx.notify(); }))
            .child(header)
            .children(rows)
            .child(div().h(px(1.0)).my(z(4.0)).mx(z(6.0)).bg(c("border")))
            .child(copy);
        let pb = self.web_point_bounds.borrow().get(id).cloned();
        let mut anchored = gpui::anchored().anchor(gpui::Anchor::TopRight)
            .snap_to_window_with_margin(px(8.0)).offset(gpui::point(px(0.0), z(4.0)));
        anchored = match pb {
            Some(b) => anchored.attach(b, gpui::Anchor::BottomRight),
            None => anchored.position_mode(gpui::AnchoredPositionMode::Local).offset(gpui::point(px(0.0), z(28.0))),
        };
        Some(gpui::deferred(anchored.child(panel)).with_priority(2).into_any_element())
    }

    /// The "Allowed sites" manager popover (opened from the ⋯ menu), when open: a
    /// title with a close button, a one-line explainer, a text field (type a URL,
    /// Enter or + to add), the list with per-row remove, and Clear all / Done.
    fn render_web_allow_popover(&self, id: &str, _effective: &str, cx: &Context<Self>) -> Option<AnyElement> {
        use settings::z;
        if self.web_allow_open.as_deref() != Some(id) {
            return None;
        }
        let hosts = web_allowed_hosts();
        // Title + close.
        let header = div().flex().items_center().justify_between().gap(z(8.0)).px(z(8.0)).pt(z(6.0)).pb(z(2.0))
            .child(div().text_size(z(13.0)).font_weight(FontWeight::SEMIBOLD).text_color(c("foreground")).child("Allowed sites"))
            .child(
                div().id(SharedString::from(format!("weballow-close-{id}")))
                    .flex_none().size(z(22.0)).flex().items_center().justify_center()
                    .rounded(z(5.0)).cursor_pointer().hover(|s| s.bg(c("hover")))
                    .child(gpui::svg().path("mods/workspace-chrome/x.svg").size(z(13.0)).text_color(c("dim")))
                    .on_click(cx.listener(|this, _, _w, cx| { this.web_allow_open = None; this.web_allow_input = None; cx.notify(); })),
            );
        let blurb = div().px(z(8.0)).pb(z(8.0)).text_size(z(11.5)).text_color(c("dim"))
            .child("While this list has sites, the browser opens only them and blocks the rest. Remove a site to stop allowing it; an empty list allows every site.");
        // Add-a-URL field: a text input with a trailing +, matching the address bar.
        let label = div().px(z(8.0)).pb(z(3.0)).text_size(z(11.5)).text_color(c("dim")).child("Add URL");
        let input_el = match self.web_allow_input.as_ref() {
            Some(st) => div().flex_1().min_w_0().overflow_hidden().child(Input::new(st)).into_any_element(),
            None => div().flex_1().min_w_0().text_color(c("dim")).child("example.com").into_any_element(),
        };
        let plus_btn = div().id(SharedString::from(format!("weballow-plus-{id}")))
            .flex_none().size(z(22.0)).flex().items_center().justify_center()
            .rounded(z(5.0)).cursor_pointer().hover(|s| s.bg(c("hover")))
            .child(gpui::svg().path("mods/workspace-chrome/plus.svg").size(z(13.0)).flex_none().text_color(c("muted")))
            .on_click(cx.listener(|this, _, window, cx| {
                if let Some(st) = this.web_allow_input.clone() {
                    let raw = st.read(cx).value().to_string();
                    this.add_allowed_host(&raw, cx);
                    st.update(cx, |s, cx| s.set_value("", window, cx));
                }
            }));
        let add_field = div().mx(z(6.0)).mb(z(6.0)).flex().items_center().gap(z(6.0)).h(z(30.0)).pl(z(10.0)).pr(z(4.0))
            .rounded(z(8.0)).bg(c("raised")).border_1().border_color(c("border")).hover(|s| s.border_color(c("accent")))
            .text_size(z(13.0)).child(input_el).child(plus_btn);
        let rows: Vec<_> = hosts.iter().map(|h| {
            let gone = h.clone();
            div().id(SharedString::from(format!("weballow-{id}-{h}")))
                .flex().items_center().justify_between().gap(z(8.0)).h(z(31.0)).px(z(8.0)).min_w_0()
                .rounded(z(7.0)).text_color(c("foreground")).hover(|s| s.bg(c("hover")))
                .child(div().flex_1().min_w_0().truncate().child(h.clone()))
                .child(
                    div().id(SharedString::from(format!("weballow-rm-{id}-{h}")))
                        .flex_none().size(z(20.0)).flex().items_center().justify_center()
                        .rounded(z(5.0)).cursor_pointer()
                        .hover(|s| s.bg(c("hover")))
                        .child(gpui::svg().path("mods/workspace-chrome/x.svg").size(z(12.0)).text_color(c("dim")))
                        .on_click(cx.listener(move |_this, _, _w, cx| {
                            let next: Vec<String> = web_allowed_hosts().into_iter().filter(|x| !x.eq_ignore_ascii_case(&gone)).collect();
                            web_set_allowed_hosts(&next);
                            cx.notify();
                        })),
                )
        }).collect();
        // Footer: Clear all (left, only when there's something) + Done (right).
        let clear_all = (!hosts.is_empty()).then(|| {
            div().id(SharedString::from(format!("weballow-clear-{id}")))
                .px(z(8.0)).py(z(5.0)).rounded(z(6.0)).cursor_pointer()
                .text_size(z(12.0)).text_color(c("ansi1")).hover(|s| s.bg(c("hover")))
                .child("Clear all")
                .on_click(cx.listener(|_t, _, _w, cx| { web_set_allowed_hosts(&[]); cx.notify(); }))
        });
        let done = div().id(SharedString::from(format!("weballow-done-{id}")))
            .px(z(12.0)).py(z(5.0)).rounded(z(6.0)).cursor_pointer()
            .bg(c("accent")).text_color(c("accent_foreground")).text_size(z(12.0)).font_weight(FontWeight::SEMIBOLD)
            .hover(|s| s.opacity(0.9)).child("Done")
            .on_click(cx.listener(|this, _, _w, cx| { this.web_allow_open = None; this.web_allow_input = None; cx.notify(); }));
        let footer = div().flex().items_center().justify_between().gap(z(8.0)).px(z(6.0)).pt(z(8.0)).pb(z(2.0))
            .child(div().flex().items_center().children(clear_all))
            .child(done);
        let panel = div().id(SharedString::from(format!("weballow-menu-{id}")))
            .flex().flex_col().min_w(z(320.0)).max_w(z(360.0)).max_h(z(460.0)).overflow_y_scroll()
            .bg(c("popover")).border_1().border_color(c("border"))
            .rounded(z(10.0)).shadow_lg().p(z(5.0)).text_size(z(12.5))
            .on_mouse_down_out(cx.listener(|this, _, _w, cx| { this.web_allow_open = None; this.web_allow_input = None; cx.notify(); }))
            .child(header)
            .child(blurb)
            .child(label)
            .child(add_field)
            .children(rows)
            .child(footer);
        let ab = self.web_more_bounds.borrow().get(id).cloned();
        let mut anchored = gpui::anchored().anchor(gpui::Anchor::TopRight)
            .snap_to_window_with_margin(px(8.0)).offset(gpui::point(px(0.0), z(4.0)));
        anchored = match ab {
            Some(b) => anchored.attach(b, gpui::Anchor::BottomRight),
            None => anchored.position_mode(gpui::AnchoredPositionMode::Local).offset(gpui::point(px(0.0), z(28.0))),
        };
        Some(gpui::deferred(anchored.child(panel)).with_priority(2).into_any_element())
    }

    /// The address-bar history-autocomplete dropdown for tab `id`, when open.
    fn render_web_suggestions(&self, id: &str, cx: &Context<Self>) -> Option<AnyElement> {
        use settings::z;
        if self.web_sugg_open.as_deref() != Some(id) || self.web_sugg_query.is_empty() {
            return None;
        }
        let sel = self.web_sugg_sel;
        let mut rows: Vec<AnyElement> = self.web_sugg.iter().enumerate().map(|(i, e)| {
            let (go_pane, go_url) = (id.to_string(), e.url.clone());
            let display = e.url.trim_start_matches("https://").trim_start_matches("http://").trim_end_matches('/').to_string();
            let title = e.title.clone();
            let has_title = !title.trim().is_empty();
            // The site's real favicon (by host) if we have it, else a globe.
            let icon = web_host(&e.url).and_then(|h| self.web_favicon_img.get(&h).cloned());
            let icon_el = match icon {
                Some(img) => gpui::img(img).size(z(14.0)).flex_none().into_any_element(),
                None => gpui::svg().path("mods/my-sheet-tabs/globe.svg").size(z(14.0)).flex_none().text_color(c("muted")).into_any_element(),
            };
            div()
                .id(SharedString::from(format!("web-sugg-{id}-{i}")))
                .flex().items_center().gap(z(9.0)).h(z(32.0)).px(z(10.0)).min_w_0()
                .rounded(z(7.0)).cursor_pointer()
                .when(sel == Some(i), |d| d.bg(c("selected")))
                .hover(|s| s.bg(c("hover")))
                .child(icon_el)
                // Title first (prominent), then a dim "— url"; url-only when no title.
                .when(has_title, |d| d.child(
                    div().flex_none().max_w(gpui::relative(0.5)).truncate().text_size(z(12.5)).text_color(c("foreground")).child(title),
                ))
                .when(has_title, |d| d.child(div().flex_none().text_size(z(12.0)).text_color(c("dim")).child("—")))
                .child(div().flex_1().min_w_0().truncate().text_size(z(12.0)).text_color(c("dim")).child(display))
                // mouse-down (not click) so it fires before the bar blurs.
                .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, _, window, cx| {
                    this.web_sugg_open = None;
                    this.web_sugg_sel = None;
                    this.run("web.go", json!({ "id": go_pane, "url": go_url }), window, cx);
                }))
                .into_any_element()
        }).collect();
        // "Search the web" for the typed text (web.go searches a non-URL).
        let (sq_pane, sq_query) = (id.to_string(), self.web_sugg_query.clone());
        rows.push(
            div()
                .id(SharedString::from(format!("web-sugg-{id}-search")))
                .flex().items_center().gap(z(9.0)).h(z(32.0)).px(z(10.0)).min_w_0()
                .rounded(z(7.0)).cursor_pointer().hover(|s| s.bg(c("hover")))
                .child(gpui::svg().path("mods/workspace-chrome/search.svg").size(z(14.0)).flex_none().text_color(c("muted")))
                .child(div().flex_1().min_w_0().truncate().text_size(z(12.5)).text_color(c("foreground")).child(self.web_sugg_query.clone()))
                .child(div().flex_none().text_size(z(12.0)).text_color(c("dim")).child("Search the web"))
                .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, _, window, cx| {
                    this.web_sugg_open = None;
                    this.web_sugg_sel = None;
                    this.run("web.go", json!({ "id": sq_pane, "url": sq_query }), window, cx);
                }))
                .into_any_element(),
        );
        // Match the dropdown width to the address bar.
        let bounds = self.web_addr_bounds.borrow().get(id).cloned();
        let width = bounds.map(|b| b.size.width).unwrap_or(px(480.0));
        let menu = div().flex().flex_col().gap(z(1.0)).p(z(4.0)).w(width)
            .bg(c("popover")).border_1().border_color(c("border")).rounded(z(10.0)).shadow_lg()
            .children(rows);
        let mut anchored = gpui::anchored().anchor(gpui::Anchor::TopLeft)
            .snap_to_window_with_margin(px(8.0)).offset(gpui::point(px(0.0), z(4.0)));
        anchored = match bounds {
            Some(b) => anchored.attach(b, gpui::Anchor::BottomLeft),
            None => anchored.position_mode(gpui::AnchoredPositionMode::Local).offset(gpui::point(px(0.0), z(30.0))),
        };
        Some(gpui::deferred(anchored.child(menu)).with_priority(2).into_any_element())
    }

    /// The browser's start screen for a blank new tab: one consistent, centered
    /// surface — a title and a shortcut hint (mirroring the "No tabs open"
    /// landing) — with local dev-server and recently-closed suggestions appended
    /// below as an optional section when there are any. There is deliberately
    /// only one layout: the suggestions are extra content in the same frame, not
    /// a second screen, so a new tab always looks like itself.
    fn render_web_start(&self, pane: &str, id: &str, cx: &Context<Self>) -> gpui::Div {
        use settings::z;
        let servers = self.web_space_servers();
        let others = self.web_other_servers();
        // Most-recent first, de-duplicated, capped — for one-click reopen.
        let closed = {
            let mut seen = std::collections::HashSet::new();
            self.web_closed.get(pane).into_iter().flatten().rev()
                .map(|(_, u)| u)
                .filter(|u| seen.insert((*u).clone()))
                .take(6).cloned().collect::<Vec<_>>()
        };
        let has_suggestions = !servers.is_empty() || !others.is_empty() || !closed.is_empty();
        // Use Herdr's own Space label (e.g. "~" for home, matching the sidebar)
        // rather than inventing one from the folder's last path component.
        let space_name = self
            .model
            .active_space()
            .map(|s| self.model.space_name(s, &home()));
        let this_header = match space_name.as_deref().filter(|n| !n.is_empty()) {
            Some(name) => format!("This space · {name}"),
            None => "This space".to_string(),
        };
        // One server card; `context` (an owning Space name) is prepended to the
        // detail line for servers from other Spaces.
        let card_view = |card: WebServerCard, context: Option<&str>| {
            let server = card.server;
            let pane_s = pane.to_string();
            let url = server.url();
            let primary = card.title.clone().unwrap_or_else(|| server.address());
            let detail = match card.title {
                Some(_) => format!("{} · {}", server.address(), server.process),
                None => server.process.clone(),
            };
            let secondary = match context {
                Some(space) => format!("{space} · {detail}"),
                None => detail,
            };
            let icon = match card.favicon {
                Some(img) => gpui::img(img).size(z(16.0)).into_any_element(),
                None => gpui::svg().path("icons/globe.svg").size(z(16.0)).text_color(c("muted")).into_any_element(),
            };
            div()
                .id(SharedString::from(format!("web-srv-{id}-{}", server.port)))
                .flex().items_center().gap(z(12.0))
                .h(z(54.0)).px(z(12.0))
                .rounded(z(10.0)).bg(c("raised"))
                .border_1().border_color(c("border"))
                .cursor_pointer()
                .hover(|s| s.border_color(c("accent")))
                .child(
                    div().flex_none().size(z(34.0)).flex().items_center().justify_center()
                        .rounded(z(8.0)).bg(c("background")).overflow_hidden()
                        .child(icon),
                )
                .child(
                    div().flex_1().min_w_0().flex().flex_col().gap(z(2.0))
                        .child(
                            div().truncate().text_size(z(13.0)).text_color(c("foreground"))
                                .child(primary),
                        )
                        .child(
                            div().flex().items_center().gap(z(6.0))
                                .child(div().flex_none().size(z(6.0)).rounded_full().bg(c("ansi2")))
                                .child(
                                    div().min_w_0().truncate().text_size(z(12.0)).text_color(c("muted"))
                                        .child(secondary),
                                ),
                        ),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    let t = this.web_tab_for(&pane_s, window, cx);
                    this.run("web.go", json!({ "id": t, "url": url }), window, cx);
                }))
        };
        let section_header = |text: String| {
            div().w_full().px(z(4.0)).pb(z(4.0))
                .text_size(z(11.5)).font_weight(FontWeight::MEDIUM)
                .text_color(c("muted")).child(text)
        };

        // The header: the same centered title + shortcut hint whether or not
        // there are suggestions below — the new tab's fixed identity. Matches the
        // "No tabs open" landing's title + hint shape.
        let hint = format!("Press {} to type an address.", crate::keys::shortcut_label("cmd-l"));
        let head = div()
            .w_full().flex().flex_col().items_center().gap(z(6.0))
            .text_center().whitespace_normal()
            .child(div().text_size(z(16.0)).font_weight(FontWeight::SEMIBOLD)
                .text_color(c("foreground")).child("New tab"))
            .child(div().w_full().text_size(z(13.0)).text_color(c("muted")).child(hint));

        let mut col = div()
            .w_full().max_w(z(520.0))
            .flex().flex_col().items_center().gap(z(20.0))
            .px(z(24.0)).py(z(24.0))
            .child(head);

        if has_suggestions {
            let mut list = div().w_full().flex().flex_col().gap(z(8.0));
            if !servers.is_empty() {
                list = list
                    .child(section_header(this_header))
                    .children(servers.into_iter().map(|card| card_view(card, None)));
            }
            if !others.is_empty() {
                list = list
                    .child(div().h(z(8.0)))
                    .child(section_header("Other spaces".to_string()))
                    .children(others.into_iter().map(|(name, card)| card_view(card, Some(&name))));
            }
            // "Recently closed": one row per closed URL, newest first, to reopen it
            // in this tab. Clicking also drops it from the ⌘⇧T reopen stack.
            if !closed.is_empty() {
                let closed_row = |url: String| {
                    let (scope, u) = (pane.to_string(), url.clone());
                    let primary = web_host(&url).unwrap_or_else(|| url.clone());
                    // Show the decoded URL, not raw percent-escapes like %E3%85%8E.
                    let shown = web_display_url(&url);
                    div()
                        .id(SharedString::from(format!("web-closed-{id}-{url}")))
                        .flex().items_center().gap(z(10.0))
                        .h(z(34.0)).px(z(10.0))
                        .rounded(z(8.0)).cursor_pointer()
                        .hover(|s| s.bg(c("hover")))
                        .child(gpui::svg().path("mods/workspace-chrome/clock.svg").size(z(13.0)).flex_none().text_color(c("dim")))
                        .child(div().flex_none().text_size(z(12.5)).text_color(c("foreground")).child(primary))
                        .child(div().flex_1().min_w_0().truncate().text_size(z(11.5)).text_color(c("dim")).child(shown))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(list) = this.web_closed.get_mut(&scope) {
                                list.retain(|(_, x)| x != &u);
                            }
                            let t = this.web_tab_for(&scope, window, cx);
                            this.run("web.go", json!({ "id": t, "url": u }), window, cx);
                        }))
                };
                list = list
                    .child(div().h(z(8.0)))
                    .child(section_header("Recently closed".to_string()))
                    .children(closed.into_iter().map(closed_row));
            }
            col = col.child(list);
        }

        // One centered frame — vertically and horizontally — like Herdr's other
        // empty states, whether it holds just the hint or the hint plus a list.
        div()
            .flex_1().min_h_0().flex().flex_col().items_center().justify_center()
            .overflow_hidden()
            .child(col)
    }

    fn render_web_find_bar(&self, id: &str, cx: &Context<Self>) -> Option<AnyElement> {
        use settings::z;
        if self.web_find_open.as_deref() != Some(id) {
            return None;
        }
        let find_input = self.web_find_inputs.get(id).cloned();
        let inner = match &find_input {
            Some(st) => div().flex_1().min_w_0().overflow_hidden().child(Input::new(st)).into_any_element(),
            None => div().flex_1().into_any_element(),
        };
        let find_btn = |key: &str, icon: &'static str, fid: String, back: bool| {
            div().id(SharedString::from(format!("webfind-{id}-{key}")))
                .size(z(24.0)).flex_none().flex().items_center().justify_center()
                .rounded_md().cursor_pointer().text_color(c("muted"))
                .hover(|s| s.bg(c("hover")).text_color(c("foreground")))
                .child(gpui::svg().path(icon).size(z(14.0)).text_color(c("muted")))
                .on_click(cx.listener(move |this, _, _w, cx| {
                    let q = this.web_find_inputs.get(&fid).map(|i| i.read(cx).value().to_string()).unwrap_or_default();
                    #[cfg(target_os = "macos")]
                    if let Some(wv) = this.webviews.get(&fid) { wv.find(&q, back); this.nudge_webview_present(cx); }
                    let _ = (q, back);
                }))
        };
        // Match position/count "cur/total" reported by the find JS.
        let count_label = self.web_find_count.get(id).map(|(cur, total)| {
            div().flex_none().px(z(4.0)).text_size(z(12.0)).text_color(c("dim")).child(format!("{cur}/{total}"))
        });
        let fclose = id.to_string();
        // Same height as the other chrome rows; no border (the chrome wrapper
        // draws the single divider between the whole chrome block and the page).
        Some(div().flex_none().h(z(38.0)).w_full().min_w_0()
            .flex().items_center().gap(z(6.0)).px(z(10.0))
            .bg(c("background"))
            .child(
                // Match the address bar's input: same radius, height, and hover accent.
                div().flex_1().min_w_0().h(z(28.0)).px(z(10.0)).flex().items_center()
                    .rounded(z(8.0)).bg(c("raised")).border_1().border_color(c("border"))
                    .hover(|s| s.border_color(c("accent")))
                    .text_size(z(13.0)).child(inner),
            )
            .children(count_label)
            .child(find_btn("prev", "mods/workspace-chrome/chevron-left.svg", id.to_string(), true))
            .child(find_btn("next", "mods/workspace-chrome/chevron-right.svg", id.to_string(), false))
            .child(
                div().id(SharedString::from(format!("webfind-{id}-close")))
                    .size(z(24.0)).flex_none().flex().items_center().justify_center()
                    .rounded_md().cursor_pointer().text_color(c("muted"))
                    .hover(|s| s.bg(c("hover")).text_color(c("foreground")))
                    .child(gpui::svg().path("mods/workspace-chrome/x.svg").size(z(13.0)).text_color(c("muted")))
                    .on_click(cx.listener(move |this, _, _w, cx| {
                        #[cfg(target_os = "macos")]
                        if let Some(wv) = this.webviews.get(&fclose) { wv.find_clear(); }
                        this.web_find_count.remove(&fclose);
                        this.web_find_open = None;
                        cx.notify();
                    })),
            )
            .into_any_element())
    }

    fn render_block(&self, n: &Node, content: &Content, focused: &HashSet<String>, scope: corners::Scope<'_>, rendered_dividers: &mut HashSet<(String, usize)>, cx: &mut Context<Self>) -> AnyElement {
        match content {
            Content::Terminal { .. } => match self.pane_term(&n.id) {
                Some(t) => {
                    let id = n.id.clone();
                    div()
                        .size_full()
                        .on_any_mouse_down(cx.listener(move |this, _, _, cx| {
                            // Overlay terminals keep their own focus; chrome blocks share the pane focus API.
                            if this.focused_pane.as_deref() != Some(id.as_str())
                                && (this.model.tab_of(&id).is_some() || terminal_block(this.shown_chrome(), Some(&id)).is_some())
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
            Content::Web { url } => {
                // Per active center tab, so each tab shows its own local browser.
                let pane = self.web_pane_scope(&n.id);
                // Created in ensure_web_inputs (render_block has only `&self`).
                let pane_focus = self.web_pane_focus.get(&pane).cloned();
                let z = settings::z;
                // Tabs within this pane; the active one is shown, others stay alive
                // and hidden. The active tab id keys its WebView/input/URL.
                let tabs = self.web_tabs.get(&pane).cloned().unwrap_or_default();
                let id = self.web_active.get(&pane).cloned().unwrap_or_else(|| pane.clone());
                // This browser fills one layout pane (`n.id`); reuse herdr's pane
                // zoom to maximize it within the tab, like a terminal pane. Only
                // offered when the tab holds more than one pane (zoom is otherwise
                // a no-op).
                let node_id = n.id.clone();
                let (multi_pane, is_zoomed) = self.model.active_tab().map_or((false, false), |t| {
                    (t.root.panes().len() > 1, t.zoomed.as_deref() == Some(node_id.as_str()))
                });
                // The live URL for this session overrides the layout block's URL
                // once the person navigates. Empty means the start screen, with no
                // native view created yet (a GPUI overlay can't cover a WebView,
                // which sits above the Metal layer, so the page must not exist).
                // A pane with every tab closed shows the start screen (and its "+"
                // opens a new tab), regardless of the layout node's stored URL.
                let no_tabs = tabs.is_empty();
                let base = if id == pane { url.clone() } else { String::new() };
                let effective = self.web_urls.borrow().get(&id).cloned().unwrap_or(base);
                let has_page = !no_tabs && !effective.trim().is_empty();
                // Back/forward enable from the native view's history; nothing to
                // navigate on the start screen.
                #[cfg(target_os = "macos")]
                let (can_back, can_forward) = self
                    .webviews
                    .get(&id)
                    .map_or((false, false), |wv| (wv.can_back(), wv.can_forward()));
                #[cfg(not(target_os = "macos"))]
                let (can_back, can_forward) = (false, false);
                // Active tab loading → the reload button shows a stop (×) instead.
                #[cfg(target_os = "macos")]
                let nav_loading = self.webviews.get(&id).is_some_and(|wv| wv.is_loading());
                #[cfg(not(target_os = "macos"))]
                let nav_loading = false;

                // Built before `nav_button` (which borrows `cx`) since it needs `cx`.
                let sugg_dropdown = self.render_web_suggestions(&id, cx);
                // A herdr-drawn toolbar (GPUI, so it keeps the keyboard and the
                // native look): back / forward / reload and a clickable address
                // bar. In-page typing goes to the native view, which can't hold
                // the keyboard here, so navigation is driven from this chrome.
                let nav_button = |icon: &'static str, elem: String, act: NavAct, enabled: bool, isize: f32| {
                    let pane_id = id.clone();
                    let ink = if enabled { c("muted") } else { c("dim") };
                    let glyph = gpui::svg().path(icon).size(z(isize)).flex_none().text_color(ink);
                    let base = div()
                        .id(SharedString::from(format!("web-{elem}")))
                        .size(z(24.0)).flex_none()
                        .flex().items_center().justify_center()
                        .rounded_md();
                    if enabled {
                        base.text_color(c("muted")).cursor_pointer()
                            .hover(|s| s.bg(c("hover")).text_color(c("foreground")))
                            .child(glyph)
                            .on_click(cx.listener(move |this, _, _w, cx| this.web_nav(&pane_id, act, cx)))
                    } else {
                        base.opacity(0.4).child(glyph)
                    }
                };
                // Inline address bar: a real GPUI text input (keeps the keyboard,
                // Korean/IME, and no dialog). Clicking it pulls focus back from any
                // page that grabbed it; Enter navigates (wired in ensure_web_inputs).
                let addr_inner = match self.web_inputs.get(&id) {
                    Some(state) => div().flex_1().min_w_0().overflow_hidden().child(Input::new(state)).into_any_element(),
                    None => div().flex_1().min_w_0().text_color(c("dim")).child("Search or enter address").into_any_element(),
                };
                // An "open in external browser" affordance that fades in when the
                // address bar is hovered (right edge of the bar).
                let addr_group = SharedString::from(format!("web-addr-grp-{id}"));
                let ext_url = effective.clone();
                // A bare icon (no hover chip — it already sits inside the address bar),
                // the same 16px as the toolbar icons, 8px off the text; the bar's own
                // right padding mirrors the text's left inset so it sits symmetrically.
                let ext_icon = has_page.then(|| {
                    div()
                        .id(SharedString::from(format!("web-{id}-ext")))
                        .flex_none().ml(z(8.0))
                        .flex().items_center()
                        .cursor_pointer()
                        .opacity(0.0).group_hover(addr_group.clone(), |s| s.opacity(1.0))
                        .tooltip(|_w, cx| cx.new(|_| TextTooltip("Open in external browser".into())).into())
                        .child(gpui::svg().path("mods/workspace-chrome/external.svg").size(z(16.0)).flex_none().text_color(c("muted")))
                        .on_click(cx.listener(move |_this, _, _w, _cx| {
                            crate::links::open(&crate::links::Target::Url(ext_url.clone()));
                        }))
                });
                // Address-bar history autocomplete: a dropdown of matching visited
                // pages (+ a "Search the web" row), anchored under the bar and sized
                // to it. Click or ↑/↓+Enter to go.
                let addr_store = self.web_addr_bounds.clone();
                let addr_probe_key = id.clone();
                let addr_probe = gpui::canvas(
                    move |b, _w, _cx| { addr_store.borrow_mut().insert(addr_probe_key.clone(), b); },
                    |_, _: (), _, _| {},
                ).absolute().top_0().left_0().size_full();
                let kb_pane = id.clone();
                let addr = div()
                    .id(SharedString::from(format!("web-{id}-addr")))
                    .group(addr_group.clone())
                    .relative()
                    .flex_1().min_w_0().ml(z(4.0))
                    .h(z(28.0)).px(z(10.0))
                    .flex().items_center()
                    .rounded(z(8.0)).bg(c("raised"))
                    .border_1().border_color(c("border"))
                    .text_size(z(13.0))
                    .hover(|s| s.border_color(c("accent")))
                    // ↑/↓ move through suggestions, Esc closes; Enter is left to the
                    // input (its PressEnter uses the selected suggestion, if any).
                    .capture_key_down(cx.listener(move |this, ev: &gpui::KeyDownEvent, _window, cx| {
                        if this.web_sugg_open.as_deref() != Some(kb_pane.as_str()) || this.web_sugg.is_empty() {
                            return;
                        }
                        let n = this.web_sugg.len();
                        match ev.keystroke.key.as_str() {
                            "down" => {
                                this.web_sugg_sel = Some(this.web_sugg_sel.map_or(0, |i| (i + 1).min(n - 1)));
                                cx.notify();
                                cx.stop_propagation();
                            }
                            "up" => {
                                this.web_sugg_sel = match this.web_sugg_sel {
                                    None | Some(0) => None,
                                    Some(i) => Some(i - 1),
                                };
                                cx.notify();
                                cx.stop_propagation();
                            }
                            "escape" => {
                                this.web_sugg_open = None;
                                this.web_sugg_sel = None;
                                cx.notify();
                                cx.stop_propagation();
                            }
                            _ => {}
                        }
                    }))
                    .child(addr_probe)
                    .child(addr_inner)
                    .children(ext_icon)
                    .children(sugg_dropdown);
                // The "Point at items" tool: toggles an in-page element picker; the
                // clicked element's context is sent to the active agent. Disabled with
                // nothing real to point at: an empty start tab, or a built-in error
                // page (its elements aren't the site's).
                #[cfg(target_os = "macos")]
                let error_showing = self.webviews.get(&id).is_some_and(|wv| wv.is_error_showing());
                #[cfg(not(target_os = "macos"))]
                let error_showing = false;
                let can_point = has_page && !error_showing;
                let point_on = self.web_point.contains(&id);
                let point_pane = id.clone();
                let point_ink = if point_on { c("accent") } else { c("muted") };
                let point_base = div()
                    .id(SharedString::from(format!("web-{id}-point")))
                    .relative()
                    .size(z(24.0)).flex_none().flex().items_center().justify_center()
                    .rounded_md();
                let point_btn = if !can_point {
                    point_base.opacity(0.4)
                        .child(gpui::svg().path("mods/workspace-chrome/pointer.svg").size(z(16.0)).text_color(c("dim")))
                } else {
                    // A probe so the "which agent?" picker can anchor to this button.
                    let pt_store = self.web_point_bounds.clone();
                    let pt_key = id.clone();
                    let pt_probe = gpui::canvas(
                        move |b, _w, _cx| { pt_store.borrow_mut().insert(pt_key.clone(), b); },
                        |_, _: (), _, _| {},
                    ).absolute().top_0().left_0().size_full();
                    let mut b = point_base.cursor_pointer().text_color(point_ink)
                        .hover(|s| s.bg(c("hover")).text_color(c("foreground")))
                        .tooltip(|_w, cx| cx.new(|_| TextTooltip("Point at an element for the agent".into())).into())
                        .child(pt_probe)
                        .child(gpui::svg().path("mods/workspace-chrome/pointer.svg").size(z(16.0)).text_color(point_ink))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let now = !this.web_point.contains(&point_pane);
                            if now { this.web_point.insert(point_pane.clone()); } else { this.web_point.remove(&point_pane); }
                            #[cfg(target_os = "macos")]
                            if let Some(wv) = this.webviews.get(&point_pane) { wv.set_point_mode(now); }
                            #[cfg(target_os = "macos")]
                            if now { this.poll_web_point(cx); }
                            // Hold GPUI focus while picking, so Esc cancels Point mode.
                            if now { this.focus_web_pane(&point_pane, window, cx); }
                            cx.notify();
                        }));
                    if point_on {
                        b = b.bg(c("raised"));
                    }
                    b = b.children(self.render_web_point_pick(&id, cx));
                    b
                };
                // The "⋯" more menu: browser options (opens a dropdown below the button).
                let more_open = self.web_more_menu.as_deref() == Some(id.as_str());
                let more_store = self.web_more_bounds.clone();
                let more_key = id.clone();
                let more_probe = gpui::canvas(
                    move |b, _w, _cx| { more_store.borrow_mut().insert(more_key.clone(), b); },
                    |_, _: (), _, _| {},
                ).absolute().top_0().left_0().size_full();
                let more_toggle = id.clone();
                let mut more_btn = div()
                    .id(SharedString::from(format!("web-{id}-more")))
                    .relative()
                    .size(z(24.0)).flex_none().flex().items_center().justify_center()
                    .rounded_md().cursor_pointer()
                    .text_color(if more_open { c("foreground") } else { c("muted") })
                    .hover(|s| s.bg(c("hover")).text_color(c("foreground")))
                    .tooltip(|_w, cx| cx.new(|_| TextTooltip("More".into())).into())
                    .child(more_probe)
                    .child(gpui::svg().path("mods/workspace-chrome/more.svg").size(z(16.0)).flex_none()
                        .text_color(if more_open { c("foreground") } else { c("muted") }))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        // Toggle: close if open; if a click-outside just closed it on
                        // this same mouse-down, leave it closed instead of reopening.
                        let just_dismissed = this.web_menu_dismiss_at.is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(300));
                        this.web_menu_dismiss_at = None;
                        this.web_more_sub = None;
                        this.web_more_menu = if this.web_more_menu.as_deref() == Some(more_toggle.as_str()) || just_dismissed {
                            None
                        } else {
                            // Hold GPUI focus while the menu is open, so Esc closes it.
                            this.focus_web_pane(&more_toggle, window, cx);
                            Some(more_toggle.clone())
                        };
                        cx.notify();
                    }));
                more_btn = more_btn.children(self.render_web_more_menu(&id, &effective, has_page, cx));
                // The "Allowed sites" manager popover (opened from the ⋯ menu).
                more_btn = more_btn.children(self.render_web_allow_popover(&id, &effective, cx));
                // A sheet-tabs-style tab bar: the active tab is the content's color
                // with a rounded top and curved "feet", so it reads as one surface
                // with the page below; inactive tabs sit on the bar behind it.
                // Count tabs scrolled out of view on each side (from the previous
                // frame's measured bounds), to show "N more" indicators like herdr.
                let scroll = self.web_tab_scroll.get(&pane).cloned().unwrap_or_else(ScrollHandle::new);
                let (mut hidden_left, mut hidden_right) = (0usize, 0usize);
                let vp = scroll.bounds();
                // `bounds_for_item` returns content-space (unscrolled) bounds; the
                // on-screen position is `origin + offset` (offset.x is <= 0 when
                // scrolled right). Match herdr's `hidden()`: a tab counts as hidden on
                // a side when it is *at least partly* scrolled off that edge.
                let off = scroll.offset();
                if vp.size.width > px(1.0) {
                    // The content extent is fixed in content space (independent of the
                    // scroll offset). Only look for hidden tabs when the strip actually
                    // overflows — otherwise overscroll on a fitting strip would flicker
                    // the pills in and out.
                    let (mut lo, mut hi): (Option<Pixels>, Option<Pixels>) = (None, None);
                    for i in 0..tabs.len() {
                        if let Some(b) = scroll.bounds_for_item(i) {
                            let (l, r) = (b.origin.x, b.origin.x + b.size.width);
                            lo = Some(lo.map_or(l, |v| if l < v { l } else { v }));
                            hi = Some(hi.map_or(r, |v| if r > v { r } else { v }));
                        }
                    }
                    let overflows = matches!((lo, hi), (Some(l), Some(h)) if h - l > vp.size.width + px(1.0));
                    if overflows {
                        for i in 0..tabs.len() {
                            if let Some(b) = scroll.bounds_for_item(i) {
                                let left = b.origin.x + off.x;
                                let right = left + b.size.width;
                                if left < vp.origin.x - px(1.0) {
                                    hidden_left += 1;
                                } else if right > vp.origin.x + vp.size.width + px(1.0) {
                                    hidden_right += 1;
                                }
                            }
                        }
                    }
                }
                // Tabs sit right after the title and the "+" right after them; the
                // strip shrinks and scrolls only when the tabs overflow. Tabs are
                // vertically centered in the header so they line up with the "Browser"
                // title and the other panels' titles.
                let mut row = div()
                    .id("webtabs-scroll")
                    .track_scroll(&scroll)
                    // Content-sized (not flex-grow) so the tabs — and the "+" after
                    // them — hug the left; it shrinks and scrolls only once the tabs
                    // would overflow the header.
                    .min_w_0().overflow_x_scroll()
                    .flex().flex_row().items_center().gap(z(2.0));
                for t in &tabs {
                    row = row.child(self.render_web_tab_chip(&pane, t, *t == id, &url, cx));
                }
                let new_pane = pane.clone();
                // A 26px square (rounded 6) new-tab button, vertically centered.
                let new_btn = div()
                    .id("webtab-new")
                    .flex_none().size(z(26.0)).flex().items_center().justify_center()
                    .rounded(z(6.0)).cursor_pointer().text_color(c("muted"))
                    .hover(|s| s.bg(c("hover")).text_color(c("foreground")))
                    .tooltip(|_w, cx| cx.new(|_| TextTooltip("New tab".into())).into())
                    .child(gpui::svg().path("mods/workspace-chrome/plus.svg").size(z(16.0)).text_color(c("muted")))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.run("web.tab.new", json!({ "pane": new_pane }), w, cx)
                    }));
                // Maximize/restore: reuses herdr's pane zoom (and its icons), so a
                // browser pane behaves like a terminal pane. Hidden when the tab has
                // a single pane, where zoom does nothing.
                let zoom_btn = multi_pane.then(|| {
                    let zpane = node_id.clone();
                    let (icon, tip) = if is_zoomed {
                        ("mods/pane/unzoom.svg", "Restore")
                    } else {
                        ("mods/pane/zoom.svg", "Maximize")
                    };
                    div()
                        .id("webtab-zoom")
                        .flex_none().size(z(26.0)).flex().items_center().justify_center()
                        .rounded(z(6.0)).cursor_pointer().text_color(c("muted"))
                        .hover(|s| s.bg(c("hover")).text_color(c("foreground")))
                        .tooltip(move |_w, cx| cx.new(|_| TextTooltip(tip.into())).into())
                        .child(gpui::svg().path(icon).size(z(15.0)).text_color(c("muted")))
                        .on_click(cx.listener(move |this, _, w, cx| {
                            this.run("pane.zoom", json!({ "pane": zpane }), w, cx)
                        }))
                });
                // "Browser" panel title, matching the other (bare) panels' title: medium
                // weight, 12.5px; the header's gap spaces it from the tabs.
                let title = div()
                    .flex_none().text_size(z(12.5)).font_weight(FontWeight::MEDIUM)
                    .text_color(c("foreground")).child("Browser");
                // "N more" indicators on each side when tabs scroll off-screen;
                // clicking opens a dropdown of the hidden tabs (herdr-style).
                // The ‹N / N› pills float over the edges as absolute overlays, so they
                // take no layout width: the tabs always fill the strip — flush to the
                // "Browser" title on the left and the "+" on the right — and a pill
                // appearing or vanishing while scrolling never shifts the tabs.
                //
                // Each pill sits on an opaque `background` backing (so the translucent
                // `raised` pill reads as a solid button, not revealing the tabs behind
                // it), with the fade placed just *inside* the backing so the tabs still
                // visibly dissolve into it.
                let pill_w = z(44.0);
                let fade = |left: bool| {
                    let opaque = c("background");
                    let clear = c("background").opacity(0.0);
                    let (a, b) = if left { (opaque, clear) } else { (clear, opaque) };
                    div().absolute().top_0().bottom_0().w(z(28.0))
                        .when(left, |d| d.left(pill_w))
                        .when(!left, |d| d.right(pill_w))
                        .bg(linear_gradient(90.0, linear_color_stop(a, 0.0), linear_color_stop(b, 1.0)))
                };
                let edge_pill = |left: bool, pill: AnyElement| {
                    div().absolute().top_0().bottom_0().w(pill_w).bg(c("background")).flex().items_center()
                        .when(left, |d| d.left_0().justify_start().pl(z(2.0)))
                        .when(!left, |d| d.right_0().justify_end().pr(z(2.0)))
                        .child(pill)
                };
                let left_pill = (hidden_left > 0).then(|| edge_pill(true,
                    self.render_web_overflow_pill(&pane, "webtab-more-left", format!("‹ {hidden_left}"), true, tabs[..hidden_left].to_vec(), &url, cx)));
                let right_pill = (hidden_right > 0).then(|| edge_pill(false,
                    self.render_web_overflow_pill(&pane, "webtab-more-right", format!("{hidden_right} ›"), false, tabs[tabs.len() - hidden_right..].to_vec(), &url, cx)));
                let row_area = div()
                    .relative().min_w_0().flex().items_center().overflow_hidden()
                    .child(row)
                    .when(hidden_left > 0, |d| d.child(fade(true)))
                    .when(hidden_right > 0, |d| d.child(fade(false)))
                    .children(left_pill)
                    .children(right_pill);
                // The header matches the other (bare) panels' title row — 32px tall,
                // px14, medium 12.5px — so "Browser" lines up exactly with the "Files"
                // and "Changes" titles; the tabs (26px) center in it. The toolbar below
                // is a touch taller to give the address bar room.
                let header_h = z(32.0);
                let toolbar_h = z(38.0);
                let header = div()
                    .flex_none().h(header_h).w_full().min_w_0().overflow_hidden()
                    .bg(c("background"))
                    .flex().flex_row().items_center().gap(z(8.0))
                    .px(z(14.0))
                    .child(title)
                    .child(row_area)
                    .child(new_btn)
                    // Free space between the tabs/"+" cluster (left) and the
                    // maximize button (far right).
                    .child(div().flex_1().min_w_0())
                    .children(zoom_btn);
                let toolbar = div()
                    .flex_none().h(toolbar_h).min_w_0()
                    .flex().items_center().gap(z(2.0))
                    .px(z(8.0))
                    .child(nav_button("mods/workspace-chrome/arrow-left.svg", format!("{id}-back"), NavAct::Back, can_back, 16.0))
                    .child(nav_button("mods/workspace-chrome/arrow-right.svg", format!("{id}-fwd"), NavAct::Forward, can_forward, 16.0))
                    // While loading, the reload button becomes a stop (×) button.
                    .child(if nav_loading {
                        nav_button("mods/workspace-chrome/x.svg", format!("{id}-stop"), NavAct::Stop, true, 16.0)
                    } else {
                        nav_button("mods/workspace-chrome/rotate-cw.svg", format!("{id}-reload"), NavAct::Reload, has_page, 16.0)
                    })
                    .child(addr)
                    .child(point_btn)
                    .child(more_btn);

                // The body: the native page (GPUI positions it to this element and
                // owns its cursor/focus/order) or the start screen. The WebView is
                // created in `ensure_webviews` before this runs.
                #[cfg(target_os = "macos")]
                let page_el: Option<NativeView> =
                    if has_page { self.webviews.get(&id).map(|wv| wv.element()) } else { None };
                #[cfg(not(target_os = "macos"))]
                let page_el: Option<NativeView> = None;
                let vp = self.web_viewport.get(&id).copied().unwrap_or(Viewport::Responsive);
                let body = if has_page {
                    match vp {
                        // Fill the whole panel.
                        Viewport::Responsive => div()
                            .flex_1().min_w_0().min_h_0().overflow_hidden()
                            .children(page_el),
                        // Device width: center the page at a fixed width, letterboxed.
                        Viewport::Width(w) => div()
                            .flex_1().min_w_0().min_h_0().overflow_hidden()
                            .flex().flex_col().items_center().bg(c("chrome"))
                            .child(
                                div().w(px(w)).max_w_full().h_full().flex_none()
                                    .overflow_hidden().bg(c("background")).children(page_el),
                            ),
                    }
                } else if no_tabs {
                    // Every tab closed: a clean panel empty state, matching herdr's
                    // "No space open" (a title and the shortcut to open a tab, no
                    // button). The new-tab start page belongs to an actual tab, not here.
                    let hint = format!("Press {} to open a tab.", crate::keys::shortcut_label("cmd-t"));
                    div()
                        .flex_1().flex().items_center().justify_center()
                        .child(div().w_full().max_w(z(420.0)).min_w_0()
                            .flex().flex_col().items_center().gap(z(8.0))
                            .p(z(12.0)).text_center().whitespace_normal()
                            .child(div().text_size(z(16.0)).font_weight(FontWeight::SEMIBOLD)
                                .text_color(c("foreground")).child("No tabs open"))
                            .child(div().w_full().text_size(z(13.0)).text_color(c("muted")).child(hint)))
                } else {
                    // A new, blank tab (has a toolbar): one consistent start screen —
                    // a centered title and hint, with dev-server and recently-closed
                    // suggestions below as an optional section (never a separate layout).
                    self.render_web_start(&pane, &id, cx)
                };

                // The find-in-page bar (below the toolbar) when open for this tab.
                let find_bar = self.render_web_find_bar(&id, cx);

                // A thin load-progress bar under the toolbar (Chrome-style).
                #[cfg(target_os = "macos")]
                let progress_bar = {
                    let (loading, prog) = self.webviews.get(&id).map_or((false, 0.0), |wv| (wv.is_loading(), wv.loading_progress() as f32));
                    (loading && prog < 0.999).then(|| {
                        div().flex_none().h(z(2.0)).w_full().bg(c("background"))
                            .child(div().h_full().w(gpui::relative(prog.max(0.08))).bg(c("accent")))
                    })
                };
                #[cfg(not(target_os = "macos"))]
                let progress_bar: Option<gpui::Div> = None;

                // Keyboard shortcuts active while this web pane is focused.
                let mut web_kc = gpui::KeyContext::default();
                web_kc.add("HerdrWeb");
                let (k_focus, k_reload, k_find, k_esc) = (id.clone(), id.clone(), id.clone(), id.clone());
                let (k_new, k_close, k_reopen, k_sel) = (pane.clone(), pane.clone(), pane.clone(), pane.clone());
                let (k_zin, k_zout, k_zreset) = (id.clone(), id.clone(), id.clone());
                let (k_back, k_fwd) = (id.clone(), id.clone());
                div()
                    .size_full().min_w_0().overflow_hidden()
                    .bg(c("background"))
                    .when_some(pane_focus.as_ref(), |d, fh| d.track_focus(fh))
                    .key_context(web_kc)
                    .on_action(cx.listener(move |this, _: &WebNewTab, window, cx| {
                        this.run("web.tab.new", json!({ "pane": k_new }), window, cx);
                    }))
                    .on_action(cx.listener(move |this, _: &WebCloseTab, window, cx| {
                        if let Some(tab) = this.web_active.get(&k_close).cloned() {
                            this.run("web.tab.close", json!({ "pane": k_close, "tab": tab }), window, cx);
                        }
                    }))
                    .on_action(cx.listener(move |this, _: &WebReopenTab, window, cx| {
                        if let Some((idx, url)) = this.web_closed.get_mut(&k_reopen).and_then(Vec::pop) {
                            this.run("web.tab.new", json!({ "pane": k_reopen }), window, cx);
                            if let Some(tab) = this.web_active.get(&k_reopen).cloned() {
                                // web.tab.new appends; move it back to the slot it was
                                // closed from, so ⌘⇧T restores position like Chrome.
                                if let Some(list) = this.web_tabs.get_mut(&k_reopen) {
                                    if let Some(from) = list.iter().position(|t| *t == tab) {
                                        let to = idx.min(list.len().saturating_sub(1));
                                        if from != to {
                                            let t = list.remove(from);
                                            list.insert(to, t);
                                        }
                                    }
                                }
                                this.run("web.go", json!({ "id": tab, "url": url }), window, cx);
                            }
                        }
                    }))
                    .on_action(cx.listener(move |this, sel: &WebSelectTab, window, cx| {
                        if let Some(tabs) = this.web_tabs.get(&k_sel) {
                            // 1-based; 9 (or past the end) selects the last, like Chrome.
                            let i = if sel.index >= 9 { tabs.len().saturating_sub(1) } else { sel.index.saturating_sub(1) };
                            if let Some(tab) = tabs.get(i).cloned() {
                                this.run("web.tab.select", json!({ "pane": k_sel, "tab": tab }), window, cx);
                            }
                        }
                    }))
                    .on_action(cx.listener(move |this, _: &WebZoomIn, _window, cx| {
                        this.web_zoom(&k_zin, ZoomOp::In); cx.notify();
                    }))
                    .on_action(cx.listener(move |this, _: &WebZoomOut, _window, cx| {
                        this.web_zoom(&k_zout, ZoomOp::Out); cx.notify();
                    }))
                    .on_action(cx.listener(move |this, _: &WebZoomReset, _window, cx| {
                        this.web_zoom(&k_zreset, ZoomOp::Reset); cx.notify();
                    }))
                    .on_action(cx.listener(move |this, _: &WebFocusAddress, window, cx| {
                        if let Some(inp) = this.web_inputs.get(&k_focus).cloned() {
                            // Focus the bar and select the whole URL (Chrome ⌘L), so
                            // the next keystroke replaces it.
                            inp.update(cx, |s, cx| { s.focus(window, cx); s.select_all(window, cx); });
                        }
                    }))
                    .map(|d| {
                        #[cfg(target_os = "macos")]
                        let d = {
                            use crate::webview::Edit;
                            use gpui_base::input;
                            macro_rules! edits {
                                ($d:expr, $($action:ty => $edit:expr),+ $(,)?) => {
                                    $d$(.on_action(cx.listener({
                                        let id = id.clone();
                                        move |this, _: &$action, window, cx| {
                                            if !this.webviews.get(&id).is_some_and(|wv| wv.edit($edit, window, cx)) {
                                                cx.propagate();
                                            }
                                        }
                                    })))+
                                };
                            }
                            edits!(d,
                                input::SelectAll => Edit::SelectAll,
                                input::Copy => Edit::Copy,
                                input::Cut => Edit::Cut,
                                input::Paste => Edit::Paste,
                                input::Undo => Edit::Undo,
                                input::Redo => Edit::Redo,
                            )
                        };
                        d
                    })
                    .on_action(cx.listener(move |this, _: &WebReloadPage, _window, cx| {
                        this.web_nav(&k_reload, NavAct::Reload, cx);
                    }))
                    .on_action(cx.listener(move |this, _: &WebBack, _window, cx| {
                        this.web_nav(&k_back, NavAct::Back, cx);
                    }))
                    .on_action(cx.listener(move |this, _: &WebForward, _window, cx| {
                        this.web_nav(&k_fwd, NavAct::Forward, cx);
                    }))
                    .on_action(cx.listener(move |this, _: &WebFindPage, window, cx| {
                        this.open_web_find(&k_find, window, cx);
                    }))
                    .on_action(cx.listener(move |this, _: &WebEscape, _window, cx| {
                        // Esc closes the topmost transient UI: find bar, then any open
                        // toolbar menu, then Point mode. Nothing of ours → let it propagate.
                        if this.web_point_pick.as_ref().is_some_and(|p| p.id == k_esc) {
                            // The element stays grabbed nowhere — cancel, like Orca's Esc.
                            this.web_point_pick = None;
                            cx.notify();
                        } else if this.web_find_open.as_deref() == Some(k_esc.as_str()) {
                            #[cfg(target_os = "macos")]
                            if let Some(wv) = this.webviews.get(&k_esc) { wv.find_clear(); }
                            this.web_find_count.remove(&k_esc);
                            this.web_find_open = None;
                            cx.notify();
                        } else if this.web_more_menu.is_some() || this.web_tab_menu.is_some() || this.web_allow_open.is_some() {
                            this.close_web_menus();
                            cx.notify();
                        } else if this.web_point.contains(&k_esc) {
                            this.web_point.remove(&k_esc);
                            #[cfg(target_os = "macos")]
                            if let Some(wv) = this.webviews.get(&k_esc) { wv.set_point_mode(false); }
                            cx.notify();
                        } else {
                            cx.propagate();
                        }
                    }))
                    .flex().flex_col()
                    // The chrome rows (header + toolbar + find bar) read as one block
                    // with a single divider at its bottom; the load-progress bar sits
                    // directly above the page.
                    .child(
                        div().flex_none().flex().flex_col()
                            .border_b_1().border_color(c("border"))
                            .child(header)
                            // No tabs → no page chrome; the header's "+" opens one.
                            .when(!no_tabs, move |d| d.child(toolbar))
                            .children(find_bar),
                    )
                    .children(progress_bar)
                    .child(body)
                    .into_any_element()
            }
            Content::Mod { .. } => self.render_slot(&n.id, cx),
            Content::Agent { .. } => match self.shown_agent() {
                Some(addr) => match self.agent_view(&n.id, &addr) {
                    Some(t) => div().size_full().child(shown_terminal(&t.view, cx)).into_any_element(),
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
                        let frame = style.and_then(|style| pane_size::TabFrame::for_tab(style, tab));
                        let tab_scope = match (pane.as_ref(), style) {
                            (Some(pane), Some(style)) if std::ptr::eq(pane, style) => scope.for_tab(n, &tab.root, style),
                            _ => scope,
                        };
                        self.render_node(tab.shown(), focused, frame, tab_scope, rendered_dividers, cx)
                    }
                    None if self.documents.get("").is_some_and(|s| s.layout() == "loading") => div().size_full().into_any_element(),
                    None => {
                        let hint = crate::keys::listing().into_iter().find(|(section, _, action)| section == "global" && action == "space.new")
                            .map_or_else(
                                || "A space keeps a folder, its terminals, and its agents together.".into(),
                                |(_, key, _)| format!("Press {} to create a space.", crate::keys::shortcut_label(&key)),
                            );
                        let surface = c("surface");
                        let opacity = settings::get().terminal_opacity;
                        let radius = settings::z(pane.as_ref().and_then(|frame| frame.radius).unwrap_or_default());
                        div().size_full().flex().items_center().justify_center().bg(surface.opacity(opacity)).rounded(radius)
                            .child(div().w_full().max_w(settings::z(420.0)).min_w_0()
                                .flex().flex_col().items_center().gap(settings::z(8.0))
                                .p(settings::z(12.0)).text_center().whitespace_normal()
                                .when(opacity < 1.0, |d| d.bg(surface).rounded(radius))
                                .child(div().text_size(settings::z(16.0)).font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c("foreground")).child("No space open"))
                                .child(div().w_full().text_size(settings::z(13.0)).text_color(c("muted")).child(hint)))
                            .into_any_element()
                    }
                };
                if let Some(cover) = scope.active()
                    && let Some(style) = self.pane_style()
                {
                    // Check the tab area's content box even when no frame is drawn.
                    cover.with_frame(div().size_full().flex().child(body), style, None).into_any_element()
                } else {
                    body
                }
            },
        }
    }

    fn render_slot(&self, slot: &str, cx: &mut Context<Self>) -> AnyElement {
        let in_overlay = slot.starts_with("overlay:") || self.overlays.iter().any(|o| o.layout.as_ref().is_some_and(|l| l.find(slot).is_some()));
        // A mod that is a pane in a tab: a click makes it the focused pane, and the
        // keyboard is its own (an editor, a board), like a terminal's.
        let in_pane = self.model.tab_of(slot).is_some();
        match self.copies.get(slot) {
            Some(Copy { root: Some(root), inst, project_pane, .. }) => div()
                .size_full()
                .when_some(project_pane.as_ref(), |d, focus| d.track_focus(focus))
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
                    d.capture_any_mouse_down(cx.listener(|this, _, window, cx| {
                        // The sidebar selects on release. Its background press blurs the input first.
                        let input = this.project_input(window, cx);
                        cx.defer_in(window, move |this, window, cx| this.refocus_after_press(input, window, cx));
                    }))
                })
                // Popups size to their content, up to the window: a column, so a mod
                // root with `min_h(0)` can shrink and scroll. Layout mods fill their block.
                // Not cached here: ShellRoot caches the mod's view itself and draws its
                // spinners over it, waking only itself (GPUI rebuilds all under a cached
                // view that changed, so a spinner step would rebuild the mod).
                .map(|d| if in_overlay { d.h_auto().min_h_0().flex().flex_col().child(root.clone()) } else { d.child(root.clone()) })
                .into_any_element(),
            Some(Copy { error, inst, .. }) => div()
                .id(SharedString::from(format!("err-{slot}")))
                .size_full()
                .p_2()
                .text_xs()
                .text_color(c("blocked"))
                .overflow_y_scroll()
                .child(format!("{} did not load:\n\n{}\n\nFix the files; Herdr retries on save.", inst.name, error.as_deref().unwrap_or("?")))
                .into_any_element(),
            None => div().into_any_element(),
        }
    }

    /// Plain fallback for `"header": { "content": "tabs" }`.
    fn builtin_tabs(&self, n: &Node, cx: &mut Context<Self>) -> AnyElement {
        let active = n.active_child().map(|c| c.id.clone());
        let stack = n.id.clone();
        let mut row = div().size_full().flex().flex_row().bg(c("surface")).text_xs();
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
                    .on_click(cx.listener(move |this, _, w, cx| this.run("layout.select", json!({ "stack": s, "child": id }), w, cx)))
                    .child(ch.title.clone().unwrap_or_else(|| (i + 1).to_string())),
            );
        }
        row.into_any_element()
    }

    fn separator(&self, n: &Node, axis: Axis, gap: f32, index: usize, rendered_dividers: &mut HashSet<(String, usize)>, cx: &mut Context<Self>) -> AnyElement {
        let row = axis == Axis::Row;
        let zoom = settings::zoom();
        let resizable = self.resizable_divider(n, index).is_some();
        let hover_key = (resizable && n.divider.as_ref().is_some_and(|d| d.hover.is_some()))
            .then(|| (n.id.clone(), index));
        let hovered = self.divider_window_hovered && self.drag.is_none()
            && hover_key.as_ref().is_some_and(|key| self.divider_hover.contains(key));
        let dragging = resizable && self.drag.as_ref().is_some_and(|d| d.container == n.id && d.index == index && d.axis == axis);
        let line = n.divider.as_ref().map(|d| (d.width * zoom, c(d.color_for(hovered, dragging))));
        let width = pane_size::separator_width(n, gap) * zoom;
        let mut sep = div().flex_none().relative().flex().items_center().justify_center();
        sep = if row { sep.w(px(width)).h_full() } else { sep.h(px(width)).w_full() };
        if let Some((w, color)) = line {
            let top = traffic_light_divider_inset(n, axis, index, cfg!(target_os = "macos"), zoom) * zoom;
            if top > 0.0
                && let Some(Paint::Color(background)) = n.children().iter().filter(|child| !child.hidden).nth(index).and_then(|child| child.background.as_ref())
            {
                sep = sep.bg(c(background));
            }
            sep = sep.child(separator_line(row, w, color, top));
        }
        if resizable {
            let container = n.id.clone();
            let hit = HANDLE.max(width);
            let tracks_drag_color = n.divider.as_ref().is_some_and(|d| d.hover.is_some() || d.active.is_some());
            let handle = div()
                .absolute()
                .when(row, |d| d.top_0().bottom_0().left(px((width - hit) / 2.0)).w(px(hit)).cursor_col_resize())
                .when(!row, |d| d.left_0().right_0().top(px((width - hit) / 2.0)).h(px(hit)).cursor_row_resize())
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                    if let Some(space) = this.model.space_of(&container)
                        && this.require_document(space.machine.as_deref()).is_err() { return; }
                    this.drag = Some(Drag { container: container.clone(), index, axis });
                    cx.stop_propagation();
                    if tracks_drag_color {
                        cx.notify();
                    }
                }));
            if let Some(key) = hover_key {
                let epoch = self.divider_hover_epoch;
                let id = SharedString::from(format!("divider-{epoch}-{}-{index}", n.id));
                rendered_dividers.insert(key.clone());
                sep = sep.child(handle.id(id).on_hover(cx.listener(move |this, over: &bool, _, cx| {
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
                })));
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

    fn resizable_divider<'a>(&self, node: &'a Node, index: usize) -> Option<(&'a Node, &'a Node, DividerResize)> {
        if !node.resizable() { return None; }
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
            DividerResize::Both => self.option_binds(&a.id, "size") || self.option_binds(&b.id, "size"),
        };
        (!bound).then_some((a, b, resize))
    }

    fn drag_to(&mut self, pos: Point<Pixels>) {
        let Some(d) = &self.drag else { return };
        let (container, index, axis) = (d.container.clone(), d.index, d.axis);
        let node = self.shown_chrome().find(&container)
            .or_else(|| self.model.tabs().find_map(|tab| tab.root.find(&container)));
        let Some(node) = node else { return };
        let Some((a, b, resize)) = self.resizable_divider(node, index) else { return };
        let bounds = self.bounds.borrow();
        let (Some(ba), Some(bb)) = (bounds.get(&a.id).copied(), bounds.get(&b.id).copied()) else { return };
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
        if total <= 48.0 { return; }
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
            DividerResize::After => (None, Some(Span::Px { px: (total - new_a).round() })),
            DividerResize::Both => {
                let wa = match sa { Some(Span::Weight { weight }) => weight, _ => 1.0 };
                let wb = match sb { Some(Span::Weight { weight }) => weight, _ => 1.0 };
                let sum = wa + wb;
                (Some(Span::Weight { weight: sum * new_a / total }),
                    Some(Span::Weight { weight: sum * (total - new_a) / total }))
            }
        };
        let (a_id, b_id) = (a.id.clone(), b.id.clone());
        let resize = |parent: &mut Node| {
            if let Some(children) = parent.children_mut() {
                for (id, size) in [(&a_id, a_size), (&b_id, b_size)] {
                    if let Some(size) = size && let Some(child) = children.iter_mut().find(|child| &child.id == id) {
                        child.size = Some(size);
                    }
                }
            }
        };
        if let Some(parent) = self.chrome.find_mut(&container) {
            // The divider already excluded controlled sizes. Keep both trees
            // current without reapplying options between mouse events.
            resize(parent);
            if let Some(parent) = self.option_projection.as_mut().and_then(|p| p.tree.find_mut(&container)) {
                resize(parent);
            }
        } else if let Some(parent) = self.find_node_mut(&container) {
            resize(parent);
        }
    }

    fn render_overlays(&self, viewport: Size<Pixels>, rendered_dividers: &mut HashSet<(String, usize)>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut windows = Vec::new();
        let mut overlays = Vec::new();
        let mut toasts = Vec::new();
        let inset = settings::z(16.0);
        let gap = settings::z(8.0);
        for o in self.shown_overlays() {
            let id = o.id.clone();
            // Up to 1: a share of the window (terminals in overlays want room, not px).
            let span = |v: f32, full: Pixels| if v <= 1.0 { full * v } else { settings::z(v) };
            let (w, h) = (span(o.size.width, viewport.width), span(o.size.height, viewport.height));
            let sized = |v: f32| v > 0.0 || o.kind != OverlayKind::Window;
            let content = match &o.layout {
                Some(l) => self.render_node(l, &HashSet::new(), None, corners::Scope::Disabled, rendered_dividers, cx),
                None => self.render_slot(&o.slot, cx),
            };
            // Keep the backdrop through mouse-up. The tabs underneath select on release.
            let project_modal = o.kind.modal_keys() && o.project.is_some();
            let backdrop = |cx: &mut Context<Self>| {
                let id = id.clone();
                div().absolute().inset_0().id(SharedString::from(format!("backdrop-{id}")))
                    .when(project_modal || o.kind == OverlayKind::Dialog, |d| d.occlude())
                    .when(!o.modal || o.kind == OverlayKind::Popup, |d| {
                        if project_modal {
                            d.on_click(cx.listener(move |this, _, w, cx| this.close_overlay(&id, w, cx)))
                        } else {
                            d.on_mouse_down(MouseButton::Left, cx.listener(move |this, _, w, cx| this.close_overlay(&id, w, cx)))
                        }
                    })
            };
            let fit_toast = o.kind == OverlayKind::Toast && o.fit;
            let body = div()
                .id(SharedString::from(format!("ov-{}", o.id)))
                .track_focus(&o.focus)
                // Esc stays with terminals (agents use it to interrupt) and windows.
                .when(o.layout.is_none() && o.kind.modal_keys(), |d| d.key_context("Overlay"))
                .when(sized(o.size.width), |d| d.w(w))
                .when(sized(o.size.height), |d| if o.fit { d.max_h(h) } else { d.h(h) })
                .when(!o.bare, |d| d.bg(c("popover")).border_1().border_color(c("border")).rounded(settings::z(8.0)).shadow_lg())
                .overflow_hidden()
                .when(o.kind == OverlayKind::Toast && !fit_toast, |d| d.flex_none())
                .when(fit_toast, |d| {
                    d.min_h(settings::z(72.0).min(h))
                        .max_w((viewport.width - inset * 2.0).max(px(1.0)))
                        .overflow_y_scroll()
                })
                .when(!fit_toast, |d| d.flex())
                .occlude()
                // The dialog may sit between a card and the stack's scroll area.
                .when(o.kind == OverlayKind::Toast, |d| d.on_scroll(cx.listener(|this, event: &ScrollEvent, window, cx| {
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
                })))
                .when(o.kind != OverlayKind::Window, |d| d.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()))
                .when(project_modal, |d| d.on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation()))
                .child(content);
            match o.kind {
                OverlayKind::Window => windows.push(self.render_window(o, body, viewport, cx)),
                OverlayKind::Dialog => overlays.push(
                    backdrop(cx)
                        .bg(hsla(0.0, 0.0, 0.0, 0.35))
                        .flex()
                        .items_center()
                        .justify_center()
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
                        backdrop(cx)
                            .on_mouse_down(MouseButton::Right, cx.listener({
                                let id = o.id.clone();
                                move |this, _, w, cx| this.close_overlay(&id, w, cx)
                            }))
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
        let (project_slot, project_card) = self.project_card(cx).map(|body| OverlaySlot::new(body, None)).unzip();
        let update_error = core.error.filter(|error| core.managed.is_none() && self.core_update_error_dismissed.as_ref() != Some(error)).map(|error| {
            div().flex_none()
                .max_w(settings::z(540.0)).p(settings::z(12.0)).rounded_lg().bg(c("popover"))
                .border_1().border_color(c("border")).text_size(settings::z(13.0)).text_color(c("foreground"))
                .occlude().flex().items_center().gap(settings::z(8.0))
                .child(div().id("core-update-error").flex_1().min_w_0().cursor_pointer()
                    .on_click(cx.listener(|this, _, w, cx| this.run("app.settings", json!({ "section": "updates" }), w, cx)))
                    .child(format!("herdr-core update failed: {error} · Open Updates")))
                .child(div().id("core-update-error-dismiss").size(settings::z(24.0)).flex_none()
                    .flex().items_center().justify_center().rounded_full().cursor_pointer()
                    .text_color(c("dim")).hover(|s| s.bg(c("raised")).text_color(c("foreground"))).child("×")
                    .on_click(cx.listener(|this, _, w, cx| this.close_overlay("core-update-error", w, cx))))
        });
        let (update_error_slot, update_error) = update_error.map(|body| OverlaySlot::new(body, None)).unzip();
        let (update_pill_slot, update_pill) = self.render_update_pill(cx).map(|body| OverlaySlot::new(body, None)).unzip();
        // The padding gives the cards' shadows room while keeping their positions.
        let shadow = px(16.0);
        windows.push(
            div().absolute().right(inset).bottom(inset)
                .max_h((viewport.height - inset * 2.0).max(px(0.0)))
                .flex().flex_col().items_end().gap(gap)
                .children(project_slot)
                .children(update_error_slot)
                .when(!toasts.is_empty(), |layer| layer.child(
                    div().id(TOAST_STACK_ID).p(shadow).m(-shadow)
                        .min_h_0().overflow_y_scroll().track_scroll(&self.toast_scroll)
                        .on_scroll(|_, _, cx| cx.stop_propagation())
                        .flex().flex_col().items_end().gap(gap)
                        .children(toasts.into_iter().rev()),
                ))
                .children(update_pill_slot)
                .into_any_element(),
        );
        windows.extend(overlays);
        windows.extend(project_card);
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
                Self::in_stack(window, namespace, card.clip, |window| card.element.paint(window, cx));
            },
        ).absolute().into_any_element();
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

impl Element for OverlaySlot {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> { None }
    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> { None }

    fn request_layout(
        &mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.0.borrow_mut().as_mut().unwrap().element.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), window: &mut Window, _: &mut App,
    ) {
        let mut slot = self.0.borrow_mut();
        let card = slot.as_mut().unwrap();
        card.offset = window.element_offset();
        card.clip = Some(window.content_mask());
    }

    fn paint(
        &mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), _: &mut (), _: &mut Window, _: &mut App,
    ) {}
}

const UPDATE_PILL_HEIGHT: f32 = 34.0;

impl AppWindow {
    /// "Herdr 0.2.0 is ready · Restart": the frame's, so no layout or mod can hide it.
    /// What's waiting, in words: the pill shows it until clicked or dismissed.
    fn update_label() -> Option<String> {
        let core = crate::update::core();
        let core = core.ready.filter(|_| !core.updating && core.managed.is_none());
        let ready = crate::update::ready();
        let available = crate::update::available_for_notification();
        match (ready, available, core) {
            (Some(a), _, Some(c)) => Some(format!("Herdr {a} is ready · herdr-core {c} is available")),
            (Some(a), _, None) => Some(format!("Herdr {a} is ready")),
            (None, Some(a), Some(c)) => Some(format!("Herdr {a} and herdr-core {c} are available")),
            (None, Some(a), None) => Some(format!("Herdr {a} is available")),
            (None, None, Some(c)) => Some(format!("herdr-core {c} is available")),
            (None, None, None) => None,
        }
    }

    fn render_update_pill(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let app_version = crate::update::ready();
        let app_ready = app_version.is_some();
        let success = self.update_ready.is_none() && self.update_success;
        let label = self.update_ready.clone().or_else(|| success.then(|| format!("Updated to {}", env!("CARGO_PKG_VERSION"))))?;
        let dismissal = app_version.map(|v| format!("app:{v}")).unwrap_or_else(|| label.clone());
        if self.update_dismissed.as_ref() == Some(&dismissal) { return None; }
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
            .when(app_ready, |pill| pill.child(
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
                    .on_click(cx.listener(|this, _, w, cx| this.run("app.update", json!({}), w, cx))),
            ))
            .child(div().id("update-notes").px(settings::z(6.0)).cursor_pointer().text_color(c("accent"))
                .child(if app_ready || success { "What changed" } else { "Open Updates" })
                .on_click(cx.listener(move |this, _, w, cx| {
                    if success { this.update_success = false; }
                    this.run("app.settings", json!({ "section": "updates" }), w, cx);
                })))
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
    view.clone().cached(StyleRefinement::default().size_full()).into_any_element()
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
fn nearest(cur: Bounds<Pixels>, dir: &str, candidates: impl IntoIterator<Item = (String, Bounds<Pixels>)>, history: &[String]) -> Option<String> {
    let overlap = |a0: Pixels, a1: Pixels, b0: Pixels, b1: Pixels| f32::from(a1.min(b1) - a0.max(b0)).max(0.0);
    let cmp = |a: f32, b: f32| if (a - b).abs() < 1.0 { std::cmp::Ordering::Equal } else { a.total_cmp(&b) };
    candidates
        .into_iter()
        .filter_map(|(id, r)| {
            let (gap, ov) = match dir {
                "left" => (f32::from(cur.left() - r.right()), overlap(cur.top(), cur.bottom(), r.top(), r.bottom())),
                "right" => (f32::from(r.left() - cur.right()), overlap(cur.top(), cur.bottom(), r.top(), r.bottom())),
                "up" => (f32::from(cur.top() - r.bottom()), overlap(cur.left(), cur.right(), r.left(), r.right())),
                _ => (f32::from(r.top() - cur.bottom()), overlap(cur.left(), cur.right(), r.left(), r.right())),
            };
            let recent = history.iter().position(|pane| pane == &id);
            (gap > -2.0 && ov > 0.0).then_some((gap, recent, ov, id))
        })
        .reduce(|best, next| if cmp(next.0, best.0).then(best.1.cmp(&next.1)).then(cmp(best.2, next.2)).is_lt() { next } else { best })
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
        n.id = if n.id.is_empty() { format!("ov{overlay}/{seq}") } else { format!("ov{overlay}/{}", n.id) };
        if let Kind::Block { content: Content::Mod { props, .. } } = &mut n.kind {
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
    last.cwd != cwd || (last.busy && !busy) || (active && last.repo && last.at.elapsed() > FOLDER_FALLBACK)
}

/// Set once the app starts quitting, the OS ending the session included: the
/// saved layout stays as it was.
pub static QUITTING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The repo a folder is in (a worktree counts as its main checkout's), else the
/// folder itself, and the branch; and whether it is a repo (or git couldn't say).
fn folder_info(cwd: &str, home: &str, on: Option<&str>) -> (model::FolderInfo, bool) {
    let none = model::FolderInfo { top: cwd.into(), branch: None };
    if on.is_none() && cwd == home {
        return (none, false);
    }
    let args = ["-C", cwd, "rev-parse", "--show-toplevel", "--abbrev-ref", "HEAD"].map(str::to_owned);
    let ran = match on {
        Some(m) => mods::run_remote(m, "git", &args, None).ok().map(|(code, out, err)| (code == 0, out, err)),
        None if crate::wsl::active().is_some() => crate::wsl::command("git", None).args(&args).output().ok().map(|o| (o.status.success(), o.stdout, o.stderr)),
        None => crate::spawn::command("git").args(&args).output().ok().map(|o| (o.status.success(), o.stdout, o.stderr)),
    };
    let Some((true, out, _)) = ran else {
        // Only git's own "no" means no repo; a failed run, a repo without commits
        // or one git won't read are asked again.
        let no = ran.is_some_and(|(_, _, err)| String::from_utf8_lossy(&err).to_lowercase().contains("not a git repository"));
        return (none, !no);
    };
    let out: Vec<String> = String::from_utf8_lossy(&out).lines().map(str::to_owned).collect();
    let [top, head] = out.as_slice() else { return (none, true) };
    let branch = (head != "HEAD").then(|| head.clone());
    (model::FolderInfo { top: top.clone(), branch }, true)
}

fn terminal_block<'a>(chrome: &'a Node, focused: Option<&str>) -> Option<&'a Node> {
    let id = focused?;
    chrome.visible_blocks().into_iter().find(|n| n.id == id && n.terminal().is_some())
}

/// The terminal block `id` in a window's layout (an overlay with blocks).
fn overlay_terminal_block<'a>(overlays: &'a [Overlay], id: Option<&str>) -> Option<&'a Node> {
    let id = id?;
    overlays.iter().filter_map(|o| o.layout.as_ref()).find_map(|l| l.visible_blocks().into_iter().find(|n| n.id == id && n.terminal().is_some()))
}

#[derive(Debug, PartialEq)]
enum SwapBy<'a> {
    Direction(&'a str),
    Target(&'a str),
}

fn swap_with_neighbor(model: &mut Model, from: &str, explicit: bool, neighbor: Option<String>) -> Result<(), String> {
    if explicit && model.tab_of(from).and_then(|c| c.root.find(from)).is_none_or(|n| !n.is_pane()) {
        return Err(format!("no pane {from:?}"));
    }
    let shown = model.active_tab().is_some_and(|c| c.shown().visible_blocks().iter().any(|n| n.id == from));
    if explicit && !shown {
        return Err(format!("pane.swap direction needs a pane in the shown tab, not {from:?}"));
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
    if args.get("direction").is_some_and(|d| !d.is_string() && !d.is_null()) {
        return Err("pane.swap direction must be a string (or null to omit it)".into());
    }
    match (AppWindow::arg(args, "direction"), AppWindow::arg(args, "target")) {
        (Some(_), Some(_)) => Err("pane.swap takes direction or target, not both".into()),
        (None, None) => Err("pane.swap needs direction or target".into()),
        (None, Some(target)) => Ok(SwapBy::Target(target)),
        (Some(dir @ ("left" | "right" | "up" | "down")), None) => Ok(SwapBy::Direction(dir)),
        (Some(dir), None) => Err(format!("pane.swap direction is left, right, up or down, not {dir:?}")),
    }
}

fn needs_model_pane(name: &str, args: &Value) -> bool {
    match name {
        "pane.split" | "pane.close" | "pane.zoom" | "pane.swap" | "pane.rename" | "pane.resize" | "terminal.show" => AppWindow::arg(args, "pane").is_none(),
        "pane.go" => true,
        "terminal.open" | "terminal.keep" => matches!(AppWindow::arg(args, "place"), Some("right" | "down")),
        _ => false,
    }
}

fn reconnect_wait(distro: Option<&str>, failures: u32) -> (Duration, Option<String>) {
    match distro {
        Some(distro) => (
            Duration::from_secs(u64::from(failures.saturating_add(1).min(5))),
            (failures >= 3).then(|| format!("Waiting for WSL ({distro})…")),
        ),
        None => (Duration::from_secs(1), None),
    }
}

/// A failed implicit folder gets one retry in the machine's home, without local probes.
fn run_following_folder(mut folder: String, follow: bool, on: Option<&str>, mut run: impl FnMut(Option<String>) -> anyhow::Result<String>) -> anyhow::Result<(String, String)> {
    let result = run(Some(folder.clone()).filter(|f| !f.is_empty()));
    let address = match result {
        // A missing folder and a missing program both report spawn_failed. The holder's
        // timeout may still create a terminal, so never retry that ambiguous outcome.
        Err(e) if follow && !folder.is_empty() && crate::hc::error_kind(&e) == Some("spawn_failed") && !format!("{e:#}").contains("the holder did not answer") => {
            folder = if on.is_some() { String::new() } else { home() };
            run(Some(folder.clone()).filter(|f| !f.is_empty()))?
        }
        result => result?,
    };
    Ok((address, folder))
}

fn new_space_machine(args: &Value, person: bool, model: &Model) -> Option<String> {
    args.get("machine").and_then(Value::as_str)
        .or_else(|| if person { model.active_space().and_then(|s| s.machine.as_deref()) } else { None })
        .filter(|m| !m.is_empty()).map(str::to_owned)
}

fn home() -> String {
    mods::home().to_string_lossy().into_owned()
}

fn mod_overlay(dir: &std::path::Path) -> Value {
    let meta: Value = std::fs::read_to_string(dir.join("mod.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    meta.get("overlay").cloned().filter(Value::is_object).unwrap_or_else(|| json!({}))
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
    let mut props = if props.is_object() { props.clone() } else { json!({}) };
    props["float"] = json!(id);
    (floats::slot(id), Instance { name: name.to_owned(), props })
}

/// A pane header's slot and copy, told which pane it sits on (a mod pane has no terminal).
fn pane_header_mod(n: &Node, name: &str, props: &Value) -> (String, Instance) {
    let mut props = if props.is_object() { props.clone() } else { json!({}) };
    props["pane"] = json!(n.id);
    props["terminal"] = json!(n.terminal());
    (format!("{}#frame", n.id), Instance { name: name.to_owned(), props })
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
    let axis = if matches!(place, "top" | "bottom") { Axis::Column } else { Axis::Row };
    let first = matches!(place, "left" | "top");
    if root.axis() == Some(axis) {
        let c = root.children_mut().unwrap();
        if first { c.insert(0, block) } else { c.push(block) }
        return;
    }
    let mut old = std::mem::replace(root, Node::new("", Kind::Row { children: vec![] }));
    let toast = old.toast.take();
    let terminal_menu = old.terminal_menu.take();
    let link_handlers = std::mem::take(&mut old.link_handlers);
    let options = old.options.take();
    let children = if first { vec![block, old] } else { vec![old, block] };
    let mut wrapper = Node::container(wrapper_id, axis, children);
    wrapper.options = options;
    wrapper.toast = toast;
    wrapper.terminal_menu = terminal_menu;
    wrapper.link_handlers = link_handlers;
    wrapper.divider = Some(Divider { width: 1.0, color: "border".into(), hover: None, active: None });
    *root = wrapper;
}

fn sized(slot: Div, n: &Node, axis: Axis, total_weight: f32) -> Div {
    let mut slot = slot;
    let row = axis == Axis::Row;
    match n.size {
        Some(Span::Px { px: v }) => {
            slot = slot.flex_none();
            slot = if row { slot.w(settings::z(v)).h_full() } else { slot.h(settings::z(v)).w_full() };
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
        slot = if row { slot.min_w(settings::z(min)) } else { slot.min_h(settings::z(min)) };
    }
    if let Some(max) = n.max {
        slot = if row { slot.max_w(settings::z(max)) } else { slot.max_h(settings::z(max)) };
    }
    slot
}

/// What a terminal runs now (core's `foreground`), else what it started with.
fn legacy_terminal_core(address: &str, hello: &Value, documents: &BTreeMap<String, crate::mirror_sync::Slot>) -> bool {
    match address.split_once('/') {
        Some((machine, _)) => documents.get(machine).is_some_and(|slot| slot.legacy_child_lifetime),
        None => crate::hc::legacy_child_lifetime(&hello["version"]),
    }
}

fn kill_targets(mut doomed: Vec<String>, model: &Model, live: &HashMap<String, Value>, walk: impl Fn(&str) -> bool) -> Vec<String> {
    let mut i = 0;
    while i < doomed.len() {
        let parent = doomed[i].clone();
        i += 1;
        if !walk(&parent) { continue; }
        for (addr, rec) in live {
            if rec["parent"].as_str() == Some(parent.as_str())
                && walk(addr)
                && !doomed.contains(addr)
                && model.pane_of(addr).is_none()
                && !rec.pointer("/labels/herdr.space").and_then(Value::as_str).is_some_and(|space| !space.is_empty())
            {
                doomed.push(addr.clone());
            }
        }
    }
    doomed
}

fn running_argv(rec: &serde_json::Map<String, Value>) -> Option<&Value> {
    rec.get("foreground").and_then(|f| f.get("argv")).filter(|a| a.as_array().is_some_and(|a| !a.is_empty())).or_else(|| rec.get("argv"))
}

type Adoption = (String, String, Option<String>);

fn adopt_layouts(model: &mut Model, mut verified: Vec<Adoption>, mut folder: impl FnMut(&str) -> String) {
    // Each split uses the last pane. Apply a machine's batch in address order,
    // so the same terminals produce the same document on every screen.
    verified.sort_unstable();
    for (addr, space, tab) in verified {
        adopt_layout(model, &addr, &space, tab.as_deref(), || folder(&addr));
    }
}

// Automatic adoption must produce the same document on every screen.
fn adoption_id(model: &Model, prefix: &str, address: &str) -> String {
    let machine = address.split_once('/').map(|(m, _)| m);
    let terminal = crate::mirror::local(address, machine);
    let base = crate::mirror::qualify(&format!("adopt:{prefix}:{terminal}"), machine);
    let occupied = |id: &str| {
        model.space(id).is_some() || model.tab(id).is_some()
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

fn adopt_layout(model: &mut Model, addr: &str, space: &str, ctx: Option<&str>, folder: impl FnOnce() -> String) {
    if model.pane_of(addr).is_some() { return; }

    let pane = adoption_id(model, "p", addr);
    let ctx_id = ctx.map(str::to_owned).unwrap_or_else(|| adoption_id(model, "tb", addr));
    if model.space(space).is_none() {
        let active = model.active.clone();
        model.add_space(space, "", &folder(), Tab::new(&ctx_id, "", &pane, addr));
        model.space_mut(space).unwrap().machine = addr.split_once('/').map(|(m, _)| m.to_owned());
        model.active = active.or_else(|| Some(space.to_owned()));
    } else if let Some(target) = model.tab(&ctx_id).and_then(|tab| tab.root.panes().last().map(|pane| pane.id.clone())) {
        let container = adoption_id(model, "s", addr);
        model.tab_mut(&ctx_id).unwrap().root.split(&target, Axis::Row, model::pane(&pane, addr), container);
    } else {
        model.add_tab_unselected(space, Tab::new(&ctx_id, "", &pane, addr));
    }
}

/// Whether the core's record still puts a terminal in this space and tab and
/// it still runs. A listing taken just before it ended still shows it running,
/// and labels outlive the program: putting it back would show a dead pane.
fn adoptable(record: &Value, space: &str, tab: Option<&str>, machine: Option<&str>) -> bool {
    let label = record.pointer("/labels/herdr.space").and_then(Value::as_str);
    let labeled_tab = record.pointer("/labels/herdr.tab").and_then(Value::as_str).filter(|s| !s.is_empty());
    record["state"] == "live"
        && label == Some(crate::mirror::local(space, machine))
        && labeled_tab == tab.map(|t| crate::mirror::local(t, machine))
}

fn program_of(report: &Value, argv: Option<&Value>) -> Value {
    let app = report.get("app").and_then(Value::as_str);
    let argv: Vec<String> = argv.and_then(Value::as_array).into_iter().flatten().filter_map(|a| a.as_str().map(str::to_owned)).collect();
    crate::programs::of(app, &argv)
}

fn apply_look(el: Div, n: &Node, focused: bool) -> Div {
    let mut el = el;
    let focus = n.focus.as_ref().filter(|_| focused);
    if let Some(bg) = focus.and_then(|f| f.background.as_ref()) {
        el = el.bg(c(bg));
    } else if let Some(bg) = &n.background {
        el = paint(el, bg);
    }
    if let Some(line) = pane_size::node_border(n, focused) {
        el = el.border(settings::z(line.width)).border_color(c(&line.color));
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
        Paint::Color(name) => el.bg(c(name)),
        Paint::Gradient { gradient: [a, b], angle } => el.bg(linear_gradient(*angle, linear_color_stop(c(a), 0.), linear_color_stop(c(b), 1.))),
        Paint::Image { image, fit } => {
            let fit = match fit {
                Fit::Cover => ObjectFit::Cover,
                Fit::Contain => ObjectFit::Contain,
            };
            el.child(img(mods::app_dir().join(image)).absolute().top_0().left_0().size_full().object_fit(fit))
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

impl AppWindow {
    /// Reflect live page URLs in their address bars and drop WebViews whose pane
    /// is gone. GPUI (via each view's `NativeView` element) owns positioning,
    /// visibility, z-order, cursor, focus, and keyboard — so nothing here does.
    #[cfg(target_os = "macos")]
    fn sync_webviews(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Show any queued error page here (outside WKWebView's failure callback,
        // where a load is ignored), then nudge GPUI to present it.
        let mut showed_error = false;
        for wv in self.webviews.values() {
            showed_error |= wv.apply_pending_error();
        }
        if showed_error {
            self.nudge_webview_present(cx);
        }
        // Leaving the element picker on over a freshly shown error page would let it
        // outline the error page itself. Turn it off wherever an error is showing.
        if !self.web_point.is_empty() {
            let off: Vec<String> = self
                .web_point
                .iter()
                .filter(|id| self.webviews.get(*id).is_some_and(|wv| wv.is_error_showing()))
                .cloned()
                .collect();
            for id in off {
                self.web_point.remove(&id);
                if let Some(wv) = self.webviews.get(&id) {
                    wv.set_point_mode(false);
                }
            }
        }
        // Reflect each page's real URL (link clicks, redirects, Back/Forward) in
        // the address *bar only* — never in `web_urls`, which is the intended URL
        // that drives loading. Skip panes whose bar the person is editing.
        let ids: Vec<String> = self.webviews.keys().cloned().collect();
        for id in &ids {
            let Some(cur) = self.webviews.get(id).and_then(|wv| wv.current_url()) else { continue };
            let Some(state) = self.web_inputs.get(id) else { continue };
            if state.read(cx).focus_handle(cx).is_focused(window) {
                continue;
            }
            if state.read(cx).value().as_ref() == cur.as_str() {
                continue;
            }
            state.update(cx, |s, cx| s.set_value(cur.clone(), window, cx));
        }
        // Record visited pages (for address-bar autocomplete): each tab's committed
        // URL once it settles (not mid-load), when it changed since last recorded.
        self.ensure_web_history();
        let visits: Vec<(String, String, String)> = ids.iter().filter_map(|id| {
            let wv = self.webviews.get(id)?;
            if wv.is_loading() {
                return None;
            }
            let url = wv.current_url()?;
            if self.web_history_seen.get(id) == Some(&url) {
                return None;
            }
            Some((id.clone(), url, wv.title().unwrap_or_default()))
        }).collect();
        for (id, url, title) in visits {
            self.web_history_seen.insert(id, url.clone());
            self.record_history(&url, &title);
        }
        // Keep the WebViews of every live browser instance — one per center tab,
        // all its web-tabs (background tabs stay loaded). `prune_dead_web_panes`
        // has already dropped instances whose center tab is gone, so whatever
        // remains in `web_tabs` is live; release any other native view.
        let alive: std::collections::HashSet<String> =
            self.web_tabs.values().flatten().cloned().collect();
        self.webviews.retain(|id, _| alive.contains(id));
        // Persist the session (current URLs per tab) for restore on next launch.
        self.save_web_session();
    }
}

impl Render for AppWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::bench::count(&crate::bench::WINDOW);
        let _timed = crate::bench::timed(&crate::bench::WINDOW_US);
        crate::bench::frame_start();
        crate::terminal::next_frame();
        window.set_rem_size(px(settings::ui_font_size()));
        // Browser panes: ensure each web pane's native WebView and address-bar
        // input exist before the tree (render_block) references them. GPUI then
        // positions/shows each WebView via its NativeView element.
        self.ensure_webviews(window, cx);
        self.ensure_web_inputs(window, cx);
        self.sync_web_tab_scroll();
        #[cfg(target_os = "macos")]
        self.drain_web_point(window, cx);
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
        let in_window = overlay_terminal_block(&self.overlays, clicked.as_deref()).map(|n| n.id.clone());
        if in_window != self.window_terminal {
            self.window_terminal = in_window;
            self.publish(cx);
        }
        if let Some(id) = clicked
            && self.focused_pane.as_deref() != Some(id.as_str())
            && (self.model.tab_of(&id).is_some() || terminal_block(self.shown_chrome(), Some(&id)).is_some())
        {
            self.model.focus_pane(&id);
            self.focused_pane = Some(id);
            self.synced_model_pane = self.model.focused_pane();
            self.publish(cx);
        }
        self.track_projects(window, cx, false);
        self.publish_focused_selection(window, cx);
        self.tick_floats(window);
        self.apply_titlebar(window);
        self.apply_blur(window);
        if mods::publish_window(self.window_json(window)) {
            self.refresh_snapshot_mods(cx);
        }
        // On these platforms GPUI keeps the last in-window position after pointer exit.
        // On macOS is_window_hovered reports keyboard focus.
        self.divider_window_hovered = !cfg!(any(target_os = "linux", target_os = "windows", target_os = "freebsd"))
            || window.is_window_hovered();
        // Mods can reorder agents without a window command.
        if self.shows_agent() {
            self.sync_terminal_padding(cx);
        }
        let focused = self.focused_path(window, cx);
        let mut rendered_dividers = HashSet::new();
        let background = c("background");
        let scope = corners::Scope::root(self.chrome.window_blur, background);
        let tree = self.render_node(self.shown_chrome(), &focused, None, scope, &mut rendered_dividers, cx);
        #[cfg(target_os = "macos")]
        self.sync_webviews(window, cx);
        let tree = self.window_frame(tree, window, cx);
        let overlays = self.render_overlays(window.viewport_size(), &mut rendered_dividers, cx);
        // GPUI drops a removed handle without sending its hover-leave callback.
        self.divider_hover.retain(|key| rendered_dividers.contains(key));
        let tracker = self.float_tracker(cx);
        let win_tracker = self.window_tracker(cx);
        let pane_drag = self.pane_drag_layer(cx);
        // A window-level mouse-move handler so a divider drag keeps working even
        // when the pointer is over a native WebView (whose BlockMouse hitbox
        // swallows the root's bubble-phase `on_mouse_move`). Release is still
        // handled by `on_mouse_up`/`on_mouse_up_out` below.
        let drag_layer = {
            let weak = cx.entity().downgrade();
            gpui::canvas(
                move |_, _, _| {},
                move |_, _, window: &mut Window, _cx: &mut App| {
                    let weak = weak.clone();
                    window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _window, cx| {
                        if phase != DispatchPhase::Bubble || ev.pressed_button != Some(MouseButton::Left) {
                            return;
                        }
                        let _ = weak.update(cx, |this, cx| {
                            if this.drag.is_some() {
                                this.drag_to(ev.position);
                                cx.notify();
                            }
                        });
                    });
                },
            )
            .absolute()
            .size_full()
        };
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
                    && crate::macos::dispatch_edit(a, this.terms.values().any(|t| t.view.read(cx).owns_keyboard_focus(w, cx)), w, cx) {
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
            .on_action(cx.listener(|this, a: &crate::keys::CommandBinding, w, cx| {
                match a.command() {
                    Ok((name, args)) => {
                        #[cfg(target_os = "macos")]
                        if let Some(action) = crate::macos::action(&name) {
                            w.dispatch_action(action, cx);
                            return;
                        }
                        this.run_key(&name, args, w, cx);
                    }
                    Err(error) => this.command_error("Key binding", &error, w, cx),
                }
            }))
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
            .capture_any_mouse_down(cx.listener(|this, ev: &MouseDownEvent, _, _| this.pointer = ev.position))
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
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, window, cx| {
                this.drag_from = None;
                this.finish_divider_drag(window, cx);
            }))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, window, cx| {
                this.finish_divider_drag(window, cx);
            }))
            .child(tree)
            .child(drag_layer)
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
fn changed_asset_paths(home: &std::path::Path, changed: &[std::path::PathBuf]) -> Vec<std::path::PathBuf> {
    const MAX_FILES: usize = 2000;
    let mut paths: std::collections::BTreeSet<_> = changed.iter().cloned().collect();
    let mut seen = std::collections::HashSet::new();
    let mut pending: Vec<_> = changed.iter().filter(|p| p.starts_with("mods")).cloned().collect();
    while let Some(path) = pending.pop() {
        // Do not follow symlinks out of the mod folder (or into a cycle).
        if !seen.insert(path.clone()) || !home.join(&path).symlink_metadata().is_ok_and(|m| m.is_dir()) { continue; }
        let Ok(entries) = std::fs::read_dir(home.join(&path)) else { continue };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with('.') || name == "node_modules" { continue; }
            let child = path.join(&*name);
            let Ok(kind) = entry.file_type() else { continue };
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
    if core.error.as_ref().is_some_and(|error| dismissed.as_ref() != Some(error)) || (!core.updating && core.error.is_none()) {
        *dismissed = None;
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn wsl_reconnect_wait_shows_status_after_three_failures_and_caps_backoff() {
        use std::time::Duration;
        assert_eq!(super::reconnect_wait(Some("Ubuntu"), 0), (Duration::from_secs(1), None));
        assert_eq!(super::reconnect_wait(Some("Ubuntu"), 2), (Duration::from_secs(3), None));
        assert_eq!(super::reconnect_wait(Some("Ubuntu"), 3), (Duration::from_secs(4), Some("Waiting for WSL (Ubuntu)…".into())));
        assert_eq!(super::reconnect_wait(Some("Ubuntu"), u32::MAX).0, Duration::from_secs(5));
        assert_eq!(super::reconnect_wait(None, 100), (Duration::from_secs(1), None));
    }

    #[test]
    fn address_label_keeps_host_and_port_but_drops_credentials_and_paths() {
        use super::address_label;
        // Host (and port) survive; path, query and fragment are dropped.
        assert_eq!(address_label("https://example.com/a/b?q=1#frag"), "example.com");
        assert_eq!(address_label("http://a.b:8080/x"), "a.b:8080");
        // Credentials in the authority are never exposed in the label.
        assert_eq!(address_label("https://user:secret@example.com/path"), "example.com");
        assert_eq!(address_label("https://token@host.dev"), "host.dev");
        // An authority that is only credentials (no host) yields no usable label.
        assert_eq!(address_label("https://bob@"), "Browser");
        // Non-HTTP(S) addresses fall back to a constant, never leaking a local path.
        assert_eq!(address_label("file:///Users/me/secret.html"), "Browser");
        assert_eq!(address_label("about:blank"), "Browser");
        assert_eq!(address_label("ftp://host/x"), "Browser");
        assert_eq!(address_label(""), "Browser");
        // The label is capped so a hostile host can't blow up the tab or mod UI.
        let long = format!("https://{}", "a".repeat(200));
        assert_eq!(address_label(&long).chars().count(), 120);
    }

    use gpui::{div, point, px, size, Context, IntoElement, Render, TestAppContext, Window};
    use gpui::prelude::*;

    #[test]
    fn close_only_walks_hidden_children_on_older_cores() {
        use super::{Model, Tab, kill_targets, legacy_terminal_core};
        use serde_json::json;

        let mut model = Model::default();
        model.add_space("s", "", "", Tab::new("tab", "", "pane", "old/t4"));
        let live = [
            ("t2", json!({"parent": "t1", "die_with_parent": false})),
            ("old/t2", json!({"parent": "old/t1", "die_with_parent": false})),
            ("old/t3", json!({"parent": "old/t2"})),
            ("old/t4", json!({"parent": "old/t1"})),
            ("old/t5", json!({"parent": "old/t4"})),
            ("old/t6", json!({"parent": "old/t1", "labels": {"herdr.space": "other"}})),
            ("new/t2", json!({"parent": "new/t1", "die_with_parent": false})),
            ("new/t3", json!({"parent": "old/t1", "die_with_parent": false})),
        ].into_iter().map(|(address, record)| (address.to_owned(), record)).collect();
        let documents = [("old", "0.1.11"), ("new", "0.1.13")].into_iter().map(|(name, version)| {
            let mut slot = crate::mirror_sync::Slot::default();
            slot.legacy_child_lifetime = crate::hc::legacy_child_lifetime(&json!(version));
            (name.to_owned(), slot)
        }).collect();
        let close = |version| {
            let hello = json!({"version": version});
            let roots = ["t1", "old/t1", "new/t1"].map(str::to_owned).to_vec();
            let mut targets = kill_targets(roots, &model, &live, |address| legacy_terminal_core(address, &hello, &documents));
            targets.sort();
            targets
        };
        assert_eq!(close("hc 0.1.12"), ["new/t1", "old/t1", "old/t2", "old/t3", "t1", "t2"]);
        assert_eq!(close("hc 0.1.13"), ["new/t1", "old/t1", "old/t2", "old/t3", "t1"]);
    }

    #[test]
    fn core_error_dismissal_survives_failed_retries_but_resets_after_recovery() {
        let mut dismissed = Some("connection closed".to_owned());
        let mut core = crate::update::CoreInfo { updating: true, ..Default::default() };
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
        let r = |x: f32, y: f32, w: f32, h: f32| gpui::Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
        // An odd height splits into halves a fraction apart, the bottom one larger.
        let column = || vec![("top".to_owned(), r(0.0, 0.0, 400.0, 300.4)), ("bottom".to_owned(), r(0.0, 300.4, 400.0, 300.6))];
        assert_eq!(super::nearest(r(401.0, 0.0, 399.0, 601.0), "left", column(), &[]).as_deref(), Some("top"));
        // More overlap by a pixel or more still decides.
        assert_eq!(super::nearest(r(401.0, 250.0, 399.0, 351.0), "left", column(), &[]).as_deref(), Some("bottom"));
        // A visited pane wins even when an unvisited pane has more overlap.
        assert_eq!(super::nearest(r(401.0, 250.0, 399.0, 351.0), "left", column(), &["top".to_owned()]).as_deref(), Some("top"));
    }

    #[test]
    fn directional_round_trips_return_to_the_recent_pane_in_either_split() {
        let r = |x: f32, y: f32, w: f32, h: f32| gpui::Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
        for (a, b, other, out, back) in [
            (r(0.0, 0.0, 400.0, 300.4), r(0.0, 300.4, 400.0, 300.6), r(401.0, 0.0, 399.0, 601.0), "right", "left"),
            (r(0.0, 0.0, 300.4, 400.0), r(300.4, 0.0, 300.6, 400.0), r(0.0, 401.0, 601.0, 399.0), "down", "up"),
        ] {
            let split = || vec![("a".to_owned(), a), ("b".to_owned(), b)];
            assert_eq!(super::nearest(other, back, split(), &[]).as_deref(), Some("a"));
            let mut history = Vec::new();
            for (id, bounds) in [("a", a), ("b", b), ("a", a)] {
                super::remember_pane(&mut history, id);
                assert_eq!(super::nearest(bounds, out, vec![("other".to_owned(), other)], &history).as_deref(), Some("other"));
                super::remember_pane(&mut history, "other");
                assert_eq!(super::nearest(other, back, split(), &history).as_deref(), Some(id));
                super::remember_pane(&mut history, id);
            }
            assert_eq!(history.len(), 3);
            // Recency cannot select a pane outside the requested direction.
            assert_eq!(super::nearest(other, out, split(), &history), None);
        }
    }

    #[test]
    fn terminal_folders_retry_only_definite_spawn_failures_in_home() {
        let failed = |message| anyhow::Error::new(crate::hc::RpcError(serde_json::json!({"message": message, "data": {"kind": "spawn_failed"}})));
        let mut folders = Vec::new();
        let result = super::run_following_folder("deleted".into(), true, None, |folder| {
            folders.push(folder.clone());
            if folder.as_deref() == Some("deleted") { Err(failed("invalid directory")) } else { Ok("t2".into()) }
        }).unwrap();
        assert_eq!(folders, vec![Some("deleted".into()), Some(super::home())]);
        assert_eq!(result, ("t2".into(), super::home()));
        let result = super::run_following_folder("/remote/deleted".into(), true, Some("remote"), |folder| {
            if folder.is_some() { Err(failed("invalid directory")) } else { Ok("remote/t2".into()) }
        }).unwrap();
        assert_eq!(result, ("remote/t2".into(), String::new()));
        for (follow, folder, message) in [(false, "explicit", "invalid directory"), (true, "", "invalid directory"), (true, "inherited", "the holder did not answer")] {
            let mut calls = 0;
            assert!(super::run_following_folder(folder.into(), follow, None, |_| { calls += 1; Err(failed(message)) }).is_err());
            assert_eq!(calls, 1);
        }
        let mut calls = 0;
        assert!(super::run_following_folder("inherited".into(), true, None, |_| { calls += 1; Err(anyhow::anyhow!("lost the core")) }).is_err());
        assert_eq!(calls, 1);
        let mut calls = 0;
        let result = super::run_following_folder("existing".into(), true, None, |_| { calls += 1; Ok("t1".into()) }).unwrap();
        assert_eq!(calls, 1);
        assert_eq!(result, ("t1".into(), "existing".into()));
        let mut calls = 0;
        let error = super::run_following_folder("deleted".into(), true, None, |_| { calls += 1; Err(failed(if calls == 1 { "first" } else { "second" })) }).unwrap_err();
        assert_eq!(calls, 2);
        assert!(error.to_string().contains("second"));
    }

    #[test]
    fn new_spaces_follow_the_persons_active_machine_but_keep_explicit_targets() {
        use serde_json::json;
        let mut model = crate::model::Model::default();
        assert_eq!(super::new_space_machine(&json!({}), true, &model), None);
        model.add_space("remote", "", "", crate::model::Tab::new("tab", "", "pane", "second/t1"));
        model.space_mut("remote").unwrap().machine = Some("second".into());
        for args in [json!({}), json!({"machine": null})] {
            assert_eq!(super::new_space_machine(&args, true, &model).as_deref(), Some("second"));
            assert_eq!(super::new_space_machine(&args, false, &model), None);
        }
        for person in [true, false] {
            assert_eq!(super::new_space_machine(&json!({"machine": "other"}), person, &model).as_deref(), Some("other"));
            assert_eq!(super::new_space_machine(&json!({"machine": ""}), person, &model), None);
        }
        model.add_space("local", "", "", crate::model::Tab::new("local-tab", "", "local-pane", "t1"));
        assert_eq!(super::new_space_machine(&json!({}), true, &model), None);
        model.active = Some("remote".into());
        assert_eq!(super::new_space_machine(&json!({}), true, &model).as_deref(), Some("second"));
    }

    #[gpui::test]
    fn image_invalidation_drops_cached_atlas_tiles_without_loading_missing_assets(cx: &mut TestAppContext) {
        use gpui::{ImgResourceLoader, Resource};
        let temp = if cfg!(target_os = "linux") { crate::test_tmp() } else { std::env::temp_dir() };
        let home = temp.join(format!("herdr-image-atlas-test-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        let file = home.join("image.gif");
        let mut encoder = image::codecs::gif::GifEncoder::new(std::fs::File::create(&file).unwrap());
        for color in [[255, 0, 0, 255], [0, 255, 0, 255]] {
            encoder.encode_frame(image::Frame::new(image::RgbaImage::from_pixel(2, 2, image::Rgba(color)))).unwrap();
        }
        drop(encoder);
        let resource = Resource::Path(file.into());
        cx.update(|cx| { cx.fetch_asset::<ImgResourceLoader>(&resource); });
        cx.background_executor.run_until_parked();
        let old = cx.update(|cx| cx.cached_asset::<ImgResourceLoader>(&resource)).unwrap().unwrap();
        let context = cx.add_empty_window();
        let displayed = old.clone();
        assert_eq!(old.frame_count(), 1);
        context.draw(point(px(0.0), px(0.0)), size(px(20.0), px(20.0)), move |_, _| {
            gpui::canvas(|_, _, _| (), move |bounds, _, window, _| {
                for frame in 0..displayed.frame_count() {
                    window.paint_image(bounds, bounds, gpui::Corners::default(), displayed.clone(), frame, false).unwrap();
                }
            }).size_full()
        });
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
        use gpui::{ImgResourceLoader, Resource, http_client::{AsyncBody, FakeHttpClient, Response}};
        use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(1, 1, image::Rgba([255, 0, 0, 255]))
            .write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        let bytes = bytes.into_inner();
        let requests = Arc::new(AtomicUsize::new(0));
        let count = requests.clone();
        cx.update(|cx| cx.set_http_client(FakeHttpClient::create(move |_| {
            count.fetch_add(1, Ordering::SeqCst);
            let bytes = bytes.clone();
            async move { Ok(Response::builder().status(200).body(AsyncBody::from(bytes)).unwrap()) }
        })));
        let context = cx.add_empty_window();
        context.deactivate_window();
        let sources: Vec<_> = (0..130).map(|id| Resource::Uri(format!("http://images.test/{id}.png").into())).collect();
        for source in &sources {
            context.update(|_, cx| { cx.fetch_asset::<ImgResourceLoader>(source); });
            context.run_until_parked();
        }
        context.update(|window, cx| { window.draw(cx).clear(cx); });
        assert_eq!(context.update(|_, cx| sources.iter().filter(|source| cx.has_asset::<ImgResourceLoader>(source)).count()), 128);
        let retained = sources.last().unwrap();
        assert!(context.update(|_, cx| cx.fetch_asset::<ImgResourceLoader>(retained)).unwrap().is_ok());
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
                    img(gpui::ImageSource::Resource(source.clone())).id(id).size_4()
                }))
            }
        }
        let mut gif = Vec::new();
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut gif);
            for color in [[255, 0, 0, 255], [0, 255, 0, 255]] {
                encoder.encode_frame(image::Frame::new(image::RgbaImage::from_pixel(2, 2, image::Rgba(color)))).unwrap();
            }
        }
        let temp = if cfg!(target_os = "linux") { crate::test_tmp() } else { std::env::temp_dir() };
        let dir = temp.join(format!("herdr-many-images-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let sources: Vec<_> = (0..24).map(|id| {
            let path = dir.join(format!("{id}.gif"));
            std::fs::write(&path, &gif).unwrap();
            Resource::Path(path.into())
        }).collect();
        let (_, context) = cx.add_window_view(|_, _| Images(sources.clone()));
        context.deactivate_window();
        context.run_until_parked();
        let mut images = context.update(|window, _| window.displayed_images());
        assert_eq!(images.iter().filter(|image| image.frame_count() == 2).count(), 24);
        images.extend(context.update(|_, cx| sources.iter().map(|source| cx.cached_asset::<ImgResourceLoader>(source).unwrap().unwrap()).collect::<Vec<_>>()));
        let weak: Vec<_> = images.iter().map(Arc::downgrade).collect();
        drop(images);
        context.update(|window, cx| {
            cx.set_quit_mode(gpui::QuitMode::Explicit);
            window.remove_window();
        });
        assert!(weak.iter().all(|image| image.upgrade().is_none()), "one close must release every animation and its source regardless of hash order");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[gpui::test]
    fn image_tiles_wait_for_both_scenes_before_retiring(cx: &mut TestAppContext) {
        use std::sync::Arc;
        let context = cx.add_empty_window();
        let image = Arc::new(gpui::RenderImage::new((0..3).map(|red| {
            image::Frame::new(image::RgbaImage::from_pixel(2, 2, image::Rgba([red, 0, 0, 255])))
        }).collect::<smallvec::SmallVec<[_; 1]>>()));
        for frame in 0..3 {
            let painted = image.clone();
            context.draw(point(px(0.), px(0.)), size(px(20.), px(20.)), move |_, _| {
                gpui::canvas(|_, _, _| (), move |bounds, _, window, _| {
                    window.paint_image(bounds, bounds, gpui::Corners::default(), painted.clone(), frame, false).unwrap();
                }).size_full()
            });
            for previous in 0..=frame {
                assert_eq!(context.update(|window, _| window.has_image_frame_atlas_entry(&image, previous)), previous + 1 >= frame);
            }
        }
    }

    #[gpui::test]
    fn clipped_images_do_not_upload(cx: &mut TestAppContext) {
        use std::sync::Arc;
        let context = cx.add_empty_window();
        let image = Arc::new(gpui::RenderImage::new(smallvec::smallvec![
            image::Frame::new(image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 0, 0, 255])))
        ]));
        for mask in [
            gpui::Bounds::new(point(px(50.), px(50.)), size(px(10.), px(10.))),
            gpui::Bounds::new(point(px(0.), px(0.)), size(px(0.), px(0.))),
        ] {
            for _ in 0..2 {
                let painted = image.clone();
                context.draw(point(px(0.), px(0.)), size(px(20.), px(20.)), move |_, _| {
                    gpui::canvas(|_, _, _| (), move |bounds, _, window, _| {
                        window.with_content_mask(Some(gpui::ContentMask { bounds: mask }), |window| {
                            window.paint_image(bounds, bounds, gpui::Corners::default(), painted.clone(), 0, false).unwrap();
                        });
                    }).size_full()
                });
                assert!(!context.update(|window, _| window.has_image_frame_atlas_entry(&image, 0)));
            }
        }
        let painted = image.clone();
        context.draw(point(px(0.), px(0.)), size(px(20.), px(20.)), move |_, _| {
            gpui::canvas(|_, _, _| (), move |bounds, _, window, _| {
                window.paint_image(bounds, bounds, gpui::Corners::default(), painted.clone(), 0, false).unwrap();
            }).size_full()
        });
        assert!(context.update(|window, _| window.has_image_frame_atlas_entry(&image, 0)));
    }

    #[gpui::test]
    fn background_images_stay_warm_and_release_animations(cx: &mut TestAppContext) {
        use gpui::{AssetSource as _, ImgResourceLoader, Resource, img};
        use std::sync::Arc;
        struct ImageProbe { source: Option<Resource>, animate: bool }
        impl Render for ImageProbe {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let mut element = div().size_full();
                if let Some(source) = &self.source {
                    element = element.child(img(gpui::ImageSource::Resource(source.clone())).size_4());
                    if self.animate {
                        element = element.child(img(gpui::ImageSource::Resource(source.clone())).id("animated").size_4());
                    }
                }
                element
            }
        }
        let temp = if cfg!(target_os = "linux") { crate::test_tmp() } else { std::env::temp_dir() };
        let home = temp.join(format!("herdr-image-release-test-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        let gif = home.join("animated.gif");
        let png = home.join("still.png");
        let mut encoder = image::codecs::gif::GifEncoder::new(std::fs::File::create(&gif).unwrap());
        for color in [[255, 0, 0, 255], [0, 255, 0, 255]] {
            encoder.encode_frame(image::Frame::new(image::RgbaImage::from_pixel(2, 2, image::Rgba(color)))).unwrap();
        }
        drop(encoder);
        image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 0, 0, 255])).save(&png).unwrap();
        let assets = herdr_shell::AppAssets::new(home.clone());
        assert_eq!(
            assets.image_resource(&Resource::Path(gif.clone().into())),
            Resource::Path(gif.clone().into())
        );
        let (view, cx) = cx.add_window_view(|_, _| ImageProbe { source: None, animate: false });
        cx.deactivate_window();
        for file in [&gif, &png, &gif] {
            let resource = Resource::Path(file.clone().into());
            view.update(cx, |view, cx| { view.source = Some(resource.clone()); cx.notify(); });
            cx.run_until_parked();
            let image = cx.update(|_, cx| cx.cached_asset::<ImgResourceLoader>(&resource)).unwrap().unwrap();
            assert_eq!(image.frame_count(), 1);
            assert_eq!(&image.as_bytes(0).unwrap()[..4], &[0, 0, 255, 255]);
            assert!(cx.update(|window, _| window.has_image_frame_atlas_entry(&image, 0)));
            if file == &gif {
                view.update(cx, |view, cx| { view.animate = true; cx.notify(); });
                cx.run_until_parked();
                let animation = cx.update(|window, _| window.displayed_images().into_iter().find(|image| image.frame_count() == 2)).unwrap();
                assert_eq!(animation.as_bytes(0).unwrap().as_ptr(), image.as_bytes(0).unwrap().as_ptr());
                let weak_animation = Arc::downgrade(&animation);
                drop(animation);
                view.update(cx, |view, cx| { view.animate = false; cx.notify(); });
                cx.run_until_parked();
                assert!(weak_animation.upgrade().is_none(), "a still background must not keep animation pixels");
                assert!(cx.update(|window, _| window.has_image_frame_atlas_entry(&image, 0)));
            }
            let weak = Arc::downgrade(&image);
            drop(image);
            view.update(cx, |view, cx| { view.source = None; cx.notify(); });
            cx.run_until_parked();
            assert!(weak.upgrade().is_some(), "still pixels stay warm for layout switches");
            view.update(cx, |view, cx| { view.source = Some(resource.clone()); cx.notify(); });
            cx.update(|window, cx| { window.draw(cx).clear(cx); });
            let warm = cx.update(|_, cx| cx.cached_asset::<ImgResourceLoader>(&resource)).unwrap().unwrap();
            assert!(Arc::ptr_eq(&warm, &weak.upgrade().unwrap()));
            assert!(cx.update(|window, _| window.has_image_frame_atlas_entry(&warm, 0)));
            drop(warm);
        }
        // Leave both the source and animation unowned in the same close operation.
        view.update(cx, |view, cx| { view.animate = true; cx.notify(); });
        cx.run_until_parked();
        let images = cx.update(|window, _| window.displayed_images());
        let weak: Vec<_> = images.iter().map(Arc::downgrade).collect();
        assert!(images.iter().any(|image| image.frame_count() == 2));
        drop(images);
        cx.update(|window, cx| {
            cx.set_quit_mode(gpui::QuitMode::Explicit);
            window.remove_window();
        });
        assert!(weak.iter().all(|image| image.upgrade().is_none()), "closing the last window must prune in dependency order without another draw");
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn directory_changes_include_nested_assets() {
        let temp = if cfg!(target_os = "linux") { crate::test_tmp() } else { std::env::temp_dir() };
        let home = temp.join(format!("herdr-image-directory-test-{}", std::process::id()));
        std::fs::create_dir_all(home.join("mods/probe/nested")).unwrap();
        std::fs::write(home.join("mods/probe/nested/icon.svg"), "svg").unwrap();
        for ignored in ["node_modules/pkg", ".git"] {
            std::fs::create_dir_all(home.join("mods/probe").join(ignored)).unwrap();
            std::fs::write(home.join("mods/probe").join(ignored).join("logo.svg"), "svg").unwrap();
        }
        let changed = vec![std::path::PathBuf::from("mods/probe")];
        // A repeated root and a covered child are walked once.
        let events = [changed[0].clone(), changed[0].clone(), "mods/probe/nested".into()];
        let paths = super::changed_asset_paths(&home, &events);
        assert!(paths.contains(&std::path::PathBuf::from("mods/probe/nested/icon.svg")));
        assert!(paths.contains(&changed[0]));
        assert!(!paths.iter().any(|p| p.to_string_lossy().contains("node_modules") || p.to_string_lossy().contains(".git")));
        assert_eq!(paths.iter().filter(|p| p.ends_with("icon.svg")).count(), 1);
        std::fs::remove_dir_all(&home).unwrap();
        assert_eq!(super::changed_asset_paths(&home, &changed), changed);
    }

    #[test]
    fn asset_cache_keys_match_file_events_without_requiring_the_file() {
        use herdr_shell::AppAssets;
        let expected = AppAssets::cache_key("mods/probe/icon.svg");
        for alias in ["./mods/probe/icon.svg", "/mods/probe/icon.svg", "mods//probe/./icon.svg"] {
            assert_eq!(AppAssets::cache_key(alias), expected);
        }
        // Traversal remains invalid, rather than becoming a valid cache hit.
        assert_eq!(AppAssets::cache_key("mods/probe/../icon.svg").as_ref(), "mods/probe/../icon.svg");
        #[cfg(windows)]
        assert_eq!(AppAssets::cache_key(r"mods\probe\icon.svg"), expected);
    }

    #[test]
    fn svg_invalidation_removes_every_size_but_preserves_other_assets() {
        use gpui::{AtlasKey, DevicePixels, HeadlessAtlas, PlatformAtlas, RenderSvgParams, Size};
        let atlas = HeadlessAtlas::default();
        let key = |path: &str, size| AtlasKey::Svg(RenderSvgParams {
            path: path.to_owned().into(), size: Size::new(DevicePixels(size), DevicePixels(size)),
        });
        let keys = [key("icons/icon.svg", 16), key("icons/icon.svg", 32), key("icons/nested/icon.svg", 16), key("icons-other/icon.svg", 16), AtlasKey::Image(gpui::RenderImageParams { image_id: gpui::ImageId(1), frame_index: 0 })];
        let mut build = || Ok(Some((Size::new(DevicePixels(1), DevicePixels(1)), std::borrow::Cow::Borrowed(&[255u8][..]))));
        let tiles: Vec<_> = keys.iter().map(|key| atlas.get_or_insert_with(key.clone(), &mut build).unwrap().unwrap()).collect();
        atlas.remove_svg("icons");
        atlas.remove_svg("icons");
        for (index, key) in keys.iter().enumerate() {
            assert_eq!(atlas.contains(key), index >= 3);
            let tile = atlas.get_or_insert_with(key.clone(), &mut build).unwrap().unwrap();
            assert_eq!(tile == tiles[index], index >= 3);
        }
    }

    #[test]
    fn agent_commands_keep_arguments_out_of_shell_source() {
        let cmd = vec!["agent".to_owned(), "a 'quoted' task; $(not-a-command)\nnext line".to_owned(), "".to_owned()];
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
                assert_eq!(crate::programs::of(None, &agent)["key"], "cursor", "{agent:?}");
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn other_shells_run_the_command_on_the_app_path_then_return_to_the_shell() {
        use std::os::unix::fs::PermissionsExt;
        let temp = if cfg!(target_os = "linux") { std::path::PathBuf::from("/var/tmp") } else { std::env::temp_dir() };
        let dir = temp.join(format!("herdr-other-shell-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // Stands in for nushell: it would fail on sh syntax, so it only records how it was started.
        let nu = dir.join("nu");
        std::fs::write(&nu, "#!/bin/sh\nprintf 'shell:%s\\n' \"$@\"\n").unwrap();
        std::fs::set_permissions(&nu, std::fs::Permissions::from_mode(0o755)).unwrap();
        let task = "a 'quoted' task; $(not-a-command)\nnext line";
        // `env` is found only on this PATH, not on the PATH the terminal starts with.
        let cmd = vec!["env".to_owned(), "printf".to_owned(), "[%s]\n".to_owned(), task.to_owned(), "".to_owned()];
        for login in [false, true] {
            let run = super::unix_agent_argv(nu.to_string_lossy().into(), cmd.clone(), login);
            let out = std::process::Command::new(&run[0]).args(&run[1..]).env("PATH", "/nonexistent").output().unwrap();
            assert_eq!(String::from_utf8(out.stdout).unwrap(), format!("[{task}]\n[]\nshell:-i\n"));
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn early_launch_failures_show_exit_code_and_last_output_lines() {
        let mut record = serde_json::json!({"reason":"exited", "exit_code":127, "created_ms":1000, "finished_ms":3000});
        assert_eq!(super::launch_failure(&record, "old\none\ntwo\nthree\nfour\nfive\n\n").as_deref(), Some("Exit code 127\none\ntwo\nthree\nfour\nfive"));
        assert_eq!(super::launch_failure(&record, "").as_deref(), Some("Exit code 127"));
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
        let mut layout: crate::layout::Node = serde_json::from_str(include_str!("../defaults/layouts/main.json")).unwrap();
        let context = cx.add_empty_window();
        for (macos, titlebar, width, zoom, expected) in [
            (true, crate::layout::Titlebar::Layout, 44.0, 1.0, 46.0),
            (true, crate::layout::Titlebar::Layout, 90.0, 0.75, 46.0),
            (true, crate::layout::Titlebar::Layout, 60.0, 1.5, 0.0),
            (true, crate::layout::Titlebar::Layout, 60.0, 1.0, 46.0),
            (true, crate::layout::Titlebar::Layout, 76.0, 1.0, 46.0),
            (true, crate::layout::Titlebar::Layout, 268.0, 1.0, 0.0),
            (false, crate::layout::Titlebar::Layout, 44.0, 1.0, 0.0),
            (true, crate::layout::Titlebar::System, 44.0, 1.0, 0.0),
        ] {
            layout.titlebar = Some(titlebar);
            layout.children_mut().unwrap()[0].size = Some(crate::layout::Size::Px { px: width });
            let top = super::traffic_light_divider_inset(&layout, crate::layout::Axis::Row, 0, macos, zoom);
            assert_eq!(top, expected);
            let bounds = Rc::new(Cell::new(gpui::Bounds::default()));
            let observed = bounds.clone();
            context.draw(point(px(0.0), px(0.0)), size(px(1.0), px(100.0)), move |_, _| {
                div().size_full().relative().flex().items_center().justify_center().child(
                    super::separator_line(true, 1.0, gpui::rgb(0xffffff).into(), top).child(
                        gpui::canvas(move |bounds, _, _| observed.set(bounds), |_, _, _, _| {}).size_full()
                    )
                )
            });
            assert_eq!(bounds.get().origin.y, px(expected));
            assert_eq!(bounds.get().size.height, px(100.0 - expected));
        }
        layout.traffic_lights = None;
        assert_eq!(super::traffic_light_divider_inset(&layout, crate::layout::Axis::Row, 0, true, 1.0), 0.0);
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
        let (view, cx) = cx.add_window_view(|_, _| Popup { height: 72.0, edge: false });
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
                assert_eq!(bounds.bottom_right(), point(viewport.width - px(8.0), viewport.height - px(8.0)));
            } else {
                assert_eq!(bounds.origin, point(px(100.0), px(200.0)));
            }
        }
    }

    #[test]
    fn terminal_menu_is_a_root_layout_choice_that_roundtrips() {
        let mut root = super::default_layout("main");
        assert_eq!(root.terminal_menu, None);
        assert!(serde_json::to_value(&root).unwrap().get("terminal_menu").is_none());
        root.terminal_menu = Some("personal-menu".into());
        let restored: super::Node = serde_json::from_value(serde_json::to_value(&root).unwrap()).unwrap();
        assert_eq!(restored.terminal_menu.as_deref(), Some("personal-menu"));
    }

    /// Runs `window::tests::<name>` alone in a test process of its own, on a
    /// fresh app home: a window takes process-wide things (the app home, the
    /// mods' request channel) that tests beside it would otherwise share.
    fn in_own_process(name: &str) {
        in_own_process_with(name, &[]);
    }

    fn in_own_process_with(name: &str, env: &[(&str, &str)]) {
        let home = crate::test_tmp().join(format!("herdr-window-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &format!("window::tests::{name}"), "--nocapture", "--test-threads=1"])
            .env("HERDR_APP_HOME", &home)
            .env("HERDR_TEST_WINDOW", name)
            .envs(env.iter().copied())
            .output()
            .unwrap();
        let _ = std::fs::remove_dir_all(&home);
        let log = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(out.status.success() && log.contains("1 passed"), "{log}");
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_relaunch_does_not_stop_layout_saves() {
        in_own_process_with("failed_relaunch", &[("PATH", "/no-relaunch-helper")]);
    }

    #[cfg(unix)]
    #[gpui::test]
    fn failed_relaunch(cx: &mut gpui::TestAppContext) {
        if !running_alone("failed_relaunch") { return; }
        let (view, cx) = open_heavy(cx, 0);
        cx.update(|window, cx| view.update(cx, |this, cx| {
            let reply = this.run_as("app.restart", serde_json::json!({}), false, window, cx);
            assert!(reply["error"].as_str().unwrap().contains("cannot restart"));
            assert!(!this.draining);
            assert!(!super::QUITTING.load(std::sync::atomic::Ordering::SeqCst));
        }));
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
    fn open_window<'a>(cx: &'a mut gpui::TestAppContext, mod_name: &str, main_js: &str, layout: serde_json::Value) -> (gpui::Entity<super::AppWindow>, &'a mut gpui::VisualTestContext) {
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
        let (view, cx) = cx.add_window_view(|window, cx| super::AppWindow::with_file_events(crate::hc::offline(), requests, Some(crate::files::FileEvents::for_test(home.clone())), window, cx));
        assert_eq!(view.update(cx, |this, _| this.layout_name.clone()), "test");
        (view, cx)
    }

    #[test]
    fn project_input_survives_space_switches() {
        in_own_process("project_input_focus");
    }

    #[gpui::test]
    fn project_input_focus(cx: &mut gpui::TestAppContext) {
        if !running_alone("project_input_focus") { return; }
        use serde_json::json;
        use super::Tab;
        let home = crate::mods::app_dir();
        let repo = home.join("repo");
        let dir = repo.join(".herdr/mods/probe");
        std::fs::create_dir_all(&dir).unwrap();
        assert!(crate::spawn::command("git").arg("init").arg(&repo).status().unwrap().success());
        std::fs::write(dir.join("main.js"), r#"import { View, div } from "gpui-kit";
            export default class extends View {
                init(_, cx) { this.input = cx.focus_handle(); this.input.focus(); }
                render() { return div().w(180).h(60).track_focus(this.input); }
            }"#).unwrap();
        let repo = crate::project_mods::main_checkout(repo.to_str().unwrap()).unwrap().unwrap();
        let offer = crate::project_mods::offer(&repo, &Default::default()).unwrap().unwrap();
        let (records, _) = offer.decide(&home, true).unwrap();
        let id = crate::project_mods::views(&home, &records).into_keys().next().unwrap();
        let sidebar = r#"import { View, div } from "gpui-kit";
            import { run } from "herdr";
            export default class extends View {
                render() { return div().id("spaces").size_full().on_click(() => run("space.next")); }
            }"#;
        let (view, cx) = open_window(cx, "sidebar", sidebar, json!({
            "id":"root", "type":"row", "children":[
                {"id":"side","type":"block","size":{"px":80},"content":{"mod":"sidebar"}},
                {"id":"center","type":"stack","active":"main","children":[
                    {"id":"main","type":"block","content":{"tab":"active"}},
                    {"id":"cover","type":"block","content":{"mod":"sidebar"}}
                ]}
            ]
        }));
        view.update_in(cx, |this, window, cx| {
            let bindings = crate::keys::parse(r#"{"global":{"f6":"space.next"}}"#, cx).unwrap();
            crate::keys::install(bindings, cx);
            this.model.add_space("a", "A", &repo, Tab::new("ta", "", "pa", "t1"));
            this.model.add_space_unshown("b", "B", home.to_str().unwrap(), Tab::new("tb", "", "pb", "t2"));
            this.sync(window, cx);
            this.track_projects(window, cx, true);
        });
        cx.run_until_parked();
        view.update_in(cx, |this, window, cx| this.run("mod.open", json!({"name":id}), window, cx));
        cx.run_until_parked();
        let (input, press) = view.update_in(cx, |this, window, cx| {
            assert!(this.shown_overlays().any(|o| o.focus.contains_focused(window, cx)));
            (window.focused(cx).unwrap(), this.project_input(window, cx))
        });
        // Clicks land below the title bar Windows draws at the top.
        for (click, terminal) in [(false, false), (true, false), (true, true)] {
            if terminal {
                cx.simulate_click(gpui::point(gpui::px(110.), gpui::px(100.)), Default::default());
            }
            for space in ["b", "a"] {
                if click {
                    cx.simulate_click(gpui::point(gpui::px(20.), gpui::px(100.)), Default::default());
                } else {
                    cx.simulate_keystrokes("f6");
                }
                cx.run_until_parked();
                view.update_in(cx, |this, window, _| {
                    assert_eq!(this.model.active.as_deref(), Some(space));
                    assert_eq!(input.is_focused(window), space == "a" && !terminal);
                    if space == "a" && terminal { assert!(this.terms["pa"].focus.is_focused(window)); }
                });
            }
        }
        let run = |cx: &mut gpui::VisualTestContext, name: &str, args| {
            view.update_in(cx, |this, window, cx| this.run(name, args, window, cx));
            cx.run_until_parked();
        };
        view.update_in(cx, |this, window, cx| {
            this.model.add_space_unshown("also", "Also", &repo, Tab::new("tc", "", "pc", "t3"));
            input.focus(window, cx);
        });
        run(cx, "space.select", json!({"id":"also"}));
        view.update_in(cx, |this, window, cx| {
            assert!(this.terms["pc"].focus.is_focused(window), "same project");
            input.focus(window, cx);
        });
        run(cx, "space.select", json!({"id":"b"}));
        view.update_in(cx, |this, window, cx| {
            this.run("space.select", json!({"id":"also"}), window, cx);
            assert!(input.is_focused(window), "focus must return before the next render");
        });
        cx.run_until_parked();
        cx.simulate_click(gpui::point(gpui::px(110.), gpui::px(100.)), Default::default());
        view.update_in(cx, |this, window, cx| {
            this.cwds.insert("t3".into(), home.to_str().unwrap().into());
            this.track_projects(window, cx, false);
            assert!(!this.project_shown(&id));
        });
        run(cx, "space.select", json!({"id":"a"}));
        view.update_in(cx, |this, window, cx| {
            assert!(this.terms["pa"].focus.is_focused(window), "cd out after returning");
            input.focus(window, cx);
        });
        run(cx, "space.select", json!({"id":"b"}));
        let source = std::fs::read_to_string(dir.join("main.js")).unwrap();
        std::fs::write(dir.join("main.js"), source.replace("this.input.focus();", "")).unwrap();
        let update = crate::project_mods::offer(&repo, &records[&repo]).unwrap().unwrap();
        let (records, _) = update.decide(&home, true).unwrap();
        view.update_in(cx, |this, window, cx| {
            let views = crate::project_mods::views(&home, &records);
            for task in this.apply_projects(Some(&repo), records, views, window, cx) { task.detach(); }
            this.run("space.select", json!({"id":"a"}), window, cx);
            this.track_projects(window, cx, false);
            assert!(this.terms["pa"].focus.is_focused(window), "the old input is still alive but its copy was replaced");
            this.focus.focus(window, cx);
            this.refocus_after_press(press, window, cx);
            assert!(!input.is_focused(window), "deferred press cannot revive the old copy");
        });
        run(cx, "mod.open", json!({"name":id}));
        view.update_in(cx, |this, window, cx| {
            let pane = super::Node::block("probe", super::Content::Mod { name: id.clone(), props: json!({}) });
            this.model.add_tab("a", Tab::with_pane("probe-tab", "", pane));
            this.sync(window, cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let at = view.update(cx, |this, _| this.bounds.borrow()["probe"].origin);
        cx.simulate_click(at + gpui::point(gpui::px(30.), gpui::px(30.)), Default::default());
        let pane_input = view.update_in(cx, |this, window, cx| {
            assert!(this.project_input(window, cx).is_some());
            window.focused(cx).unwrap()
        });
        run(cx, "pane.focus", json!({"pane":"pb"}));
        view.update_in(cx, |this, window, _| assert!(this.terms["pb"].focus.is_focused(window)));
        run(cx, "space.select", json!({"id":"a"}));
        assert!(cx.update(|window, _| pane_input.is_focused(window)), "return after clicking an agent");
        run(cx, "space.select", json!({"id":"b"}));
        run(cx, "layout.select", json!({"stack":"center","child":"cover"}));
        run(cx, "space.select", json!({"id":"a"}));
        assert!(!cx.update(|window, _| pane_input.is_focused(window)));
        run(cx, "layout.select", json!({"stack":"center","child":"main"}));
        assert!(cx.update(|window, _| pane_input.is_focused(window)), "revealing a hidden tab");
        view.update_in(cx, |this, window, cx| {
            this.projects.opener = Some(id.clone());
            this.open_overlay("shell".into(), json!({"kind":"window","layout":{
                "id":"inner","type":"block","content":{"terminal":"t4"}
            }}), window, cx);
            this.projects.opener = None;
            this.terms["ovshell/inner"].focus.focus(window, cx);
        });
        cx.run_until_parked();
        run(cx, "space.select", json!({"id":"b"}));
        view.update_in(cx, |this, window, cx| {
            assert!(!this.terms.contains_key("ovshell/inner"));
            this.run("space.select", json!({"id":"a"}), window, cx);
            assert!(this.terms["ovshell/inner"].focus.is_focused(window), "recreated window terminal");
        });
    }

    #[test]
    fn project_switch_keeps_the_popup_alive() {
        in_own_process("project_popup");
    }

    #[gpui::test]
    fn project_popup(cx: &mut gpui::TestAppContext) {
        if !running_alone("project_popup") { return; }
        use super::{Node, Content, Tab, Request};
        use serde_json::json;
        let home = crate::mods::app_dir();
        let repo = home.join("repo");
        let dir = repo.join(".herdr/mods/probe");
        std::fs::create_dir_all(&dir).unwrap();
        assert!(crate::spawn::command("git").arg("init").arg(&repo).status().unwrap().success());
        std::fs::write(dir.join("main.js"), heavy_mod(0, 1)).unwrap();
        let cwd = repo.to_str().unwrap();
        let checkout = crate::project_mods::main_checkout(cwd).unwrap().unwrap();
        let repo = checkout.as_str();
        let offer = crate::project_mods::offer(repo, &Default::default()).unwrap().unwrap();
        let (records, _) = offer.decide(&home, true).unwrap();
        let id = crate::project_mods::views(&home, &records).into_keys().next().unwrap();
        let (view, cx) = open_heavy(cx, 1);
        cx.update(|window, cx| view.update(cx, |this, cx| {
            let pane = Node::block("p", Content::Mod { name: "heavy".into(), props: json!({}) });
            this.model.add_space("s", "", home.to_str().unwrap(), Tab::new("tb", "", "shell", "t1"));
            this.model.split_with("shell", super::Axis::Row, pane);
            this.cwds.insert("t1".into(), cwd.into());
            this.track_projects(window, cx, true);
        }));
        cx.run_until_parked();
        let instance = cx.update(|window, cx| view.update(cx, |this, cx| {
            assert_eq!(this.project_palette(window, cx)[0]["id"], id);
            this.run("mod.open", json!({"name":id}), window, cx);
            assert!(this.shown_overlays().any(|o| o.kind == super::OverlayKind::Window));
            this.handle(Request::FromProject {owner:id.clone(), request:Box::new(Request::OpenOverlay {
                id:"layout".into(), spec:json!({"kind":"window","layout":{"type":"block","content":{"mod":"heavy"}}})
            })}, window, cx);
            let slot = format!("overlay:mod-{id}");
            let instance = this.copies[&slot].id;
            assert_ne!(instance, 0);
            this.projects.opener = Some(id.clone());
            this.run("app.settings", json!({}), window, cx);
            this.run("app.help", json!({}), window, cx);
            for key in ["settings", "help"] {
                assert!(this.overlays.iter().any(|o| o.id == key && o.project.is_none()));
                this.close_overlay(key, window, cx);
            }
            this.run("mod.open", json!({"name":"heavy"}), window, cx);
            this.projects.opener = None;
            this.cwds.insert("t1".into(), dir.to_str().unwrap().into());
            this.model.focus_pane("shell");
            this.track_projects(window, cx, true);
            assert!(this.shown_overlays().any(|o| o.id == "layout"));
            this.model.focus_pane("p");
            this.track_projects(window, cx, true);
            assert!(this.shown_overlays().any(|o| o.id == "layout"));
            let other = Node::block("other", Content::Mod { name: "heavy".into(), props: json!({}) });
            this.model.add_space("b", "", home.to_str().unwrap(), Tab::with_pane("other-tab", "", other));
            this.track_projects(window, cx, true);
            assert!(!this.shown_overlays().any(|o| o.id == "layout"));
            this.run("mod.open", json!({"name":"heavy"}), window, cx);
            assert!(this.shown_overlays().any(|o| o.id == "mod-heavy"));
            assert!(this.overlays.iter().any(|o| o.id == format!("mod-{id}/heavy")));
            this.close_overlay("mod-heavy", window, cx);
            let denied = this.run_as("mod.open", json!({"name":id}), false, window, cx);
            assert!(denied["error"].as_str().unwrap().contains("another project"));
            this.handle(Request::FromProject {owner:id.clone(), request:Box::new(Request::OpenOverlay {
                id:"hidden".into(), spec:json!({"kind":"popup","mod":"heavy"})
            })}, window, cx);
            assert!(!this.shown_overlays().any(|o| o.kind.modal_keys()));
            assert!(!this.copies.contains_key("overlay:hidden"));
            this.model.focus_pane("p");
            this.track_projects(window, cx, true);
            assert!(this.shown_overlays().any(|o| o.id == "layout"));
            assert!(this.copies.contains_key("overlay:hidden"));
            this.close_overlay("hidden", window, cx);
            assert_eq!(this.copies[&slot].id, instance);
            instance
        }));
        cx.run_until_parked();
        std::fs::write(dir.join("main.js"), heavy_mod(1, 1)).unwrap();
        let update = crate::project_mods::offer(repo, &records[repo]).unwrap().unwrap();
        let (records, _) = update.decide(&home, true).unwrap();
        cx.update(|window, cx| view.update(cx, |this, cx| {
            let views = crate::project_mods::views(&home, &records);
            for task in this.apply_projects(Some(repo), records, views, window, cx) { task.detach(); }
            assert_ne!(this.copies[&format!("overlay:mod-{id}")].id, instance);
            let saved = Node::block("saved", Content::Mod { name: id.clone(), props: json!({}) });
            this.model.add_tab_unselected("s", Tab::with_pane("saved-tab", "", saved));
            for task in this.apply_projects(Some("another"), Default::default(), Default::default(), window, cx) { task.detach(); }
            assert!(this.model.space_of("saved").is_some());
            assert!(this.project_folder(&id).is_some());
        }));
        std::fs::write(dir.join("mod.json"), "{").unwrap();
        for _ in 0..2 {
            cx.update(|window, cx| view.update(cx, |this, cx| this.track_projects(window, cx, true)));
            cx.run_until_parked();
        }
        assert_eq!(view.update(cx, |this, _| this.overlays.iter().filter(|o| o.kind == super::OverlayKind::Toast).count()), 1);
    }

    #[test]
    fn initial_options_preserve_saved_clicks() {
        in_own_process("saved_clicks_with_options");
    }

    #[gpui::test]
    fn saved_clicks_with_options(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("saved_clicks_with_options") { return; }
        let authored = json!({
            "id":"root", "type":"row",
            "children":[{"id":"sidebar","type":"row","size":{"px":268},"children":[]}],
            "options":{"compact":{"kind":"switch","label":"Compact","default":false,
                "set":{"on":{"root":{"padding":6}}}}}
        });
        let (view, cx) = open_window(cx, "unused", "export default () => null;", json!({"id":"test","type":"row","children":[]}));
        std::fs::write(super::layout_path("main"), authored.to_string()).unwrap();
        let path = super::state_path("main");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(crate::settings::path(), r#"{"layouts":{"main":{"compact":true}}}"#).unwrap();
        let mut old = authored.clone();
        old.as_object_mut().unwrap().remove("options");
        for saved in [old, authored.clone()] {
            std::fs::write(&path, json!({"file":saved,"nodes":{"sidebar":{"size":{"px":44}}}}).to_string()).unwrap();
            view.update_in(cx, |this, window, cx| {
                let fallback: super::Node = serde_json::from_value(authored.clone()).unwrap();
                this.layout_name = "main".into();
                this.file_chrome = fallback.clone();
                this.chrome = fallback;
                this.option_projection = None;
                this.written_state.clear();
                this.watched.settings = None;
                crate::mods::set_shared("layout".into(), json!("main"));
                assert!(this.load_initial_layout(window, cx).is_none());
                assert_eq!(this.shown_chrome().find("sidebar").unwrap().size, Some(super::Span::Px { px: 44.0 }));
                assert!(this.shown_chrome().padding.is_some());
                assert!(super::read_state("main").nodes.contains_key("sidebar"));
            });
        }
    }

    #[test]
    fn initial_mods_see_saved_options_and_snapshot() {
        in_own_process("startup_mod_inputs");
    }

    #[gpui::test]
    fn startup_mod_inputs(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("startup_mod_inputs") { return; }
        std::fs::create_dir_all(crate::mods::app_dir()).unwrap();
        std::fs::write(crate::settings::path(), r#"{"layouts":{"test":{"compact":true}}}"#).unwrap();
        std::fs::write(crate::keys::path(), r#"{"global":{"ctrl-shift-f8":"app.settings"}}"#).unwrap();
        let layout = json!({
            "id": "root", "type": "block", "content": {"mod": "init-probe"},
            "options": {"compact": {"kind": "switch", "label": "Compact", "default": false,
                "set": {"on": {"root": {"padding": 6}}}}}
        });
        let probe = r#"
import { View } from "gpui-kit";
import { keys, layoutOptions, machines, setShared } from "herdr";
export default class Probe extends View {
  init() {
    setShared("init.inputs", {
      compact: layoutOptions().compact,
      shortcut: keys().find(binding => binding.keys === "ctrl-shift-f8")?.action,
      local: machines().some(machine => machine.name === null),
    });
  }
  render() { return null; }
}
"#;
        let (_, cx) = open_window(cx, "init-probe", probe, layout);
        cx.run_until_parked();
        assert_eq!(crate::mods::shared("init.inputs"), Some(json!({
            "compact": true, "shortcut": "app.settings", "local": true
        })));
    }

    #[test]
    fn cloning_copies_choices_or_keeps_a_broken_settings_file() {
        use serde_json::{Value, json};
        let home = crate::test_tmp().join(format!("herdr-layout-option-clone-{}", std::process::id()));
        let dir = home.join("layouts");
        let path = home.join("settings.json");
        std::fs::create_dir_all(dir.join(".state")).unwrap();
        std::fs::write(dir.join("source.json"), r#"{"type":"row","children":[]}"#).unwrap();
        std::fs::write(dir.join(".state/source.json"), "{}").unwrap();

        assert!(super::clone_layout(&home, "source", "missing").unwrap().is_none());
        assert!(!path.exists());
        for (name, broken) in [("broken", "{"), ("wrong_type", r#"{"zoom":"bad"}"#), ("array", "[]")] {
            std::fs::write(&path, broken).unwrap();
            assert_eq!(super::clone_layout(&home, "source", name).unwrap().unwrap().has_choices, None);
            assert!(dir.join(format!("{name}.json")).exists());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), broken);
        }

        let dormant = r#"{"layouts":{"reused":{"compact":true}},"extra":"keep"}"#;
        std::fs::write(&path, dormant).unwrap();
        std::fs::write(dir.join(".state/reused.json"), "dormant clicks").unwrap();
        let error = super::clone_layout(&home, "source", "reused").unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
        assert!(!dir.join("reused.json").exists());
        assert_eq!(std::fs::read_to_string(dir.join(".state/reused.json")).unwrap(), "dormant clicks");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), dormant);

        let reserved = json!({"layouts":{"source-copy":{"compact":true},"matching":{"compact":true},"source":{"compact":true}}});
        std::fs::write(&path, reserved.to_string()).unwrap();
        std::fs::write(dir.join("source-copy-2.json"), "{}").unwrap();
        assert_eq!(super::clone_destination(&home, "source", None, &Value::Null).unwrap(), "source-copy-3");
        assert_eq!(super::clone_destination(&home, "source", Some("matching".into()), &Value::Null).unwrap_err().kind(),
            std::io::ErrorKind::AlreadyExists);
        assert_eq!(super::clone_layout(&home, "source", "matching").unwrap_err().kind(), std::io::ErrorKind::AlreadyExists);
        std::fs::write(&path, "{").unwrap();
        let cached = &reserved["layouts"];
        assert_eq!(super::clone_destination(&home, "source", None, cached).unwrap(), "source-copy-3");
        assert_eq!(super::clone_destination(&home, "source", Some("matching".into()), cached).unwrap_err().kind(),
            std::io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{");

        let raw = json!({"layouts":{"source":{"compact":true,"retired":1},"reused":{"compact":true}},"extra":"keep"});
        std::fs::write(&path, raw.to_string()).unwrap();
        assert!(super::clone_layout(&home, "source", "fresh").unwrap().is_none());
        let saved: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved["extra"], raw["extra"]);
        assert_eq!(saved["layouts"]["reused"], raw["layouts"]["reused"]);
        assert_eq!(saved["layouts"]["fresh"], raw["layouts"]["source"]);

        let too_large = json!({"layouts":{"source":{"retired":"x".repeat(crate::mod_files::LIMIT as usize * 3 / 4)}}}).to_string();
        std::fs::write(&path, &too_large).unwrap();
        assert_eq!(super::clone_layout(&home, "source", "default-options").unwrap().unwrap().has_choices, Some(true));
        assert!(dir.join("default-options.json").exists());
        assert_eq!(std::fs::read_to_string(dir.join(".state/default-options.json")).unwrap(), "{}");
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
        use serde_json::{json, Value};
        if !running_alone("option_layout_window") { return; }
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
        assert_eq!(crate::mods::shared("init.startup"), Some(json!(["root", false, true])));
        assert!(crate::mods::shared("init.meter").is_none());

        let set_meter = |cx: &mut gpui::VisualTestContext, on: bool| {
            std::fs::write(crate::settings::path(), json!({"layouts":{"test":{"meter":on},"alternate":{"meter":true}}}).to_string()).unwrap();
            view.update_in(cx, |this, window, cx| {
                this.watched.settings = None;
                this.reload_config(window, cx);
            });
            cx.run_until_parked();
        };
        set_meter(cx, true);
        assert_eq!(crate::mods::shared("init.meter"), Some(json!(["root", true, true])));
        view.update_in(cx, |this, window, cx| {
            for name in ["layout.show", "layout.hide", "layout.toggle", "layout.resize"] {
                this.dispatch(name, &json!({"id":"meter","px":150}), false, window, cx);
                assert!(this.reply.take().unwrap()["error"].as_str().unwrap().contains("layout option"));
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
            assert_eq!(this.shown_chrome().floating[0].edge, crate::layout::Edge::Right);
            assert_eq!(this.file_chrome.floating[0].edge, crate::layout::Edge::Left);
            assert_eq!(super::read_state("test").floats["float"].edge, Some(crate::layout::Edge::Right));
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
                assert_eq!(this.reply.take().unwrap()["error"], "\"meter\" needs the mod meter-probe");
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
        view.update_in(cx, |this, window, cx| this.switch_layout(Some("alternate"), window, cx));
        cx.run_until_parked();
        assert_eq!(crate::mods::shared("init.meter"), Some(json!(["alternate", true, true])));

        alternate["options"]["meter"]["set"]["off"] = json!({"alternate":{"font_size":0,"background":"accent"}});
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
        use serde_json::{json, Value};
        if !running_alone("layout_set_uses_clicked_tree") { return; }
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
        let seed = |cx: &mut gpui::VisualTestContext, name: &str, with_sets: bool, gap: &str, meter: bool| {
            let mut tree = source.clone();
            if !with_sets { strip_sets(&mut tree); }
            std::fs::write(super::layout_path(name), tree.to_string()).unwrap();
            let state = super::state_path(name);
            std::fs::create_dir_all(state.parent().unwrap()).unwrap();
            std::fs::write(state, r#"{"nodes":{"meter":{"hidden":false,"size":{"px":180}}}}"#).unwrap();
            view.update_in(cx, |this, window, cx| {
                this.person.layouts = json!({(name):{"gap":gap,"meter":meter}});
                this.load_layout(name);
                this.apply_look(window, cx);
                this.sync(window, cx);
                let expected = if with_sets { gap.parse().unwrap_or(1.0) } else { 1.0 };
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
            let tree = serde_json::from_str(&std::fs::read_to_string(super::layout_path(name)).unwrap()).unwrap();
            let clicks = std::fs::read_to_string(super::state_path(name)).ok()
                .map(|text| serde_json::from_str(&text).unwrap()).unwrap_or(Value::Null);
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
                        if let Some(file) = clicks.get_mut("file") { strip_sets(file); }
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
                            let hidden = if name == "test" { &file["children"][2]["children"][0]["hidden"] }
                                else { &clicks["nodes"]["detail"]["hidden"] };
                            assert_eq!(hidden, true);
                        }
                        if command == "background" {
                            let background = if name == "test" { &file["background"] } else { &clicks["nodes"]["root"]["background"] };
                            assert_eq!(background, "accent");
                        }
                    }
                }
            }
        }

        // A queued edit can remove a pane and its binding without saving the
        // selected option's width, even if settings change first.
        seed(cx, "test", true, "4", true);
        std::fs::write(crate::settings::path(), r#"{"layouts":{"test":{"gap":"off"}}}"#).unwrap();
        send(cx, "remove-pane");
        let (file, clicks) = persisted("test");
        assert_eq!(file["children"][0]["content"]["pane"], Value::Null);
        assert_eq!(file["children"][0]["size"]["px"], 160);
        assert!(clicks.is_null());

        seed(cx, "test", true, "6", true);
        std::fs::write(crate::settings::path(), r#"{"layouts":{"test":{"gap":"6","meter":true}}}"#).unwrap();
        view.update_in(cx, |this, window, cx| this.run("layout.clone", json!({"name":"test","as":"copy"}), window, cx));
        let (file, clicks) = persisted("copy");
        assert_eq!(file["children"], source["children"]);
        assert_eq!(clicks["nodes"]["meter"]["hidden"], false);
        assert_eq!(clicks["nodes"]["meter"]["size"]["px"], 180.0);
        view.update(cx, |this, _| {
            assert_eq!(this.layout_name, "copy");
            assert_eq!(serde_json::to_value(this.shown_chrome()).unwrap()["children"][0]["content"]["pane"]["gap"], 6.0);
        });

        seed(cx, "main", true, "6", true);
        view.update_in(cx, |this, window, cx| this.run("layout.reset", json!({"name":"main"}), window, cx));
        assert_eq!(std::fs::read_to_string(super::layout_path("main")).unwrap(), include_str!("../defaults/layouts/main.json"));
        assert!(!super::state_path("main").exists());
    }

    #[test]
    fn a_saved_float_show_waits_for_its_missing_mod() {
        in_own_process("missing_optional_float");
    }

    #[gpui::test]
    fn missing_optional_float(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("missing_optional_float") { return; }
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
            assert_eq!(super::read_state("test").floats["float"].hidden, Some(false));
        });
        source["options"]["owner"] = json!({"kind":"switch","label":"Owner","default":false,
            "set":{"off":{"owner":{"hidden":true}},"on":{"owner":{"hidden":false}}}});
        std::fs::write(super::layout_path("test"), source.to_string()).unwrap();
        view.update_in(cx, |this, window, cx| this.check_layout_file(window, cx));
        let select = |cx: &mut gpui::VisualTestContext, on: bool| {
            std::fs::write(crate::settings::path(), json!({"layouts":{"test":{"owner":on}}}).to_string()).unwrap();
            view.update_in(cx, |this, window, cx| {
                this.watched.settings = None;
                this.reload_config(window, cx);
            });
            cx.run_until_parked();
        };
        select(cx, true);
        view.update(cx, |this, _| {
            let p = this.option_projection.as_ref().unwrap();
            assert_eq!(p.unavailable["owner"]["blocked"]["on"], json!(["optional-float"]));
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
            assert_eq!(super::read_state("test").floats["float"].hidden, Some(false));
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
        assert_eq!(view.update(cx, |this, _| this.shown_chrome().radius), Some(3.0));
        let read = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked();
            assert!(crate::mods::send_command("probe", "read"));
            cx.run_until_parked();
            crate::mods::shared("probe.options").unwrap()
        };
        assert_eq!(read(cx), serde_json::json!([false, false]));
        let frame = crate::mods::app_dir().join("frame/settings");
        std::fs::rename(frame.join("main.js"), frame.join("settings.js")).unwrap();
        std::fs::write(frame.join("main.js"), r#"
import Settings from "./settings.js";
export default class TestSettings extends Settings {
  async load() {}
  loadPreviews(names) { this.previewsOf = names.join("\\n"); }
}
"#).unwrap();
        cx.update(|window, cx| view.update(cx, |this, cx| {
            this.run("app.settings", serde_json::json!({}), window, cx);
        }));
        let settings_tree = |cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
                view.read(cx).copies["overlay:settings"].root.as_ref().unwrap()
                    .read(cx).content().clone().downcast::<herdr_shell::ScriptView>().unwrap()
                    .read(cx).snapshot().unwrap().debug_tree()
            })
        };
        let selection = |cx: &mut gpui::VisualTestContext| {
            settings_tree(cx).lines().find(|line| line.contains("st-opt-compact")).unwrap().contains(".justify_end")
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
        cx.update(|window, cx| view.update(cx, |this, cx| {
            this.run("app.zoom_in", serde_json::json!({}), window, cx);
        }));
        assert_eq!(read(cx), serde_json::json!([false, true]));
        assert!(selection(cx));
        assert_eq!(view.update(cx, |this, _| serde_json::to_value(this.shown_chrome()).unwrap())["padding"], 6.0);
        assert!(view.update(cx, |this, _| this.chrome.padding.is_none()));
        assert_eq!(std::fs::read_to_string(super::layout_path("test")).unwrap(),
            serde_json::from_str::<Value>(source).unwrap().to_string());
        let saved: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        assert_eq!(saved["layouts"]["test"], serde_json::json!({"compact":true,"unused":"preserved"}));
        assert!((saved["zoom"].as_f64().unwrap() - 1.1).abs() < 1e-5);

        let round_trip = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked();
            assert!(crate::mods::send_command("probe", "round-trip"));
            cx.run_until_parked();
            assert_eq!(crate::mods::shared("probe.keys").unwrap(), serde_json::json!(["compact", "zebra", "future", "apple"]));
            assert!(settings_order(cx));
        };
        round_trip(cx);
        let path = super::layout_path("test");
        let mut written: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(written["background"], "accent");
        assert!(written.get("padding").is_none());
        assert_eq!(view.update(cx, |this, _| serde_json::to_value(this.shown_chrome()).unwrap())["padding"], 6.0);
        assert_eq!(written["options"]["zebra"]["future_field"], 1);
        assert_eq!(written["options"]["future"]["kind"], "slider");
        let options = written["options"].as_object_mut().unwrap();
        assert_eq!(options.keys().map(String::as_str).collect::<Vec<_>>(), ["compact", "zebra", "future", "apple"]);
        let zebra = options.shift_remove("zebra").unwrap();
        options.insert("zebra".into(), zebra);
        std::fs::write(&path, written.to_string()).unwrap();
        cx.update(|window, cx| view.update(cx, |this, cx| this.check_layout_file(window, cx)));
        assert!(!settings_order(cx));

        let shipped = super::layout_path("main");
        let shipped_text = source.replace(r#""default":false,"set""#, r#""default":true,"set""#);
        std::fs::write(&shipped, &shipped_text).unwrap();
        cx.update(|window, cx| view.update(cx, |this, cx| {
            this.switch_layout(Some("main"), window, cx);
            assert_eq!(serde_json::to_value(this.shown_chrome()).unwrap()["padding"], 6.0);
        }));
        round_trip(cx);
        assert_eq!(view.update(cx, |this, _| serde_json::to_value(&this.chrome).unwrap())["background"], "accent");
        assert_eq!(std::fs::read_to_string(shipped).unwrap(), shipped_text);

        std::fs::write(crate::mods::app_dir().join("layouts/no-options.json"),
            r#"{"id":"probe","type":"block","content":{"mod":"probe"}}"#).unwrap();
        cx.update(|window, cx| view.update(cx, |this, cx| this.switch_layout(Some("no-options"), window, cx)));
        assert_eq!(read(cx), serde_json::json!([null, null]));
    }

    /// A mod whose every version keeps `mib` MiB alive at module scope, in
    /// 1 MiB strings so no single allocation is large.
    fn heavy_mod(version: usize, mib: usize) -> String {
        format!("import {{ View, div }} from \"gpui-kit\";\n\
            const kept = Array.from({{ length: {mib} }}, (_, i) => \"{version}-\".padEnd(1 << 20, String(i)));\n\
            export default class Heavy extends View {{ render() {{ return div().child(String(kept.length)); }} }}\n")
    }

    /// Saves `heavy`'s main.js as `version` and lets the window apply it, then
    /// returns the mounted copies and their errors.
    fn edit_heavy(view: &gpui::Entity<super::AppWindow>, version: usize, mib: usize, cx: &mut gpui::VisualTestContext) -> (usize, Vec<String>) {
        std::fs::write(crate::mods::app_dir().join("mods/heavy/main.js"), heavy_mod(version, mib)).unwrap();
        cx.update(|window, cx| view.update(cx, |this, cx| this.files_changed(vec!["mods/heavy/main.js".into()], window, cx)));
        cx.executor().advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        view.update(cx, |this, _| (
            this.copies.values().filter(|c| c.root.is_some()).count(),
            this.copies.values().filter_map(|c| c.error.clone()).collect(),
        ))
    }

    fn open_heavy(cx: &mut gpui::TestAppContext, mib: usize) -> (gpui::Entity<super::AppWindow>, &mut gpui::VisualTestContext) {
        let (view, cx) = open_window(cx, "heavy", &heavy_mod(0, mib), serde_json::json!({ "id": "heavy", "type": "block", "content": { "mod": "heavy" } }));
        cx.run_until_parked();
        assert_eq!(view.update(cx, |this, _| this.copies.values().filter(|c| c.root.is_some()).count()), 1, "the mod loads");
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
        let first = view.update(cx, |this, _| std::rc::Rc::downgrade(this.runtime.as_ref().unwrap()));
        for version in 1..=40 {
            assert_eq!(edit_heavy(&view, version, 16, cx), (1, vec![]), "edit {version}");
        }
        assert!(first.upgrade().is_none(), "the replaced VM, with its code cache, is freed");
        let share = view.update(cx, |this, _| this.runtime.as_ref().unwrap().memory_share());
        assert!(share < super::RESTART_MODS_AT, "the current VM has room: {share}");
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
        let first = view.update(cx, |this, _| std::rc::Rc::downgrade(this.runtime.as_ref().unwrap()));
        assert!(view.update(cx, |this, _| this.runtime.as_ref().unwrap().memory_share()) < super::RESTART_MODS_AT);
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
        let fresh = view.update(cx, |this, _| std::rc::Rc::downgrade(this.runtime.as_ref().unwrap()));
        let (loaded, errors) = edit_heavy(&view, 2, 140, cx);
        assert_eq!(loaded, 1, "a failed reload keeps the previous view");
        assert_eq!(errors.len(), 1, "the capped reload error is reported");
        view.update(cx, |this, _| {
            assert!(std::rc::Rc::ptr_eq(&fresh.upgrade().unwrap(), this.runtime.as_ref().unwrap()));
            this.load_recovery = Some(std::time::Instant::now() - std::time::Duration::from_secs(61));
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
        let first = view.update(cx, |this, _| std::rc::Rc::downgrade(this.runtime.as_ref().unwrap()));
        std::fs::write(crate::mods::app_dir().join("mods/heavy/gpui-kit.d.ts"), "generated").unwrap();
        cx.update(|window, cx| view.update(cx, |this, cx| {
            this.files_changed(vec!["mods/heavy".into(), "mods/heavy/main.js".into()], window, cx);
        }));
        cx.run_until_parked();
        view.update(cx, |this, _| {
            assert!(std::rc::Rc::ptr_eq(&first.upgrade().unwrap(), this.runtime.as_ref().unwrap()));
            assert!(this.copies.values().all(|c| c.error.is_none()));
        });
        assert_eq!(edit_heavy(&view, 1, 200, cx), (1, vec![]));
        assert!(first.upgrade().is_none(), "a real edit refreshes the healthy full VM");
        assert_eq!(edit_heavy(&view, 2, 200, cx), (1, vec![]), "healthy proactive refreshes are not capped");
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
        cx.update(|window, cx| view.update(cx, |this, cx| {
            this.open_overlay("dialog".into(), serde_json::json!({"kind":"dialog","mod":"heavy"}), window, cx);
        }));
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
        cx.executor().advance_clock(std::time::Duration::from_secs(1));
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
            assert_eq!(crate::mods::shared("vmdead.sentinel"), Some(serde_json::json!(42)));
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
            assert!(dialog.focus.contains_focused(window, cx), "the reopened dialog keeps the keyboard");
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
        for (layout, bad) in [("bad-a", "broken"), ("bad-b", "broken"), ("bad-other", "other")] {
            std::fs::write(home.join(format!("layouts/{layout}.json")), serde_json::json!({
                "id":"root","type":"row","children":[
                    {"id":"heavy","type":"block","content":{"mod":"heavy"}},
                    {"id":"bad","type":"block","content":{"mod":bad}}
                ]
            }).to_string()).unwrap();
        }
        let (view, cx) = open_heavy(cx, 200);
        let first = view.update(cx, |this, _| std::rc::Rc::downgrade(this.runtime.as_ref().unwrap()));
        cx.update(|window, cx| view.update(cx, |this, cx| {
            this.sync_folders(window, cx);
            this.switch_layout(Some("bad-a"), window, cx);
        }));
        cx.run_until_parked();
        cx.executor().advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        assert!(first.upgrade().is_none(), "the initial load failure gets one recovery");
        let fresh = view.update(cx, |this, _| std::rc::Rc::downgrade(this.runtime.as_ref().unwrap()));
        for (layout, expired) in [("bad-b", false), ("bad-a", false), ("bad-other", false), ("bad-b", true)] {
            if expired {
                view.update(cx, |this, _| this.load_recovery = Some(std::time::Instant::now() - std::time::Duration::from_secs(61)));
            }
            cx.update(|window, cx| view.update(cx, |this, cx| {
                this.switch_layout(Some(layout), window, cx);
                this.files_changed(vec!["layouts/.state/bad-a.json".into()], window, cx);
                this.files_changed(vec!["mods/heavy".into()], window, cx);
            }));
            cx.run_until_parked();
            if layout == "bad-b" && !expired {
                let (_, errors) = edit_heavy(&view, 1, 200, cx);
                assert_eq!(errors.len(), 2, "a real edit reports its reload error during the cooldown");
                let (_, errors) = edit_heavy(&view, 2, 1, cx);
                assert_eq!(errors.len(), 1, "a small repair can still reload in the current VM");
            }
            view.update(cx, |this, _| {
                assert!(std::rc::Rc::ptr_eq(&fresh.upgrade().unwrap(), this.runtime.as_ref().unwrap()), "{layout} must not restart the VM");
                assert!(this.runtime.as_ref().unwrap().memory_share() >= super::RESTART_MODS_AT);
                assert_eq!(this.copies.values().filter(|c| c.error.is_some()).count(), 1);
                assert_eq!(this.copies.values().filter(|c| c.root.is_some()).count(), 1);
            });
        }
        std::fs::write(home.join("mods/broken/main.js"), "throw null;").unwrap();
        cx.update(|window, cx| view.update(cx, |this, cx| {
            this.files_changed(vec!["mods/broken/main.js".into()], window, cx);
        }));
        cx.executor().advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        let state = view.update(cx, |this, _| format!("cooldown={:?} suppressed={:?} copies={:?}", this.load_recovery.map(|t| t.elapsed()), this.failed_loads, this.copies.values().map(|c| (&c.inst.name, &c.error)).collect::<Vec<_>>()));
        assert!(fresh.upgrade().is_none(), "its own source edit allows another recovery: {state}");
        view.update(cx, |this, _| {
            assert_eq!(this.copies.values().filter(|c| c.error.is_some()).count(), 1);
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
        let (view, cx) = open_window(cx, "neighbor", "", json!({
            "id": "root", "type": "row", "children": [
                { "id": "left", "type": "column", "children": [
                    { "id": "terminal", "type": "block", "content": { "terminal": "t1" } }
                ] },
                { "id": "right", "type": "column", "children": [
                    { "id": "neighbor", "type": "block", "content": { "mod": "neighbor" } }
                ] }
            ]
        }));
        cx.update(|window, cx| view.update(cx, |this, cx| {
            let saved = |this: &mut super::AppWindow| -> crate::layout::Node {
                this.save();
                serde_json::from_str(&std::fs::read_to_string(super::layout_path("test")).unwrap()).unwrap()
            };
            let original = this.chrome.clone();
            this.terms["terminal"].view.update(cx, |v, _| v.ended = Some("holder_lost".into()));
            this.terminal_ended("terminal", window, cx);
            assert_eq!(this.chrome, original);
            assert_eq!(saved(this), original, "saving while disconnected must retain the slot");
            this.live.insert("t1".into(), json!({"pid": 1, "state": "live"}));
            this.tend_terminals(false, window, cx);
            assert!(this.terms["terminal"].view.read(cx).ended.is_none(), "recovered terminal reattaches");

            let mut closed = original.clone();
            closed.remove_slot("terminal");
            this.terms["terminal"].view.update(cx, |v, _| v.ended = Some("exited".into()));
            this.terminal_ended("terminal", window, cx);
            assert_eq!(this.chrome, closed, "exit removes only the slot");
            assert_eq!(saved(this), closed);

            let error = |kind| Err(crate::hc::RpcError(json!({"data": {"kind": kind}})).into());
            for (result, stale, removed) in [
                (Ok(json!({"state": "finished", "reason": "holder_lost"})), false, true),
                (error("not_found"), false, false),
                (error("unavailable"), false, false),
                (Ok(json!({"state": "finished", "reason": "holder_lost"})), true, false),
                (Ok(json!({"state": "live", "reason": "holder_lost"})), false, false),
            ] {
                this.chrome = original.clone();
                this.sync(window, cx);
                let generation = this.core_generation;
                if stale { this.core_generation += 1; }
                this.checking_closed = true;
                this.checked_closed(generation, vec![("terminal".into(), "t1".into(), result)], window, cx);
                assert!(!this.checking_closed);
                let expected = if removed { &closed } else { &original };
                assert_eq!(&this.chrome, expected);
                assert_eq!(&saved(this), expected);
            }
        }));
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
        cx.update(|window, cx| view.update(cx, |this, cx| this.open_overlay("menu".into(), serde_json::json!({ "kind": "popup", "mod": "heavy" }), window, cx)));
        cx.run_until_parked();
        let popup = |view: &gpui::Entity<super::AppWindow>, cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| {
                let this = view.read(cx);
                let o = this.overlays.iter().find(|o| o.id == "menu").expect("the popup stays open");
                let copy = this.copies.get(&o.slot);
                (copy.is_some_and(|c| c.root.is_some() && c.error.is_none()), o.focus.contains_focused(window, cx))
            })
        };
        assert_eq!(popup(&view, cx), (true, true), "the popup shows its mod and holds the keyboard");
        let note = serde_json::json!({ "kind": "toast", "notification": { "title": "Saved", "body": "", "level": "info" } });
        cx.update(|window, cx| view.update(cx, |this, cx| this.open_overlay("note".into(), note, window, cx)));
        let first = view.update(cx, |this, _| std::rc::Rc::downgrade(this.runtime.as_ref().unwrap()));
        cx.update(|window, cx| view.update(cx, |this, cx| this.restart_mods(window, cx)));
        cx.executor().advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        assert!(first.upgrade().is_none(), "the old VM is freed");
        assert_eq!(popup(&view, cx), (true, true), "on the new VM the popup shows its mod again");
        assert!(view.update(cx, |this, _| !this.overlays.iter().any(|o| o.id == "note")), "a toast is not shown twice");
        assert_eq!(view.update(cx, |this, _| this.copies.values().filter(|c| c.root.is_some()).count()), 2, "the block and the popup");
    }

    #[test]
    fn mods_post_system_notifications() {
        in_own_process("system_notifications");
    }

    /// A mod posts and withdraws its own notifications; the same tag replaces.
    /// A click comes back to the mod that posted it, also one from before the
    /// mod loaded (a click that started Herdr), and never to another mod.
    #[gpui::test]
    fn system_notifications(cx: &mut gpui::TestAppContext) {
        use gpui::SystemNotificationResponse;
        use serde_json::json;
        if !running_alone("system_notifications") {
            return;
        }
        let click = |tag: &str| SystemNotificationResponse { tag: tag.to_owned().into(), action_id: None };
        let main_js = r#"
import { View, div } from "gpui-kit";
import { systemNotify, withdrawSystemNotification, nextSystemNotificationClick, props, shared, setShared } from "herdr";
export default class extends View {
  init(_props, cx) {
    if (!props()?.listens) return;
    systemNotify({ tag: "t1", title: "Claude finished" });
    systemNotify({ tag: "t1", title: "Claude needs you", body: "approve Bash: make" });
    systemNotify({ tag: "t2", title: "Codex finished" });
    withdrawSystemNotification("t2");
    cx.spawn(async () => {
      for (;;) {
        const { tag } = await nextSystemNotificationClick();
        setShared("clicks", [...(shared("clicks") ?? []), tag]);
      }
    });
  }
  render() { return div(); }
}
"#;
        cx.update(|cx| {
            cx.set_app_identity("dev.herdr.test", "Herdr");
            super::follow_notification_clicks(cx);
        });
        // Clicked in Notification Center while Herdr wasn't running.
        cx.simulate_system_notification_response(click("herdr-mod/notes/t0"));
        cx.simulate_system_notification_response(click("herdr-mod/other/x"));
        let (view, cx) = open_window(cx, "notes", main_js, json!({ "id": "notes", "type": "block", "content": { "mod": "notes" } }));
        cx.run_until_parked();
        let clicks = || crate::mods::shared("clicks").unwrap_or(json!([]));
        assert_eq!(clicks(), json!([]));
        cx.update(|window, cx| view.update(cx, |this, cx| {
            this.open_overlay("listener".into(), json!({"kind": "window", "mod": "notes", "props": {"listens": true}}), window, cx);
        }));
        cx.run_until_parked();
        assert_eq!(clicks(), json!(["t0"]), "only the listening copy takes the held click");

        let delivered: Vec<(String, String, String)> = cx.delivered_system_notifications().iter().map(|n| (n.tag.to_string(), n.title.to_string(), n.body.to_string())).collect();
        assert_eq!(delivered, [("herdr-mod/notes/t1".to_owned(), "Claude needs you".to_owned(), "approve Bash: make".to_owned())], "the same tag replaces, a withdrawn one goes");
        assert!(cx.dismissed_system_notifications().iter().any(|t| t.as_ref() == "herdr-mod/notes/t2"));

        cx.simulate_system_notification_response(click("herdr-mod/notes/t1"));
        cx.run_until_parked();
        assert_eq!(clicks(), json!(["t0", "t1"]));

        // Settings' test button posts with its own tag; a click on it reaches no mod.
        cx.update(|window, cx| view.update(cx, |this, cx| this.run("app.test_notification", serde_json::Value::Null, window, cx)));
        assert_eq!(cx.shown_system_notifications().last().map(|n| n.tag.to_string()), Some("herdr-test".into()));
        cx.simulate_system_notification_response(click("herdr-test"));
        cx.run_until_parked();
        assert_eq!(clicks(), json!(["t0", "t1"]));

        cx.update(|window, cx| view.update(cx, |this, cx| {
            let note = json!({"kind": "toast", "notification": {
                "title": "Saved", "action": {"name": "app.settings", "args": {"section": "alerts"}},
            }});
            this.open_overlay("in-app".into(), note.clone(), window, cx);
            assert!(this.overlays.iter().any(|o| o.id == "in-app"));
            this.person.notifications = crate::settings::NotificationDelivery::System;
            this.open_overlay("system".into(), note, window, cx);
            assert!(!this.overlays.iter().any(|o| o.id == "system"));
        }));
        let sent = cx.shown_system_notifications().last().unwrap().clone();
        assert_eq!(sent.title.as_ref(), "Saved");
        cx.simulate_system_notification_response(click(&sent.tag));
        assert!(cx.dismissed_system_notifications().contains(&sent.tag));
        cx.update(|_, cx| assert!(view.read(cx).overlays.iter().any(|o| o.id == "settings")));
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
        let (view, cx) = open_window(cx, "home", "", json!({
            "id": "center", "type": "stack", "active": "main", "children": [
                { "id": "main", "type": "block", "content": { "tab": "active" } },
                { "id": "home", "type": "block", "content": { "mod": "home" } }
            ]
        }));
        let select = |child: &str, cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| view.update(cx, |this, cx| this.run("layout.select", json!({ "stack": "center", "child": child }), window, cx)));
            cx.run_until_parked();
        };
        select("home", cx);
        cx.update(|window, cx| view.update(cx, |this, cx| {
            this.model.add_space("sp1", "", "/tmp", crate::model::Tab::new("tb1", "", "p1", "t1"));
            this.sync(window, cx);
        }));
        cx.run_until_parked();
        let pane_focused = |cx: &mut gpui::VisualTestContext| cx.update(|window, cx| view.read(cx).pane_focus("p1", cx).unwrap().is_focused(window));
        assert!(!pane_focused(cx), "hidden, the pane can't hold the keyboard");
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
        let (view, cx) = open_window(cx, "unused", "", json!({
            "id": "root", "type": "block", "content": { "tab": "active" }
        }));
        cx.update(|window, cx| view.update(cx, |this, cx| {
            this.model.add_space("sp1", "", "/tmp", crate::model::Tab::new("tb1", "", "p1", "t1"));
            this.sync(window, cx);
            this.open_overlay("bottom".into(), json!({"kind": "dialog"}), window, cx);
            for kind in ["dialog", "popup"] {
                for name in ["tab.close", "pane.close"] {
                    let mut bindings = vec![None, Some(json!({}))];
                    if name == "tab.close" {
                        bindings.extend([Some(json!({"confirmed": true})), Some(json!({"id": null})), Some(json!({"id": null, "confirmed": true}))]);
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
        }));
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
        let (view, cx) = open_window(cx, "unused", "", json!({
            "id": "root", "type": "block", "content": { "tab": "active" }
        }));
        cx.update(|window, cx| view.update(cx, |this, cx| {
            this.model.add_space("sp1", "", "/tmp", crate::model::Tab::new("tb1", "", "p1", "t1"));
            this.sync(window, cx);
            let prompts = |this: &super::AppWindow| this.overlays.iter().filter(|o| o.id == "rename").count();
            this.run("tab.rename", json!({}), window, cx);
            assert_eq!(prompts(this), 1);
            this.run("tab.rename", json!({}), window, cx);
            assert_eq!(prompts(this), 0, "a second press closes the prompt");
            this.run("tab.rename", json!({}), window, cx);
            assert_eq!(prompts(this), 1, "and a third opens it again");
        }));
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
        let (view, cx) = open_window(cx, "order", r#"
            import { View, div } from "gpui-kit";
            import { setAgentOrder } from "herdr";
            export default class Order extends View {
                render() {
                    setAgentOrder(["t2", "t1"]);
                    return div();
                }
            }
        "#, json!({
            "id": "root", "type": "block", "content": { "mod": "order" }
        }));
        cx.update(|_, cx| view.update(cx, |this, _| {
            this.folders.retain(|id, _| id == "order");
            this.model = crate::model::Model::default();
            let mut tab = crate::model::Tab::new("tb1", "", "p1", "t1");
            tab.root.split("p1", super::Axis::Row, crate::model::pane("p2", "t2"), "split".into());
            this.model.add_space("sp1", "", "/tmp", tab);
            this.model.set_word("t1", Some("idle".into()), Some("claude".into()), false);
            this.model.set_word("t2", Some("idle".into()), Some("codex".into()), false);
        }));
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.update(|window, cx| view.update(cx, |this, cx| {
            for (index, pane) in [(1, "p2"), (2, "p1")] {
                let reply = this.run_as("agent.select", json!({ "index": index }), false, window, cx);
                assert!(reply.get("error").is_none(), "{reply}");
                assert_eq!(this.model.focused_pane().as_deref(), Some(pane));
            }
            for index in [json!(0), json!(3), json!(-1), json!(1.5)] {
                let reply = this.run_as("agent.select", json!({ "index": index }), false, window, cx);
                assert!(reply.get("error").is_some(), "{reply}");
                assert_eq!(this.model.focused_pane().as_deref(), Some("p1"), "invalid index {index} leaves focus alone");
            }
        }));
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
        let (view, cx) = open_window(cx, "unused", "", json!({
            "id": "root", "type": "block", "content": { "tab": "active" }
        }));
        cx.simulate_resize(gpui::size(gpui::px(1000.0), gpui::px(600.0)));
        let mut split = crate::model::Tab::new("tb1", "", "p1", "t1");
        split.root.split("p1", super::Axis::Row, crate::model::pane("p2", "t2"), "row".into());
        view.update_in(cx, |this, window, cx| {
            this.model.add_space("sp1", "", "/tmp", split);
            this.documents.entry(String::new()).or_default().available = true;
            this.sync(window, cx);
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let sizes = |this: &super::AppWindow| serde_json::to_value(&this.model.tab("tb1").unwrap().root).unwrap();
        view.update_in(cx, |this, window, cx| {
            let before = sizes(this);
            let r = this.run_as("pane.resize", json!({ "pane": "p1", "direction": "sideways" }), false, window, cx);
            assert!(r.get("error").is_some(), "{r}");
            assert!(this.run_as("pane.resize", json!({ "pane": "nope", "direction": "left" }), false, window, cx).get("error").is_some());
            this.documents.get_mut("").unwrap().available = false;
            let r = this.run_as("pane.resize", json!({ "pane": "p1", "direction": "right" }), false, window, cx);
            assert!(r.get("error").is_some(), "its machine's layout is unavailable: {r}");
            assert_eq!(sizes(this), before);
            this.documents.get_mut("").unwrap().available = true;
            let r = this.run_as("pane.resize", json!({ "pane": "p1", "direction": "right" }), false, window, cx);
            assert!(r.get("error").is_none(), "{r}");
            assert_ne!(sizes(this), before, "the divider moved");
            this.model.tab_mut("tb1").unwrap().root.split("p1", super::Axis::Column, crate::model::pane("p3", "t3"), "col".into());
            this.sync(window, cx);
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let hide = |this: &mut super::AppWindow, hidden: bool| this.model.tab_mut("tb1").unwrap().root.find_mut("col").unwrap().hidden = hidden;
        view.update_in(cx, |this, window, cx| {
            hide(this, true);
            let before = sizes(this);
            let r = this.run_as("pane.resize", json!({ "pane": "p1", "direction": "down" }), false, window, cx);
            assert!(r.get("error").is_some(), "drawn before, but in a hidden branch now: {r}");
            assert_eq!(sizes(this), before);
            hide(this, false);
            let stack = this.model.tab_mut("tb1").unwrap().root.find_mut("col").unwrap();
            stack.kind = super::Kind::Stack { children: stack.children().to_vec(), active: Some("p3".into()), header: None };
            let before = sizes(this);
            for pane in ["p1", "col"] {
                let r = this.run_as("pane.resize", json!({ "pane": pane, "direction": "right" }), false, window, cx);
                assert!(r.get("error").is_some(), "the inactive pane and its container cannot resize the visible row: {r}");
                assert_eq!(sizes(this), before);
            }
            this.model.add_tab("sp1", crate::model::Tab::new("tb2", "", "q1", "u1"));
            this.sync(window, cx);
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        view.update_in(cx, |this, window, cx| {
            let before = sizes(this);
            let r = this.run_as("pane.resize", json!({ "pane": "p1", "direction": "left" }), false, window, cx);
            assert!(r.get("error").is_some(), "drawn before, but not on screen now: {r}");
            assert_eq!(sizes(this), before);
            let r = this.run_as("pane.resize", json!({ "direction": "left" }), false, window, cx);
            assert!(r.get("error").is_none(), "the focused pane, with nothing beside it: nothing to move, {r}");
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
        let (view, cx) = open_window(cx, "unused", "", json!({
            "id": "root", "type": "block", "content": { "tab": "active" }
        }));
        cx.update(|window, cx| view.update(cx, |this, cx| {
            this.model.add_space("sp1", "", "/tmp", crate::model::Tab::new("tb1", "", "p1", "t1"));
            this.documents.entry(String::new()).or_default().available = true;
            this.sync(window, cx);
            let title = |this: &super::AppWindow| this.model.tab("tb1").and_then(|c| c.root.find("p1")).and_then(|n| n.title.clone());
            let r = this.run_as("pane.rename", json!({ "pane": "p1", "name": "  server  " }), false, window, cx);
            assert!(r.get("error").is_none(), "{r}");
            assert_eq!(title(this).as_deref(), Some("server"), "trimmed");
            assert!(this.run_as("pane.rename", json!({ "name": "" }), false, window, cx).get("error").is_none());
            assert_eq!(title(this), None, "empty: unnamed again (default: the focused pane)");
            assert!(this.run_as("pane.rename", json!({ "pane": "nope", "name": "x" }), false, window, cx).get("error").is_some());
            assert!(this.run_as("pane.rename", json!({ "pane": "p1" }), false, window, cx).get("error").is_some(), "scripts get no prompt");
            this.run("pane.rename", json!({}), window, cx);
            assert_eq!(this.overlays.iter().filter(|o| o.id == "rename").count(), 1, "a person is asked");
        }));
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
        let (view, cx) = open_window(cx, "unused", "", serde_json::json!({
            "id": "pane", "type": "block", "content": { "terminal": "t1" }
        }));
        cx.update(|window, cx| view.update(cx, |this, cx| {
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
        }));
        cx.deactivate_window();
        cx.update(|window, cx| view.update(cx, |this, cx| {
            assert!(this.focused_path(window, cx).contains("pane"));
        }));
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
        let (view, cx) = open_window(cx, "unused", "", json!({
            "id": "main", "type": "block", "content": { "tab": "active", "pane": { "veil": 0.5 } }
        }));
        cx.update(|window, cx| view.update(cx, |this, cx| {
            this.model.add_space("s1", "one", "", crate::model::Tab::new("a", "a", "pa", "t1"));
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
            assert_eq!(veils(this), (None, Some(0.5)), "the keyboard elsewhere veils nothing more");
            assert!(this.model.focus_pane("pb"));
            this.sync(window, cx);
            assert_eq!(veils(this), (Some(0.5), None));
        }));
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let veiled = cx.update(|_, cx| view.read_with(cx, |this, _| this.bounds.borrow().get("pa").copied())).expect("pa was painted");
        cx.simulate_click(veiled.center(), Default::default());
        cx.update(|window, cx| view.update(cx, |this, cx| {
            assert_eq!(this.model.focused_pane().as_deref(), Some("pa"), "a click goes through the veil");
            assert_eq!((this.veil(Some(0.5), "pa"), this.veil(Some(0.5), "pb")), (None, Some(0.5)));
            // Zooming the other pane selects it: it's the one drawn.
            this.run("pane.zoom", json!({ "pane": "pb" }), window, cx);
            assert_eq!(this.model.focused_pane().as_deref(), Some("pb"));
            assert_eq!((this.veil(Some(0.5), "pa"), this.veil(Some(0.5), "pb")), (None, None), "a zoomed tab isn't veiled");
        }));
    }

    #[test]
    fn only_the_launching_view_claims_terminal_size_once() {
        in_own_process("launch_attach_size");
    }

    #[gpui::test]
    fn launch_attach_size(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("launch_attach_size") { return; }
        let (view, cx) = open_window(cx, "unused", "", json!({"id":"test","type":"row","children":[]}));
        let (send, requests) = std::sync::mpsc::channel();
        let mut channel = 0;
        let mut addresses = ["t1", "t2"].into_iter();
        let mut core = crate::hc::with_test_rpc(move |request| {
            Some(Ok(match request["method"].as_str() {
                Some("terminal.run") => json!({"address":addresses.next().unwrap()}),
                Some("terminal.attach") => {
                    send.send(request["params"].clone()).unwrap();
                    channel += 1;
                    json!({"channel":channel,"size_control":true})
                }
                _ => json!({}),
            }))
        });
        std::sync::Arc::get_mut(&mut core).unwrap().hello = json!({"features":["size_control"]});
        let pane = view.update_in(cx, |this, window, cx| {
            this.core = core;
            this.documents.entry(String::new()).or_default().available = true;
            let mut launch = this.prepare_space("one", None, None, None, None, None, true, window);
            launch.size = Some((93, 27));
            let pane = launch.pane.clone();
            this.start_launch(launch, "space.new", None, window, cx);
            pane
        });
        cx.run_until_parked();
        assert!(requests.try_recv().is_err());
        view.update_in(cx, |this, _, cx| {
            this.terms[&pane].view.read(cx).fit(107, 32, gpui::size(gpui::px(8.), gpui::px(18.)), 1.);
        });
        cx.run_until_parked();
        let first = requests.try_recv().unwrap();
        assert_eq!(first["resumed"], false);
        assert_eq!(first["cols"], 107);
        assert_eq!(first["rows"], 32);
        view.update_in(cx, |this, _, cx| {
            this.terms[&pane].view.update(cx, |v, cx| v.reattach(this.core.clone(), cx));
        });
        cx.run_until_parked();
        assert_eq!(requests.try_recv().unwrap()["resumed"], true);

        // The same sync restores an old pane and creates an unpainted tab.
        view.update_in(cx, |this, window, cx| {
            this.terms.remove(&pane);
            this.live.insert("t1".into(), json!({"labels":{"herdr.launch":pane},"cols":85,"rows":25}));
            let mut launch = this.prepare_tab(None, "two", None, None, None, false, window).unwrap();
            launch.size = Some((93, 27));
            this.start_launch(launch, "tab.new", None, window, cx);
        });
        cx.run_until_parked();
        cx.executor().advance_clock(std::time::Duration::from_millis(100));
        cx.run_until_parked();
        let attached: Vec<_> = requests.try_iter().collect();
        assert_eq!(attached.len(), 2);
        for (address, resumed, cols, rows) in [("t1", true, 85, 25), ("t2", false, 93, 27)] {
            let request = attached.iter().find(|r| r["terminal"] == address).unwrap();
            assert_eq!(request["resumed"], resumed);
            assert_eq!(request["cols"], cols);
            assert_eq!(request["rows"], rows);
        }
    }

    #[test]
    fn terminal_launch_completes_without_holding_up_the_window() {
        in_own_process("delayed_terminal_launch");
    }

    #[gpui::test]
    fn delayed_terminal_launch(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("delayed_terminal_launch") { return; }
        let (view, cx) = open_window(cx, "unused", "", json!({"id":"test","type":"row","children":[]}));
        let core = crate::hc::with_test_rpc(|request| {
            if request["method"] != "terminal.run" { return Some(Ok(json!({}))); }
            match request.pointer("/params/argv/0").and_then(serde_json::Value::as_str) {
                Some("split") => Some(Ok(json!({"address":"t-split"}))),
                Some("stale") => Some(Ok(json!({"address":"t-stale"}))),
                Some("timeout") => Some(Err(json!({"kind":"unavailable","message":"no reply from core"}))),
                _ => Some(Err(json!({"kind":"spawn_failed","message":"program refused to start"}))),
            }
        });
        let launch = |this: &mut super::AppWindow, name: &str, args, window: &mut gpui::Window, cx: &mut gpui::Context<super::AppWindow>| {
            let (reply, result) = std::sync::mpsc::channel();
            this.handle(super::Request::Control { cmd: json!({"do":name,"args":args}), reply }, window, cx);
            assert!(matches!(result.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)));
            result
        };
        let split = view.update_in(cx, |this, window, cx| {
            this.core = core;
            this.documents.entry(String::new()).or_default().available = true;
            this.model.add_space("s1", "one", "", crate::model::Tab::new("a", "", "pa", "ta"));
            this.model.add_space("s2", "two", "", crate::model::Tab::new("b", "", "pb", "tb"));
            this.run_as("space.select", json!({"id":"s1"}), false, window, cx);
            let result = launch(this, "pane.split", json!({"direction":"right","argv":["split"]}), window, cx);
            let pending = this.pending_launches.iter().next().unwrap();
            this.live.insert("t-split".into(), json!({
                "state":"live", "labels":{"herdr.space":"s1","herdr.tab":"a","herdr.launch":pending}
            }));
            this.reconcile(window, cx);
            assert!(!this.checking_adoptions.contains(""), "the new terminal is owned by its pending launch");
            // Away and back still counts as newer navigation.
            for id in ["s2", "s1"] {
                assert_eq!(this.run_as("space.select", json!({"id":id}), false, window, cx), json!({"ok":true}));
            }
            result
        });
        cx.run_until_parked();
        let split = split.try_recv().unwrap();
        assert_eq!(split["terminal"], "t-split");
        let stale = view.update_in(cx, |this, window, cx| {
            this.reconcile(window, cx);
            assert_eq!(this.model.tab("a").unwrap().root.panes().len(), 2);
            assert_eq!(this.model.focused_pane().as_deref(), Some("pa"));
            assert!(this.pending_launches.is_empty());
            let result = launch(this, "pane.split", json!({"pane":"pa","direction":"down","argv":["stale"]}), window, cx);
            this.model.remove_pane("pa");
            result
        });
        cx.run_until_parked();
        assert_eq!(stale.try_recv().unwrap()["error"], "the target pane changed during launch");

        for (program, error) in [("error", "program refused to start"), ("timeout", "no reply from core")] {
            let reply = view.update_in(cx, |this, window, cx| {
                launch(this, "pane.split", json!({"direction":"right","argv":[program]}), window, cx)
            });
            cx.run_until_parked();
            let reply = reply.try_recv().unwrap();
            assert!(reply["error"].as_str().unwrap().contains(error), "{reply}");
            view.update_in(cx, |this, _, _| {
                assert!(this.pending_launches.is_empty());
                assert_eq!(this.model.spaces.len(), 2);
                assert!(this.model.pane_of("t-stale").is_none());
            });
        }
        view.update_in(cx, |this, window, cx| {
            this.run("terminal.open", json!({"argv":["error"]}), window, cx);
        });
        cx.run_until_parked();
        view.update_in(cx, |this, _, _| {
            assert!(this.overlays.iter().any(|overlay| overlay.kind == super::OverlayKind::Toast));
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
        let (view, cx) = open_window(cx, "board", "", json!({
            "id": "main", "type": "block", "content": { "tab": "active" }
        }));
        let shown = |cx: &mut gpui::VisualTestContext| cx.update(|_, cx| view.read_with(cx, |this, _| {
            (this.model.active.clone().unwrap_or_default(), this.model.active_tab().map(|c| c.id.clone()).unwrap_or_default())
        }));
        let new_tab = |args: serde_json::Value, cx: &mut gpui::VisualTestContext| cx.update(|window, cx| view.update(cx, |this, cx| {
            // No core here: count its layout as read, as a connected core's would be.
            this.documents.entry(String::new()).or_default().available = true;
            this.run_as("tab.new", args, false, window, cx)
        }));
        cx.update(|window, cx| view.update(cx, |this, cx| {
            this.model.add_space("s1", "one", "", crate::model::Tab::new("a", "a", "pa", "t1"));
            this.model.add_space("s2", "two", "", crate::model::Tab::new("b", "b", "pb", "t2"));
            this.model.select_tab("a");
            this.sync(window, cx);
        }));
        assert_eq!(shown(cx), ("s1".into(), "a".into()));

        let here = new_tab(json!({ "space": "s1", "mod": "board", "focus": false }), cx);
        assert_eq!(here["space"], "s1", "{here}");
        assert_eq!(shown(cx), ("s1".into(), "a".into()));
        let s1_tabs = cx.update(|_, cx| view.read_with(cx, |this, _| this.model.space("s1").unwrap().tabs.len()));
        assert_eq!(s1_tabs, 2);
        let refused = new_tab(json!({ "space": "s1", "mod": "board", "focus": "false" }), cx);
        assert!(refused["error"].as_str().is_some_and(|e| e.contains("true or false")), "{refused}");
        let there = new_tab(json!({ "space": "s2", "mod": "board", "focus": false }), cx);
        assert_eq!(there["space"], "s2", "{there}");
        assert_eq!(shown(cx), ("s1".into(), "a".into()));
        let s2_selected = cx.update(|_, cx| view.read_with(cx, |this, _| this.model.space("s2").unwrap().active.clone()));
        assert_eq!(s2_selected.as_deref(), Some("b"), "s2 still opens on its own tab");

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
        let (view, cx) = open_window(cx, "unused", "", json!({
            "id": "main", "type": "block", "content": { "tab": "active" }
        }));
        cx.update(|window, cx| view.update(cx, |this, cx| {
            this.model.add_space("s1", "one", "", crate::model::Tab::new("a", "a", "pa", "t1"));
            this.model.add_tab("s1", crate::model::Tab::new("b", "b", "pb", "t2"));
            this.model.add_space("s2", "two", "", crate::model::Tab::new("c", "c", "pc", "t3"));
            this.model.select_tab("a");
            this.sync(window, cx);
            this.dispatch("terminal.search", &json!({}), true, window, cx);
        }));
        cx.run_until_parked();
        cx.simulate_keystrokes("n e e d l e");
        for (action, args) in [
            ("tab.select", json!({"id": "b"})),
            ("tab.select", json!({"id": "a"})),
            ("space.select", json!({"id": "s2"})),
            ("space.select", json!({"id": "s1"})),
        ] {
            cx.update(|window, cx| view.update(cx, |this, cx| {
                this.dispatch(action, &args, true, window, cx);
            }));
            cx.run_until_parked();
            if args["id"] == "a" || args["id"] == "s1" {
                cx.update(|window, cx| view.update(cx, |this, cx| {
                    let term = this.pane_term("pa").unwrap();
                    assert!(!term.focus.is_focused(window), "returning must not send a find query to the program");
                    assert!(this.pane_focus("pa", cx).unwrap().is_focused(window));
                    assert!(this.focused_path(window, cx).contains("pa"), "Find focus must keep the pane ring");
                }));
                cx.simulate_keystrokes("x");
            }
        }
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        cx.update(|window, cx| view.update(cx, |this, _| {
            assert!(this.pane_term("pa").unwrap().focus.is_focused(window));
        }));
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
        let (view, cx) = open_window(cx, "probe", "import { View, div } from \"gpui-kit\";\nexport default class P extends View { render() { return div(); } }", json!({ "id": "probe", "type": "block", "content": { "mod": "probe" } }));
        cx.run_until_parked();
        let roots: Vec<_> = view.update(cx, |this, _| this.copies.values().filter_map(|c| c.root.clone()).collect());
        assert!(!roots.is_empty(), "no mod loaded");
        let running = |cx: &mut gpui::VisualTestContext| roots.iter().filter(|r| r.read_with(cx, |r, _| r.toast_clock_running())).count();
        assert_eq!(running(cx), 0, "no toasts, no clock");
        let root = roots[0].clone();
        cx.update(|window, cx| root.update(cx, |r, cx| r.push_toast(herdr_shell::ToastRequest::new("Saved"), window, cx)));
        assert_eq!(running(cx), 1, "a toast starts its root's clock, and only its");
        cx.executor().advance_clock(herdr_shell::ToastRequest::DEFAULT_TIMEOUT / 2);
        cx.run_until_parked();
        assert_eq!((running(cx), root.read_with(cx, |r, _| r.toast_count())), (1, 1), "still up, still ticking");
        cx.executor().advance_clock(herdr_shell::ToastRequest::DEFAULT_TIMEOUT * 2);
        cx.run_until_parked();
        assert_eq!(root.read_with(cx, |r, _| r.toast_count()), 0, "the toast timed out and left");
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
        let (view, cx) = open_window(cx, "probe", probe, json!({
            "id": "root", "type": "row", "children": [
                { "id": "main", "type": "block", "content": { "tab": "active" } },
                { "id": "probe", "type": "block", "content": { "mod": "probe" } }
            ]
        }));
        cx.update(|window, cx| {
            window.activate_window();
            view.update(cx, |this, cx| {
                this.model.add_space("s1", "one", "", crate::model::Tab::new("a", "a", "pa", "t1"));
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
        let (view, cx) = open_window(cx, "probe", probe, json!({
            "id": "main", "type": "block", "content": {
                "tab": "active",
                "pane": {"lone": true, "radius": 0, "header": {
                    "content": {"mod": "probe"}, "program_background": true
                }}
            }
        }));
        let term = cx.update(|window, cx| view.update(cx, |this, cx| {
            this.model.add_space("s1", "one", "", crate::model::Tab::new("a", "a", "pa", "t1"));
            this.live.insert("t1".into(), json!({"address": "t1"}));
            this.sync(window, cx);
            this.terms["pa"].view.clone()
        }));
        let draw = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear(cx));
        };
        draw(cx);
        assert_eq!(crate::mods::shared("probe.color"), Some(json!(null)));

        let fill = |rows, rgb| (1..=rows).map(|row| format!("\x1b[{row};1H\x1b[48;2;{rgb}m\x1b[2K")).collect::<String>();
        let output = |cx: &mut gpui::VisualTestContext, bytes: &[u8]| {
            term.update(cx, |t, cx| t.ingest_test_output(bytes, cx));
            cx.executor().advance_clock(std::time::Duration::from_millis(34));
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
        let popup: String = (3..rows - 1).map(|row| format!("\x1b[{row};3H\x1b[48;2;173;55;79m{fill_popup}")).collect();
        output(cx, popup.as_bytes());
        assert_eq!(crate::mods::shared("probe.color"), Some(json!("#185795")));

        // Shrinking truncates the blue part of this screen without any program output.
        let red_strip = " ".repeat(10);
        let strip: String = (1..=rows).map(|row| format!("\x1b[{row};1H\x1b[48;2;173;55;79m{red_strip}")).collect();
        output(cx, format!("{blue}{strip}").as_bytes());
        assert_eq!(crate::mods::shared("probe.color"), Some(json!("#185795")));
        let height = cx.update(|window, _| window.viewport_size().height);
        cx.simulate_resize(gpui::size(gpui::px(88.), height));
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(term.update(cx, |t, _| t.dimensions().0) <= 10);
        assert_eq!(term.update(cx, |t, _| t.program_background()), Some(crate::vt::Rgb(173, 55, 79)));
        assert_eq!(crate::mods::shared("probe.color"), Some(json!("#ad374f")));

        // Ghostty releases the hold during resize. The first resized draw is normal.
        output(cx, b"\x1b[?2026h\x1b[?1049l");
        assert_eq!(crate::mods::shared("probe.color"), Some(json!("#ad374f")));
        cx.simulate_resize(gpui::size(gpui::px(184.), height));
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert_eq!(term.update(cx, |t, _| t.program_background()), None);
        assert_eq!(crate::mods::shared("probe.color"), Some(json!(null)));

        let rows = term.update(cx, |t, _| t.dimensions().1);
        let mixed: String = (1..=rows).map(|row| {
            let rgb = if row <= rows * 3 / 5 { "173;55;79" } else { "24;87;149" };
            format!("\x1b[{row};1H\x1b[48;2;{rgb}m\x1b[2K")
        }).collect();
        output(cx, format!("\x1b[?1049h\x1b]11;#234567\x07{mixed}").as_bytes());
        assert_eq!(crate::mods::shared("probe.color"), Some(json!(null)));
        output(cx, b"\x1b[49m\x1b[2J");
        assert_eq!(crate::mods::shared("probe.color"), Some(json!("#234567")));
        output(cx, mixed.as_bytes());
        assert_eq!(crate::mods::shared("probe.color"), Some(json!(null)));
        output(cx, b"\x1b]111\x07");
        output(cx, format!("\x1b[?1049h{}", fill(rows, "24;87;149")).as_bytes());
        assert_eq!(crate::mods::shared("probe.color"), Some(json!("#185795")));
        cx.update(|window, cx| view.update(cx, |this, cx| {
            let Kind::Block { content: Content::Context { pane: Some(frame), .. } } = &mut this.chrome.kind else { panic!("expected a pane frame") };
            frame.header.as_mut().unwrap().program_background = false;
            this.sync(window, cx);
        }));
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
            cx.executor().advance_clock(std::time::Duration::from_secs(1));
            cx.run_until_parked();
            crate::mods::shared("probe.seen").and_then(|v| v.as_array()?.last().cloned())
        };
        for _ in 0..2 {
            cx.update(|window, _| window.activate_window());
            assert_eq!(seen(cx), Some(json!(true)), "focused: {:?}", crate::mods::shared("probe.seen"));
            cx.deactivate_window();
            assert_eq!(seen(cx), Some(json!(false)), "blurred: {:?}", crate::mods::shared("probe.seen"));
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
            cx.executor().advance_clock(std::time::Duration::from_millis(300));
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
        let (view, cx) = open_window(cx, "selection-probe", probe, json!({
            "id": "root", "type": "row", "children": [
                {"id": "main", "type": "block", "content": {"tab": "active"}},
                {"id": "agent", "type": "block", "content": {"agent": "focused"}},
                {"id": "probe", "type": "block", "content": {"mod": "selection-probe"}}
            ],
            "floating": [{"id": "float", "content": {"terminal": "t2"}}]
        }));
        cx.update(|window, cx| view.update(cx, |this, cx| {
            this.model.add_space("s1", "one", "", crate::model::Tab::new("a", "a", "pa", "t1"));
            for address in ["t1", "t2", "t3"] {
                this.live.insert(address.into(), json!({"address": address}));
            }
            this.agent = Some("t3".into());
            this.sync(window, cx);
        }));
        cx.run_until_parked();
        for (slot, col) in [("pa", 1), ("float:float", 2), ("agent", 3)] {
            cx.update(|window, cx| view.update(cx, |this, cx| {
                this.terms[slot].focus.focus(window, cx);
                let result = this.run_as("terminal.select", json!({"at": {"row": 0, "col": col}}), false, window, cx);
                assert!(result.get("error").is_none(), "{result}");
                assert_eq!(this.focused_terminal(window, cx).unwrap().address, this.terms[slot].address);
            }));
            cx.run_until_parked();
            let focused = crate::mods::shared("probe.focused").unwrap();
            assert_eq!(focused["terminal"], "t1", "logical identity stays with the model pane");
            assert_eq!(focused["selection"]["end"], json!({"row": 0, "col": col}), "{slot}: {focused}");
        }
        // Moving the keyboard alone must publish the destination's existing selection.
        for (slot, col) in [("float:float", 2), ("pa", 1), ("agent", 3)] {
            cx.update(|window, cx| view.update(cx, |this, cx| this.terms[slot].focus.focus(window, cx)));
            cx.run_until_parked();
            let focused = crate::mods::shared("probe.focused").unwrap();
            assert_eq!(focused["selection"]["end"], json!({"row": 0, "col": col}), "{slot}: {focused}");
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
        let (view, cx) = open_window(cx, "row-probe", probe, json!({
            "id": "root", "type": "row", "children": [
                {"id": "main", "type": "block", "content": {"tab": "active"}},
                {"id": "probe", "type": "block", "content": {"mod": "row-probe"}}
            ],
            "floating": [{"id": "float", "content": {"terminal": "t1"}}]
        }));
        cx.update(|window, cx| view.update(cx, |this, cx| {
            this.model.add_space("s1", "one", "", crate::model::Tab::new("a", "a", "pa", "t1"));
            this.model.add_tab("s1", crate::model::Tab::new("b", "b", "pb", "t2"));
            this.model.select_tab("a");
            for address in ["t1", "t2"] {
                this.live.insert(address.into(), json!({"address": address}));
            }
            this.sync(window, cx);
        }));
        cx.run_until_parked();
        let (pane, float) = view.update(cx, |this, _| {
            (this.terms["pa"].view.clone(), this.terms["float:float"].view.clone())
        });
        cx.update(|window, cx| {
            pane.update(cx, |term, cx| {
                term.ingest_test_output(format!("界{}", "\r\nhistory".repeat(60)).as_bytes(), cx);
                term.focus_handle().focus(window, cx);
            });
            float.update(cx, |term, cx| term.ingest_test_output(b"float", cx));
            view.update(cx, |this, cx| this.scroll_terminal(&json!({"terminal": "t1", "to": "top"}), window, cx).unwrap());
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
        assert_eq!(rows["rows"][0]["cells"][0], json!({"text": "界", "wide": true}));
        assert_eq!(rows["rows"][0]["wrapped"], false);
        assert!(rows["total"].as_u64().unwrap() >= 61);
        command(cx, "validate");
        assert_eq!(crate::mods::shared("probe.rejected"), Some(json!([true, true, true, true])));

        let from_bottom = pane.update(cx, |term, _| term.scroll_metrics().unwrap().from_bottom);
        command(cx, "remember");
        pane.update(cx, |term, cx| term.ingest_test_output(b"\r\nmore", cx));
        cx.executor().advance_clock(std::time::Duration::from_millis(40));
        cx.run_until_parked();
        assert!(pane.update(cx, |term, _| term.scroll_metrics().unwrap().from_bottom) > from_bottom);
        command(cx, "compare");
        assert_eq!(crate::mods::shared("probe.stable"), Some(json!(true)), "output repainted the terminal without refreshing a row reader");

        cx.update(|window, cx| float.update(cx, |term, cx| term.focus_handle().focus(window, cx)));
        cx.run_until_parked();
        assert_eq!(read(cx)["rows"][0]["cells"][0]["text"], "f", "prefer the view with keyboard focus");
        cx.update(|window, cx| view.update(cx, |this, cx| this.focus.focus(window, cx)));
        cx.run_until_parked();
        cx.update(|window, cx| {
            for term in [&pane, &float] {
                assert!(term.read(cx).on_screen_this_frame());
                assert!(!term.read(cx).owns_keyboard_focus(window, cx));
            }
        });
        assert_eq!(read(cx)["rows"][0]["cells"][0]["text"], "界", "prefer the owning pane when both views are equally visible");
        cx.update(|window, cx| view.update(cx, |this, cx| {
            this.model.select_tab("b");
            this.sync(window, cx);
            this.terms["pb"].focus.focus(window, cx);
        }));
        cx.run_until_parked();
        assert_eq!(read(cx)["rows"][0]["cells"][0]["text"], "f", "prefer the visible view to the hidden owning pane");

        cx.update(|window, cx| view.update(cx, |this, cx| {
            this.chrome.floating.clear();
            this.sync(window, cx);
        }));
        cx.run_until_parked();
        assert_eq!(read(cx)["rows"][0]["cells"][0]["text"], "界");
        cx.update(|window, cx| view.update(cx, |this, cx| {
            this.model.remove_tab("a");
            this.sync(window, cx);
        }));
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

    /// What a `{"command":"tab.move","args":{"by":-1}}` key runs.
    #[test]
    fn tab_move_by_steps_the_active_tab() {
        in_own_process("tab_move_by");
    }

    #[gpui::test]
    fn tab_move_by(cx: &mut gpui::TestAppContext) {
        use serde_json::json;
        if !running_alone("tab_move_by") { return; }
        let (view, cx) = open_window(cx, "unused", "", json!({
            "id": "context", "type": "block", "content": { "tab": "active" }
        }));
        let order = |this: &super::AppWindow|this.model.active_space().unwrap().tabs.iter().map(|c| c.id.clone()).collect::<Vec<_>>();
        view.update_in(cx, |this, window, cx| {
            this.model.add_space("space", "test", "/", super::Tab::new("t1", "", "a", "term-a"));
            this.model.add_tab_unselected("space", super::Tab::new("t2", "", "b", "term-b"));
            this.model.add_tab_unselected("space", super::Tab::new("t3", "", "c", "term-c"));
            this.documents.entry(String::new()).or_default().available = true;
            this.sync(window, cx);
            for (by, expected) in [(1, ["t2", "t1", "t3"]), (1, ["t2", "t3", "t1"]), (1, ["t1", "t2", "t3"]), (-1, ["t2", "t3", "t1"])] {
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
                window.painted_quads().iter().any(|quad| quad.border_color == super::c("#d8295f"))
            })
        };
        assert!(!cover_painted(cx), "no space");

        view.update_in(cx, |this, window, cx| {
            this.model.add_space("space", "test", "/", super::Tab::new("tab", "", "a", "term-a"));
            this.sync(window, cx);
        });
        assert!(!cover_painted(cx), "one pane");

        view.update_in(cx, |this, window, cx| {
            let tab = this.model.tab_mut("tab").unwrap();
            tab.root.split("a", super::Axis::Row, crate::model::pane("b", "term-b"), "row".into());
            tab.zoomed = Some("a".into());
            this.sync(window, cx);
        });
        assert!(!cover_painted(cx), "zoomed split");

        layout["children"][0]["content"]["pane"]["focus"]["color"] = json!("#00ff00");
        view.update_in(cx, |this, window, cx| this.run("layout.set", json!({"layout": layout}), window, cx));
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
        let corner_masks = |quads: &[gpui::Quad], color, rounded| {
            let mut groups: Vec<(gpui::Bounds<gpui::ScaledPixels>, gpui::Bounds<gpui::ScaledPixels>)> = Vec::new();
            for quad in quads {
                if quad.border_color != color || (rounded && quad.corner_radii == Default::default()) {
                    continue;
                }
                if let Some((_, mask)) = groups.iter_mut().find(|(bounds, _)| *bounds == quad.bounds) {
                    *mask = mask.union(&quad.content_mask.bounds);
                } else {
                    groups.push((quad.bounds, quad.content_mask.bounds));
                }
            }
            let mut masks = groups.into_iter().map(|(_, mask)| mask).collect::<Vec<_>>();
            masks.sort_by(|a, b| {
                a.origin.y.0.total_cmp(&b.origin.y.0)
                    .then_with(|| a.origin.x.0.total_cmp(&b.origin.x.0))
            });
            masks
        };
        let covers = |cx: &mut gpui::VisualTestContext, color| corner_masks(&painted(cx), super::c(color), false);
        let corners_with_border_arcs = |cx: &mut gpui::VisualTestContext| {
            let quads = painted(cx);
            let arcs = corner_masks(&quads, super::c(border), true);
            corner_masks(&quads, super::c(desk), false).iter().filter(|cover| {
                arcs.iter().any(|line| cover.intersect(line) == *line)
            }).count()
        };
        assert!(covers(cx, desk).is_empty(), "no tab");

        view.update_in(cx, |this, window, cx| {
            let one = super::Tab::new("one", "", "a", "term-a");
            let mut split = super::Tab::new("split", "", "b", "term-b");
            split.root.split("b", super::Axis::Row, crate::model::pane("c", "term-c"), "row".into());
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
        assert!(covers(cx, border).is_empty(), "the unframed pane has no border");

        let mut framed = block.clone();
        framed["content"]["pane"]["lone"] = json!(true);
        for (layout, expected) in [(framed, 4), (block.clone(), 0)] {
            view.update_in(cx, |this, window, cx| {
                this.run("layout.set", json!({ "layout": layout }), window, cx);
            });
            assert_eq!(corners_with_border_arcs(cx), expected, "border arcs on the lone pane");
        }

        let select = |cx: &mut gpui::VisualTestContext, id| {
            view.update_in(cx, |this, window, cx| {
                assert!(this.model.select_tab(id));
                this.sync(window, cx);
            });
        };
        select(cx, "split");
        assert_eq!(covers(cx, desk).len(), single.len() * 2, "both split panes round");
        assert_eq!(corners_with_border_arcs(cx), 8, "both pane borders follow all four corners");
        view.update_in(cx, |this, window, cx| {
            this.model.tab_mut("split").unwrap().zoomed = Some("b".into());
            this.sync(window, cx);
        });
        assert_eq!(covers(cx, desk), single, "the zoomed pane occupies the same corners");
        assert_eq!(corners_with_border_arcs(cx), 4, "the zoomed pane keeps its border arcs");
        select(cx, "one");
        assert_eq!(covers(cx, desk), single, "returning to the lone pane keeps its shape");
        select(cx, "empty");
        assert!(covers(cx, desk).is_empty(), "an empty tab has no pane cut");

        view.update_in(cx, |this, window, cx| {
            let tab = this.model.tab_mut("split").unwrap();
            tab.root.find_mut("c").unwrap().background = Some(super::Paint::Color("#222222".into()));
            this.sync(window, cx);
        });
        select(cx, "split");
        assert!(covers(cx, desk).is_empty(), "zoom cannot hide a conflicting backdrop");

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
        assert!(!covers(cx, outside).is_empty(), "the container cover is painted");
        assert!(covers(cx, desk).is_empty(), "the pane does not add a second cover");
    }

    #[test]
    fn directional_navigation_moves_zoom_and_keyboard_focus() {
        in_own_process("zoomed_navigation");
    }

    #[gpui::test]
    fn zoomed_navigation(cx: &mut gpui::TestAppContext) {
        use crate::model::pane;
        use serde_json::json;
        if !running_alone("zoomed_navigation") { return; }
        let (view, cx) = open_window(cx, "unused", "", json!({
            "id": "context", "type": "block", "content": { "tab": "active" }
        }));
        let mut tab = super::Tab::new("tab", "", "a", "term-a");
        tab.root.split("a", super::Axis::Row, pane("b", "term-b"), "row".into());
        tab.root.split("b", super::Axis::Column, pane("c", "term-c"), "column".into());
        tab.focus("c");
        tab.zoomed = Some("c".into());
        view.update_in(cx, |this, window, cx| {
            this.model.add_space("space", "test", "/", tab);
            this.sync(window, cx);
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        view.update(cx, |this, _| {
            assert!(!this.bounds.borrow().contains_key("a"), "start without cached split bounds");
            assert!(!this.bounds.borrow().contains_key("b"));
        });
        for (direction, expected) in [("up", "b"), ("down", "c"), ("left", "a"), ("right", "c"), ("right", "c")] {
            view.update_in(cx, |this, window, cx| this.run("pane.go", json!({"direction": direction}), window, cx));
            cx.update(|window, cx| window.draw(cx).clear(cx));
            view.update_in(cx, |this, window, _| {
                let tab = this.model.active_tab().unwrap();
                assert_eq!(tab.zoomed.as_deref(), Some(expected), "{direction}");
                assert_eq!(tab.focused.as_deref(), Some(expected));
                assert_eq!(tab.shown().id, expected);
                assert!(this.terms[expected].focus.is_focused(window));
            });
        }
        let (left, right) = if cfg!(target_os = "macos") { ("cmd-alt-left", "cmd-alt-right") } else { ("alt-h", "alt-l") };
        cx.simulate_keystrokes(left);
        cx.update(|window, cx| window.draw(cx).clear(cx));
        view.update_in(cx, |this, window, cx| {
            assert_eq!(this.model.active_tab().unwrap().zoomed.as_deref(), Some("a"));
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
        let layout = json!({ "id": "root", "type": "row", "toast": "system-toast", "children": [] });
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
        assert!(seen.as_array().unwrap().contains(&json!("Build finished: All green")), "the mod got the notification's props: {seen}");

        view.update(cx, |this, _| this.chrome.toast = Some("no-such-mod".into()));
        let (id, name) = notify(cx);
        assert_eq!(name, "toast");
        assert!(shown(&id, cx), "an unknown mod falls back to the shipped toast, which stays");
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
        let layout = json!({ "id": "root", "type": "row", "toast": "layer-fixture", "children": [] });
        let (view, cx) = open_window(cx, "layer-fixture", fixture, layout);
        let position = cx.update(|window, _| {
            let viewport = window.viewport_size();
            gpui::point(viewport.width - gpui::px(100.0), viewport.height - gpui::px(64.0))
        });

        let dialog = json!({ "kind": "dialog", "mod": "layer-fixture", "width": 150, "height": 100 });
        for (order, expected) in [(["toast", "dialog"], "toast"), (["dialog", "toast"], "dialog")] {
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
                let left: Vec<_> = this.overlays.iter().filter(|o| order.contains(&o.id.as_str())).map(|o| o.id.as_str()).collect();
                assert_eq!(left, [expected], "the click goes to the later overlay");
                this.close_overlay(expected, window, cx);
            });
        }

        view.update_in(cx, |this, window, cx| {
            this.open_overlay("dialog".into(), dialog, window, cx);
            let note = json!({ "kind": "toast", "height": 94, "notification": { "title": "Saved" } });
            for index in 0..16 {
                this.open_overlay(format!("toast-{index}"), note.clone(), window, cx);
            }
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.simulate_event(gpui::ScrollEvent {
            position,
            delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.0), gpui::px(-120.0))),
            ..Default::default()
        });
        let scroll_y = view.update(cx, |this, _| this.toast_scroll.offset().y);
        assert_eq!(scroll_y, gpui::px(-120.0), "the visible card scrolls the stack over the dialog");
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
        let (view, cx) = open_window(cx, "viewer", r#"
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
        "#, json!({ "id": "mod", "type": "block", "content": { "mod": "viewer" } }));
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
                crate::mods::handle_link("viewer", &folder, &json!({ "key": key, "delay": delay }), window, cx)
            });
            let completed = completed.clone();
            cx.spawn(move |_| async move {
                assert_eq!(call.await.unwrap(), "handled");
                completed.borrow_mut().push(key);
            }).detach();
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
        let store: serde_json::Value = serde_json::from_slice(&std::fs::read(home.join("data/viewer/store.json")).unwrap()).unwrap();
        assert_eq!(store, json!({ "view": "fast slow", "fast": "fast", "slow": "slow" }));

        view.update_in(cx, |this, window, cx| {
            let click = crate::links::Click { handlers: vec![("viewer".into(), json!("hang"))], native: None };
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
        std::fs::write(folder.join("mod.json"), r#"{"place":"none","link_handlers":[{"kind":"file","pattern":"\\.png$"}]}"#).unwrap();
        let mut external = layout;
        external["gap"] = json!(8);
        std::fs::write(&path, external.to_string()).unwrap();

        view.update_in(cx, |this, window, cx| {
            this.sync_folders(window, cx);
            assert!(this.chrome.link_handlers.is_empty());
            assert!(!this.seen.contains("links:example"));
        });
        assert_eq!(std::fs::read_to_string(&path).unwrap(), external.to_string());
        let seen = home.join("seen.json");
        assert!(!std::fs::read_to_string(&seen).unwrap_or_default().contains("links:example"));

        // The same loaded layout would save now, but an ordinary sync must not retry.
        let original = json!({ "id": "root", "type": "row", "children": [] });
        std::fs::write(&path, original.to_string()).unwrap();
        view.update_in(cx, |this, window, cx| this.sync(window, cx));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original.to_string());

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
        let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["link_handlers"], json!(["new-link"]));

        std::fs::write(&path, external.to_string()).unwrap();
        view.update_in(cx, |this, window, cx| this.check_layout_file(window, cx));
        let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["gap"], 8);
        assert_eq!(saved["link_handlers"], json!(["example"]));
        assert!(std::fs::read_to_string(&seen).unwrap().contains("links:example"));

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
        let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["link_handlers"], json!(["example", "other"]));
        std::fs::write(&path, external.to_string()).unwrap();
        view.update_in(cx, |this, window, cx| this.check_layout_file(window, cx));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), external.to_string());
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
        std::fs::write(folder.join("link.js"), r#"export function handleLink() { return "handled"; }"#).unwrap();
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
        let saved: super::Node = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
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
        view.update_in(cx, |this, window, cx| this.run("mod.open", json!({ "name": name }), window, cx));
        cx.run_until_parked();
        std::fs::write(crate::mods::app_dir().join("layouts/my.copy.json"), layout.to_string()).unwrap();
        view.update_in(cx, |this, window, cx| {
            this.load_layout("my.copy");
            this.sync(window, cx);
        });
        cx.run_until_parked();
        view.update(cx, |this, _| {
            assert_eq!(this.layout_name, "my.copy");
            let mounted: Vec<&str> = this.copies.iter().filter(|(_, c)| c.inst.name == name && c.root.is_some()).map(|(slot, _)| slot.as_str()).collect();
            assert_eq!(mounted.len(), 3, "block, float and popup: {mounted:?}");
        });
        for (section, kind, value) in [("mod:zz-probe.off", "mod", name), ("layout:my.copy", "layout", "my.copy")] {
            let bindings = cx.read(|app| crate::keys::parse(&json!({ (section): { "f6": "app.help" }, "global": { "f7": "app.help" } }).to_string(), app)).unwrap();
            assert_eq!(bindings.len(), 2);
            let predicate = gpui::KeyBindingContextPredicate::Equal(kind.into(), value.into());
            assert!(bindings.iter().any(|binding| binding.predicate().as_deref() == Some(&predicate)));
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
        let restored: super::Node = serde_json::from_value(serde_json::to_value(&root).unwrap()).unwrap();
        assert_eq!(restored.toast.as_deref(), Some("system-toast"));
    }

    #[test]
    fn terminal_menu_preserves_clicked_target_and_uses_mod_dimensions() {
        use serde_json::json;
        let target = json!({ "pane": "p2", "terminal": "t8" });
        let stock = super::terminal_menu_spec("menu", &json!({}), "pane", target.clone());
        assert_eq!(stock["width"], 220.0);
        assert_eq!(stock["height"], 260.0);
        let custom = super::terminal_menu_spec("personal-menu", &json!({"kind": "dialog", "width": 310, "height": 120}), "pane", target.clone());
        assert_eq!(custom["mod"], "personal-menu");
        assert_eq!(custom["kind"], "popup");
        assert_eq!(custom["width"], 310.0);
        assert_eq!(custom["height"], 120.0);
        assert_eq!(custom["props"], json!({"tab": "pane", "target": target}));
        let partial = super::terminal_menu_spec("personal-menu", &json!({"width": 0.4}), "pane", json!({}));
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
        })).unwrap();
        assert_eq!(super::terminal_block(&chrome, Some("left")).and_then(|n| n.terminal()), Some("t1"));
        assert_eq!(super::terminal_block(&chrome, Some("right")).and_then(|n| n.terminal()), Some("other/t2"));
        for id in [None, Some("hidden"), Some("tabs"), Some("source-pane"), Some("overlay:term")] {
            assert!(super::terminal_block(&chrome, id).is_none());
        }
    }

    #[test]
    fn pane_swap_refuses_a_direction_that_is_not_a_string() {
        use serde_json::json;
        for direction in [json!(false), json!(1), json!(["left"]), json!({"to": "left"})] {
            for args in [json!({"direction": direction}), json!({"direction": direction, "target": "p2"})] {
                assert_eq!(super::swap_by(&args), Err("pane.swap direction must be a string (or null to omit it)".into()), "{args}");
            }
        }
        assert_eq!(super::swap_by(&json!({"direction": null, "target": "p2"})), Ok(super::SwapBy::Target("p2")));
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
        let order = |tab: &str| m.tab(tab).unwrap().root.panes().iter().map(|n| n.id.clone()).collect();
        (order("c1"), order("c2"), m.focused_pane())
    }

    #[test]
    fn an_explicit_pane_swaps_with_its_neighbor_in_the_shown_tab() {
        let mut m = swap_model();
        assert_eq!(super::swap_with_neighbor(&mut m, "x2", true, Some("x1".into())), Ok(()));
        assert_eq!(swap_state(&m), (vec!["x2".into(), "x1".into()], vec!["x3".into()], Some("x1".into())));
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
            ("x3".to_owned(), "pane.swap direction needs a pane in the shown tab, not \"x3\"".to_owned()),
        ];
        for (pane, error) in cases {
            assert_eq!(super::swap_with_neighbor(&mut m, &pane, true, Some("x1".into())), Err(error), "{pane}");
            assert_eq!(swap_state(&m), before, "{pane}");
        }
    }

    #[test]
    fn pane_swap_takes_exactly_one_of_direction_or_target() {
        use super::SwapBy;
        use serde_json::json;
        for dir in ["left", "right", "up", "down"] {
            assert_eq!(super::swap_by(&json!({"direction": dir})), Ok(SwapBy::Direction(dir)));
        }
        assert_eq!(super::swap_by(&json!({"target": "p2", "pane": "p1"})), Ok(SwapBy::Target("p2")));
        assert_eq!(super::swap_by(&json!({"direction": "left", "target": "p2"})), Err("pane.swap takes direction or target, not both".into()));
        for neither in [json!({}), json!(null), json!({"pane": "p1"}), json!({"direction": null, "target": null})] {
            assert_eq!(super::swap_by(&neither), Err("pane.swap needs direction or target".into()), "{neither}");
        }
        assert_eq!(super::swap_by(&json!({"direction": "sideways"})), Err("pane.swap direction is left, right, up or down, not \"sideways\"".into()));
    }

    #[test]
    fn composition_commands_never_default_to_a_source_pane() {
        use serde_json::json;
        for name in ["pane.split", "pane.close", "pane.zoom", "pane.go", "pane.swap", "terminal.show"] {
            assert!(super::needs_model_pane(name, &json!({})), "{name}");
            assert!(super::needs_model_pane(name, &json!({"pane": null})), "{name}");
        }
        for name in ["pane.split", "pane.close", "pane.zoom", "pane.swap", "terminal.show"] {
            assert!(!super::needs_model_pane(name, &json!({"pane": "explicit-pane"})), "{name}");
        }
        assert!(super::needs_model_pane("pane.go", &json!({"pane": "explicit-pane"})));
        for name in ["terminal.open", "terminal.keep"] {
            for place in ["right", "down"] {
                assert!(super::needs_model_pane(name, &json!({"place": place})), "{name} {place}");
            }
            assert!(!super::needs_model_pane(name, &json!({})), "{name}");
            assert!(!super::needs_model_pane(name, &json!({"place": "tab"})), "{name}");
        }
        for name in ["pane.focus", "terminal.copy", "terminal.paste", "terminal.paste_image", "terminal.right_click"] {
            assert!(!super::needs_model_pane(name, &json!({})), "{name}");
        }
    }

    #[test]
    fn a_folder_is_asked_again_only_when_its_answer_could_have_changed() {
        use super::{FOLDER_FALLBACK, FolderCheck, recheck};
        use std::time::{Duration, Instant};
        let checked = |busy, repo, ago: Duration| FolderCheck { at: Instant::now() - ago, cwd: "/src".into(), busy, repo };
        let (now, later) = (Duration::ZERO, FOLDER_FALLBACK + Duration::from_secs(1));
        assert!(recheck(None, "/src", false, false), "never asked");
        assert!(!recheck(Some(&checked(false, true, now)), "/src", false, true), "nothing happened");
        assert!(recheck(Some(&checked(false, true, now)), "/elsewhere", false, false), "it moved");
        assert!(recheck(Some(&checked(true, true, now)), "/src", false, false), "a command or turn ended");
        assert!(!recheck(Some(&checked(false, true, now)), "/src", true, true), "one started");
        assert!(recheck(Some(&checked(false, true, later)), "/src", false, true), "a repo, a minute on, in front");
        assert!(!recheck(Some(&checked(false, true, later)), "/src", false, false), "not while the window is behind");
        assert!(!recheck(Some(&checked(false, false, later)), "/src", false, true), "not a repo: never on a timer");
    }

    #[test]
    fn busy_is_an_agent_working_or_a_program_in_front_of_the_shell() {
        let rec = |status: &str, shell: bool, agent: bool| {
            serde_json::json!({ "status": status, "program": { "shell": shell, "agent": agent } })
        };
        assert!(super::busy(&rec("working", false, true)), "an agent's turn");
        assert!(!super::busy(&rec("done", false, true)), "an agent started from a shell, its turn over");
        assert!(super::busy(&rec("", false, false)), "vim in front of the shell");
        assert!(!super::busy(&rec("", true, false)), "the shell's prompt");
    }

    #[test]
    fn shipped_layouts_parse_and_show_what_they_promise() {
        let main = super::default_layout("main");
        assert!(main.find("main").is_some() && main.find("sidebar").is_some());
        assert!(main.walk().iter().any(|n| matches!(n.content(), Some(super::Content::Context { .. }))));
        let terminals = super::default_layout("terminals");
        assert!(terminals.find("tabs").is_some());
        assert!(matches!(terminals.find("main").and_then(|n| n.content()), Some(super::Content::Context { .. })));
    }

    #[test]
    fn automatic_adoption_matches_across_screens_and_machine_names() {
        use crate::{mirror::Document, model::Model};
        for tab in [None, Some("tab")] {
            let mut local = Model::default();
            let mut remote = Model::default();
            let local_results = ["t1", "t2"].map(|addr| (addr.into(), "space".into(), tab.map(str::to_owned)));
            let remote_results = ["server/t2", "server/t1"].map(|addr| (addr.into(), "server/space".into(), tab.map(|_| "server/tab".into())));
            super::adopt_layouts(&mut local, local_results.into(), |_| "/work".into());
            super::adopt_layouts(&mut remote, remote_results.into(), |_| "/work".into());
            let expected = Document::capture(&local, None);
            assert_eq!(expected, Document::capture(&remote, Some("server")));
            super::adopt_layout(&mut local, "t2", "space", tab, || "/work".into());
            assert_eq!(expected, Document::capture(&local, None));
        }
    }

    #[test]
    fn adoption_preserves_private_tab_choices_and_shared_container_ids() {
        use crate::{layout::{Axis, Node}, mirror::Document, model::{self, Model, Tab}};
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
        assert_eq!(Document::capture(&models[0], None), Document::capture(&models[1], None));
        let tab = models[0].tab("tab").unwrap();
        assert_eq!(tab.focused.as_deref(), Some("p1"));
        assert_eq!(tab.zoomed.as_deref(), Some("p1"));
        assert_eq!(tab.before, ["previous"]);
    }

    #[test]
    fn readoption_does_not_reuse_a_surviving_container_id() {
        use crate::{layout::{Axis, Node}, model::{self, Model, Tab}};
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
        assert!(model.tab("other").unwrap().root.find(&format!("{container}:1")).is_some());
        let expected = crate::mirror::Document::capture(&model, None);
        super::adopt_layout(&mut model, "t2", "space", Some("other"), || "/work".into());
        assert_eq!(expected, crate::mirror::Document::capture(&model, None));
    }

    #[test]
    fn automatic_tabs_append_regardless_of_the_selected_tab() {
        use crate::{mirror::Document, model::{Model, Tab}};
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
                let tabs = space.tabs.iter().map(|tab| tab.id.as_str()).collect::<Vec<_>>();
                assert_eq!(tabs, ["one", "two", "three", label.unwrap_or("adopt:tb:t4")]);
                assert_eq!(space.tabs[3].root.terminals()[0].terminal(), Some("t4"));
            }

            assert_eq!(first.space("space").unwrap().active.as_deref(), Some("one"));
            assert_eq!(last.space("space").unwrap().active.as_deref(), Some("three"));
            assert_eq!(Document::capture(&first, None), Document::capture(&last, None));
        }
    }

    #[test]
    fn a_finished_terminal_is_not_put_back_in_its_tab() {
        let record = |state: &str| serde_json::json!({ "state": state, "labels": { "herdr.space": "sp1", "herdr.tab": "tb1" } });
        assert!(super::adoptable(&record("live"), "sp1", Some("tb1"), None));
        assert!(!super::adoptable(&record("finished"), "sp1", Some("tb1"), None));
        assert!(!super::adoptable(&record("live"), "sp2", Some("tb1"), None));
        assert!(!super::adoptable(&record("live"), "sp1", Some("tb2"), None));
    }



    /// A popup opened near the right edge must snap back inside the window
    /// with the 8 px margin: its body may not paint past the window border
    /// (the reported right-edge menu clip).
    #[gpui::test]
    fn popup_at_right_edge_snaps_inside(cx: &mut TestAppContext) {
        struct PopupView { at: gpui::Point<gpui::Pixels> }
        impl Render for PopupView {
            fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
                div().size_full().child(super::position_popup(
                    self.at,
                    div().id("popup-body").debug_selector(|| "POPUP".into()).w(px(220.)).h(px(140.)).bg(gpui::rgb(0x00ff00)),
                ))
            }
        }
        let window = cx.open_window(size(px(800.), px(600.)), |_, _| PopupView {
            at: point(px(770.), px(100.)),   // 220 wide: 770 + 220 = 990, well past the 800 px edge
        });
        cx.run_until_parked();
        let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
        let bounds = visual.debug_bounds("POPUP").expect("the popup body never laid out");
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
