//! Mods: folders of JavaScript under ~/.config/herdr-app/mods that agents write and
//! Herdr runs live (gpui-shell), plus the `herdr` module they import.

use crate::{layout::Node, links};
use gpui::App;
use herdr_shell::{Capabilities, ExecuteGrant, HostError, HostModule, HostObject, HostValue, NetworkGrant};
use serde::Deserialize;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::rc::{Rc, Weak};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime};

include!(concat!(env!("OUT_DIR"), "/default_mods.rs"));
include!(concat!(env!("OUT_DIR"), "/frame_mods.rs"));

#[cfg(test)]
mod render_tests;
#[cfg(test)]
mod lifecycle_tests;

/// The frame's own mods (welcome, ...): the app's, not the person's. Written
/// from the binary on every start, so no edit or broken mod can break them.
/// Loaded as `frame-<name>`.
pub fn frame_dir() -> PathBuf {
    app_dir().join("frame")
}

fn os_home() -> PathBuf {
    // HOME, or the profile folder on Windows.
    std::env::home_dir().unwrap_or_else(|| "/".into())
}

pub fn home() -> PathBuf {
    crate::wsl::home().unwrap_or_else(os_home)
}

thread_local! {
    static CHECKING: Cell<bool> = const { Cell::new(false) };
}

/// True while `herdr-app check` loads a mod: `init()` runs there with live
/// exec and write capabilities, so mods can see it (`herdr.checking()`) and
/// those side effects warn.
fn checking() -> bool {
    CHECKING.with(|c| c.get())
}

/// The fonts on this machine (`fonts()`): read when the window opens and
/// again when the home brings new ones.
static FONTS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

pub fn note_fonts(cx: &gpui::App) {
    // Names starting with "." are the system's private UI fonts (macOS).
    let mut names: Vec<String> = cx.text_system().all_font_names().into_iter().filter(|n| !n.starts_with('.')).collect();
    names.sort_by_key(|n| n.to_lowercase());
    names.dedup();
    *FONTS.lock().unwrap() = names;
}

/// The app's home: `$HERDR_APP_HOME` (tests, experiments), else
/// `$XDG_CONFIG_HOME/herdr-app`, else `~/.config/herdr-app`, on every OS.
pub fn app_dir() -> PathBuf {
    let env = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    env("HERDR_APP_HOME").unwrap_or_else(|| env("XDG_CONFIG_HOME").unwrap_or_else(|| os_home().join(".config")).join("herdr-app"))
}

pub fn mods_dir() -> PathBuf {
    app_dir().join("mods")
}

const AGENTS_MD: &str = include_str!("../defaults/AGENTS.md");

/// Writes the agent guide and API types, and installs or updates the default
/// mods. Shipped mods are replaced whole; edits are first moved to a clone.
pub fn write_workspace() -> std::io::Result<()> {
    let dir = app_dir();
    for (legacy, destination, keys) in [
        (
            "spaces",
            Instance { name: "sheet-side".into(), props: json!({"part": "spaces"}) },
            &[("machines.reconnecting", "machines.reconnecting"), ("machines.folded", "machines.folded")][..],
        ),
        (
            "tabs",
            Instance { name: "sheet-tabs".into(), props: Value::Null },
            &[("panels", "panels")][..],
        ),
        (
            "agents",
            Instance { name: "sheet-side".into(), props: json!({"part": "agents"}) },
            &[("pins", "agents.pendingPins"), ("changed", "agents.changed")][..],
        ),
    ] {
        if let Err(error) = import_shipped_store(&dir, legacy, &destination, keys) {
            tracing::warn!("cannot import the old {legacy} store: {error}");
        }
    }
    std::fs::create_dir_all(mods_dir())?;
    write_if_changed(&dir.join("AGENTS.md"), AGENTS_MD)?;
    // Agents read AGENTS.md now; the pointer file we used to write goes (only ours).
    if std::fs::read_to_string(dir.join("CLAUDE.md")).is_ok_and(|s| s == "@AGENTS.md\n") {
        let _ = std::fs::remove_file(dir.join("CLAUDE.md"));
    }
    write_if_changed(&dir.join("herdr.d.ts"), DECLARATIONS)?;
    let types = herdr_shell::type_declarations(&herdr_shell::FrozenComponentRegistry::default());
    write_if_changed(&dir.join("gpui-kit.d.ts"), &types)?;
    let _ = std::fs::remove_dir_all(frame_dir());
    for (path, bytes) in FRAME_MODS {
        let file = frame_dir().join(path);
        std::fs::create_dir_all(file.parent().unwrap())?;
        std::fs::write(&file, bytes)?;
    }
    sync_defaults(&mods_dir(), &dir.join("installed.json"), DEFAULT_MODS)
}

// Seed a shipped replacement before any view can open its store. A store the
// replacement has already written stays authoritative across downgrades.
fn import_shipped_store(
    home: &Path,
    legacy: &str,
    destination: &Instance,
    keys: &[(&str, &str)],
) -> std::io::Result<()> {
    let path = mod_store_path(home, destination);
    if path.try_exists()? {
        return Ok(());
    }
    let source = home.join("data").join(legacy).join("store.json");
    use std::io::Read as _;
    // Match herdr-shell's storage limits so the new store can be opened.
    const MAX_STORE_BYTES: u64 = 8 * 1024 * 1024;
    const MAX_VALUE_BYTES: usize = 1024 * 1024;

    let file = match std::fs::File::open(source) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    let too_large = || std::io::Error::other("store exceeds the 8 MiB limit");
    if file.metadata()?.len() > MAX_STORE_BYTES {
        return Err(too_large());
    }
    let mut bytes = Vec::new();
    file.take(MAX_STORE_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_STORE_BYTES {
        return Err(too_large());
    }
    let mut old: serde_json::Map<String, Value> = serde_json::from_slice(&bytes)?;
    let values: serde_json::Map<String, Value> = keys.iter().filter_map(|&(from, to)| {
        old.remove(from).filter(Value::is_string).map(|value| (to.into(), value))
    }).collect();
    for (key, value) in &values {
        if serde_json::to_vec(value)?.len() > MAX_VALUE_BYTES {
            return Err(std::io::Error::other(format!("store value {key} exceeds the 1 MiB limit")));
        }
    }
    let bytes = serde_json::to_vec_pretty(&values)?;
    if bytes.len() as u64 > MAX_STORE_BYTES {
        return Err(too_large());
    }
    std::fs::create_dir_all(path.parent().unwrap())?;
    crate::persist::write_atomic(&path, bytes)
}

static SYNC_NOTES: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

pub fn take_sync_notes() -> Vec<String> {
    std::mem::take(&mut *SYNC_NOTES.lock().unwrap())
}

fn edited_note(clone: &str) {
    SYNC_NOTES.lock().unwrap().push(clone.to_owned());
}

pub(crate) fn available_name(parent: &Path, base: &str, suffix: &str, reserved: impl Fn(&str) -> bool) -> String {
    (1..).map(|i| if i == 1 { base.to_owned() } else { format!("{base}-{i}") })
        .find(|name| !reserved(name) && std::fs::symlink_metadata(parent.join(format!("{name}{suffix}"))).is_err()).unwrap()
}

fn sync_defaults(mods: &Path, installed_path: &Path, shipped_mods: &[(&str, &[u8])]) -> std::io::Result<()> {
    let text = std::fs::read_to_string(installed_path).unwrap_or_default();
    let mut installed: Installed = serde_json::from_str(&text).unwrap_or_default();
    let names: std::collections::BTreeSet<&str> = shipped_mods.iter().filter_map(|(p, _)| p.split('/').next()).collect();
    let dropped: Vec<String> = installed.keys().filter(|n| !n.starts_with("layout:") && !names.contains(n.as_str())).cloned().collect();
    for name in dropped {
        let target = mods.join(&name);
        if installed.get(&name).is_some_and(|was| target.exists() && as_shipped(&target, was)) {
            std::fs::remove_dir_all(&target)?;
        }
        installed.remove(&name);
    }
    for name in names {
        let target = mods.join(name);
        let shipped: Files = shipped_mods.iter()
            .filter_map(|(p, bytes)| Some((p.strip_prefix(&format!("{name}/"))?.to_owned(), fingerprint(bytes))))
            .collect();
        if installed.get(name) == Some(&shipped) && target.exists() && as_shipped(&target, &shipped) {
            continue;
        }
        if target.exists() {
            if !as_shipped(&target, installed.get(name).unwrap_or(&shipped)) {
                let clone = available_name(mods, &format!("{name}-edited"), "", |_| false);
                std::fs::rename(&target, mods.join(&clone))?;
                edited_note(&clone);
            } else {
                std::fs::remove_dir_all(&target)?;
            }
        }
        for (path, bytes) in shipped_mods.iter().filter(|(p, _)| p.starts_with(&format!("{name}/"))) {
            let file = mods.join(path);
            std::fs::create_dir_all(file.parent().unwrap())?;
            std::fs::write(&file, bytes)?;
        }
        installed.insert(name.to_owned(), shipped);
    }
    write_if_changed(installed_path, serde_json::to_string_pretty(&installed).unwrap() + "\n")
}

pub fn sync_layouts(home: &Path, layouts: &[(&str, &str)]) -> std::io::Result<()> {
    let record = home.join("installed.json");
    let mut installed: Installed = serde_json::from_str(&std::fs::read_to_string(&record).unwrap_or_default()).unwrap_or_default();
    let dir = home.join("layouts");
    std::fs::create_dir_all(&dir)?;
    if dir.join(".base").exists() {
        std::fs::remove_dir_all(dir.join(".base"))?;
    }
    let dropped: Vec<String> = installed.keys().filter(|k| k.strip_prefix("layout:").is_some_and(|n| !layouts.iter().any(|(name, _)| *name == n))).cloned().collect();
    for key in dropped {
        let path = dir.join(format!("{}.json", &key["layout:".len()..]));
        if std::fs::read_to_string(&path).is_ok_and(|text| layout_fingerprint(&text).matches(&installed[&key])) {
            std::fs::remove_file(path)?;
            let _ = std::fs::remove_file(dir.join(".state").join(format!("{}.json", &key["layout:".len()..])));
        }
        installed.remove(&key);
    }
    for (name, text) in layouts {
        let key = format!("layout:{name}");
        let hash = layout_fingerprint(text);
        let path = dir.join(format!("{name}.json"));
        if path.exists() {
            let current = layout_fingerprint(&std::fs::read_to_string(&path)?);
            if current != hash {
                match installed.get(&key).filter(|entry| entry.contains_key("json")) {
                    None => {
                        // Without an installed fingerprint there is no way to tell
                        // if the layout was edited. Keep it aside quietly.
                        std::fs::rename(&path, dir.join(format!("{name}.json.before-{}", env!("CARGO_PKG_VERSION"))))?;
                    }
                    Some(was) if !current.matches(was) => {
                        let reserved = crate::settings::saved_layout_names(home);
                        let clone = available_name(&dir, &format!("{name}-edited"), ".json", |name| {
                            reserved.as_ref().is_some_and(|names| names.contains(name))
                        });
                        copy_layout_state(home, name, &clone)?;
                        std::fs::rename(&path, dir.join(format!("{clone}.json")))?;
                        if let Err(error) = crate::settings::copy_layout_options(home, name, &clone) {
                            tracing::warn!("cannot copy layout options from {name} to {clone}: {}", error.error);
                        }
                        edited_note(&clone);
                    }
                    Some(_) => {}
                }
            }
        }
        std::fs::write(&path, text)?;
        installed.insert(key, [("json".into(), hash.sorted), ("json_ordered".into(), hash.ordered)].into());
    }
    write_if_changed(&record, serde_json::to_string_pretty(&installed).unwrap() + "\n")
}

#[derive(PartialEq, Eq)]
struct LayoutFingerprint {
    sorted: String,
    ordered: String,
}

impl LayoutFingerprint {
    fn matches(&self, installed: &Files) -> bool {
        // 0.1.18 used the sorted hash and preview builds used the ordered
        // hash. Once both are recorded, reordering options counts as an edit.
        if let Some(ordered) = installed.get("json_ordered") {
            ordered == &self.ordered
        } else {
            installed.get("json").is_some_and(|hash| hash == &self.sorted || hash == &self.ordered)
        }
    }
}

fn layout_fingerprint(text: &str) -> LayoutFingerprint {
    let Ok(mut value) = serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')) else {
        let sorted = fingerprint(text.as_bytes());
        return LayoutFingerprint { ordered: sorted.clone(), sorted };
    };
    crate::layout_sync::normalize(&mut value);
    let options = value.get("options").and_then(Value::as_object).cloned();
    value.sort_all_objects();
    let sorted = fingerprint(value.to_string().as_bytes());
    let ordered = if let Some(options) = options {
        value["options"] = Value::Object(options.into_iter().map(|(key, mut option)| {
            option.sort_all_objects();
            (key, option)
        }).collect());
        fingerprint(value.to_string().as_bytes())
    } else {
        sorted.clone()
    };
    LayoutFingerprint { sorted, ordered }
}

pub fn copy_layout_state(home: &Path, name: &str, to: &str) -> std::io::Result<()> {
    let dir = home.join("layouts/.state");
    match std::fs::copy(dir.join(format!("{name}.json")), dir.join(format!("{to}.json"))) {
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && !dir.join(format!("{name}.json")).exists() => {
            match std::fs::remove_file(dir.join(format!("{to}.json"))) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(e),
            }
        }
        Err(e) => Err(e),
    }
}

pub fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

pub fn clone_mod(name: &str, to: &str) -> std::io::Result<()> {
    clone_mod_at(&mods_dir(), name, to)
}

pub fn rewrite_mod(text: &str, from: &str, to: &str, assets: &str) -> String {
    let mut text = text.replace(&format!("mods/{from}/"), &format!("mods/{assets}/"))
        .replace(&format!("\"mods/{from}\""), &format!("\"mods/{assets}\""))
        .replace(&format!("'mods/{from}'"), &format!("'mods/{assets}'"));
    for key in ["mod", "\"mod\"", "'mod'"] {
        for space in ["", " "] {
            for quote in ["\"", "'"] {
                text = text.replace(&format!("{key}:{space}{quote}{from}{quote}"), &format!("{key}:{space}{quote}{to}{quote}"));
            }
        }
    }
    text
}

fn clone_mod_at(mods: &Path, name: &str, to: &str) -> std::io::Result<()> {
    if !valid_name(name) || !valid_name(to) {
        return Err(std::io::Error::other("names use letters, digits, - or _"));
    }
    let source = mods.join(name);
    let target = mods.join(to);
    if !source.is_dir() {
        return Err(std::io::Error::other("no such mod"));
    }
    std::fs::create_dir(&target)?;
    fn copy(source: &Path, target: &Path, from: &str, to: &str) -> std::io::Result<()> {
        for entry in std::fs::read_dir(source)? {
            let entry = entry?;
            let dest = target.join(entry.file_name());
            if entry.file_type()?.is_dir() {
                std::fs::create_dir(&dest)?;
                copy(&entry.path(), &dest, from, to)?;
            } else {
                let bytes = std::fs::read(entry.path())?;
                std::fs::copy(entry.path(), &dest)?;
                if let Ok(text) = std::str::from_utf8(&bytes) {
                    std::fs::write(dest, rewrite_mod(text, from, to, to))?;
                }
            }
        }
        Ok(())
    }
    let result = (|| {
        copy(&source, &target, name, to)?;
        let path = target.join("mod.json");
        let mut meta: Value = if path.exists() { serde_json::from_str(&std::fs::read_to_string(&path)?)? } else { json!({}) };
        let Some(object) = meta.as_object_mut() else {
            return Err(std::io::Error::other("mod.json must be an object"));
        };
        object.insert("cloned_from".into(), json!({ "name": name, "version": env!("CARGO_PKG_VERSION") }));
        std::fs::write(path, serde_json::to_string_pretty(&meta)?)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_dir_all(target);
    }
    result
}

/// Mods in use by kind, for telemetry: the shipped ones as shipped (by
/// name), how many shipped ones were edited, how many are the person's own
/// (never their names).
pub fn kinds(names: &std::collections::BTreeSet<String>) -> (Vec<String>, usize, usize) {
    let text = std::fs::read_to_string(app_dir().join("installed.json")).unwrap_or_default();
    let installed: Installed = serde_json::from_str(&text).unwrap_or_default();
    let shipped = |n: &str| DEFAULT_MODS.iter().any(|(p, _)| p.split('/').next() == Some(n));
    let (mut builtin, mut edited, mut custom) = (Vec::new(), 0, 0);
    for name in names {
        if !shipped(name) {
            custom += 1;
        } else if installed.get(name).is_some_and(|files| as_shipped(&mods_dir().join(name), files)) {
            builtin.push(name.clone());
        } else {
            edited += 1;
        }
    }
    (builtin, edited, custom)
}

/// Exactly as installed: every file unchanged and none added.
fn as_shipped(dir: &Path, files: &Files) -> bool {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            if e.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            let path = e.path();
            if path.is_dir() {
                walk(root, &path, out);
            } else if let Ok(rel) = path.strip_prefix(root) {
                out.push(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    let mut found = Vec::new();
    walk(dir, dir, &mut found);
    // gpui-shell writes these editor helpers when it loads a mod.
    found.retain(|f| !matches!(f.as_str(), "gpui-kit.d.ts" | "jsconfig.json") || files.contains_key(f));
    found.len() == files.len() && found.iter().all(|f| files.contains_key(f)) && untouched(dir, files)
}

/// File path (inside the mod) to content fingerprint.
type Files = std::collections::BTreeMap<String, String>;
/// Default mods Herdr installed, with the files as installed.
type Installed = std::collections::BTreeMap<String, Files>;

/// FNV-1a: stable across builds, unlike std's hasher.
fn fingerprint(bytes: &[u8]) -> String {
    let h = bytes.iter().fold(0xcbf29ce484222325u64, |h, b| (h ^ *b as u64).wrapping_mul(0x100000001b3));
    format!("{h:016x}")
}

/// Whether every file Herdr installed is still there as installed.
fn untouched(dir: &Path, files: &Files) -> bool {
    files.iter().all(|(path, want)| std::fs::read(dir.join(path)).is_ok_and(|b| fingerprint(&b) == *want))
}

fn write_if_changed(path: &Path, content: impl AsRef<[u8]>) -> std::io::Result<()> {
    let content = content.as_ref();
    if std::fs::read(path).ok().as_deref() != Some(content) {
        std::fs::write(path, content)?;
    }
    Ok(())
}

/// Where a mod would like to go the first time it appears (mod.json).
#[derive(Deserialize, Default, Clone)]
pub struct Hint {
    #[serde(default)]
    pub place: Option<String>,
    #[serde(default)]
    pub size: Option<f32>,
    /// `pane.go` can give it the keyboard.
    #[serde(default)]
    pub focusable: bool,
}

fn parse_link_rules(source: &std::io::Result<String>, link_manifest: bool) -> Result<Vec<links::Rule>, String> {
    let manifest: Value = match source {
        Ok(source) => match serde_json::from_str(source) {
            Ok(manifest) => manifest,
            Err(e) if link_manifest => return Err(format!("mod.json: {e}")),
            Err(_) => return Ok(Vec::new()),
        },
        Err(e) if link_manifest && e.kind() != std::io::ErrorKind::NotFound => return Err(format!("mod.json: {e}")),
        Err(_) => return Ok(Vec::new()),
    };
    if link_manifest && !manifest.is_object() {
        return Err("mod.json: expected a top-level object".into());
    }
    match manifest.get("link_handlers") {
        Some(rules) => serde_json::from_value(rules.clone()).map_err(|e| format!("mod.json link_handlers: {e}")),
        None => Ok(Vec::new()),
    }
}

#[derive(Clone)]
pub struct Found {
    pub dir: PathBuf,
    pub hint: Hint,
    pub has_view: bool,
    pub link_rules: Rc<[links::Rule]>,
    pub stamp: SystemTime,
    pub manifest_error: Option<String>,
}

pub fn scan(previous: &BTreeMap<String, Found>) -> BTreeMap<String, Found> {
    let mut found = scan_dir(&mods_dir(), "", previous);
    found.extend(scan_dir(&frame_dir(), "frame-", previous));
    found
}

fn scan_dir(root: &Path, prefix: &str, previous: &BTreeMap<String, Found>) -> BTreeMap<String, Found> {
    let Ok(entries) = std::fs::read_dir(root) else { return BTreeMap::new() };
    entries
        .flatten()
        .filter_map(|e| {
            let id = format!("{prefix}{}", e.file_name().to_str()?);
            if id.starts_with('.') {
                return None;
            }
            let dir = e.path();
            let has_view = dir.join("main.js").is_file();
            let has_link = dir.join("link.js").is_file();
            let manifest_path = dir.join("mod.json");
            if !has_view && !has_link && !manifest_path.is_file() {
                return None;
            }
            let source = std::fs::read_to_string(manifest_path);
            let hint = source.as_ref().ok().and_then(|s| serde_json::from_str(s).ok()).unwrap_or_default();
            let previous_rules = previous.get(&id).filter(|old| old.dir == dir).map(|old| &old.link_rules);
            let link_manifest = (has_link && !has_view) || previous_rules.is_some_and(|rules| !rules.is_empty());
            let (link_rules, manifest_error) = match parse_link_rules(&source, link_manifest) {
                Ok(rules) => {
                    let error = (!rules.is_empty() && !has_link).then(|| "mod.json declares link_handlers but link.js is missing".to_owned());
                    (rules.into(), error)
                }
                Err(error) => (previous_rules.cloned().unwrap_or_default(), Some(error)),
            };
            if !has_view && !has_link && link_rules.is_empty() && manifest_error.is_none() {
                return None;
            }
            let stamp = std::fs::read_dir(&dir)
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|f| f.metadata().ok()?.modified().ok())
                .max()
                .unwrap_or(SystemTime::UNIX_EPOCH);
            Some((id, Found { dir, hint, has_view, link_rules, stamp, manifest_error }))
        })
        .collect()
}

/// What mods ask of the window.
pub enum Request {
    FromProject { owner: String, request: Box<Request> },
    Run { name: String, args: Value },
    OpenOverlay { id: String, spec: Value },
    CloseOverlay { id: String },
    /// The OS window's title; `None` restores the default.
    SetWindowTitle(Option<String>),
    /// The app icon's badge (the Dock on macOS); `None` clears it.
    SetBadge(Option<String>),
    /// A native notification a mod posts (alert.rs); the same tag replaces it.
    SystemNotify(gpui::SystemNotification),
    /// Takes down the notification with this system tag (alert.rs).
    WithdrawSystemNotification(String),
    /// Every copy re-renders.
    Refresh,
    /// Copies whose reads changed re-render (`snapshot_changed`).
    Changed,
    /// From `herdr-app do` / `herdr-app status` (control.rs); answer on `reply`.
    Control { cmd: Value, reply: std::sync::mpsc::Sender<Value> },
}

static REQUESTS: OnceLock<async_channel::Sender<Request>> = OnceLock::new();
static PENDING_REQUESTS: std::sync::Mutex<Vec<Request>> = std::sync::Mutex::new(Vec::new());

thread_local! {
    static FINAL_KILLS: RefCell<Option<(std::sync::Arc<crate::hc::Core>, std::time::Instant)>> = const { RefCell::new(None) };
}

/// The event loop stops before queued commands run at quit. Send final terminal
/// kills to the core now, bounded by the same deadline as the mod's cleanup.
pub fn final_cleanup(core: std::sync::Arc<crate::hc::Core>, deadline: std::time::Instant, body: impl FnOnce()) {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) { FINAL_KILLS.with_borrow_mut(|slot| { slot.take(); }); }
    }
    FINAL_KILLS.with_borrow_mut(|slot| {
        assert!(slot.is_none(), "nested final cleanup");
        *slot = Some((core, deadline));
    });
    let _reset = Reset;
    body();
}

/// Navigation order set by the mod that lists agents, with stale entries removed and new agents appended.
pub fn agent_order(available: Vec<String>) -> Vec<String> {
    AGENT_ORDER.with(|s| {
        let mut order = Vec::new();
        for addr in s.borrow().iter().chain(available.iter()) {
            if available.contains(addr) && !order.contains(addr) {
                order.push(addr.clone());
            }
        }
        order
    })
}

pub fn shared(key: &str) -> Option<Value> {
    with_shared(|s| s.values.get(key).cloned())
}

/// Sets a value every mod can read (persisted in shared.json); the copies that read it re-render.
pub fn set_shared(key: String, value: Value) {
    let read_key = shared_key(&key);
    if with_shared(|s| s.set(key, value)) {
        bump_revision(&read_key);
        request(Request::Changed);
    }
}

fn shared_key(key: &str) -> String {
    format!("shared\u{0}{key}")
}

fn with_shared<R>(f: impl FnOnce(&mut SharedStore) -> R) -> R {
    SHARED.with_borrow_mut(|slot| f(slot.get_or_insert_with(|| SharedStore::load(app_dir().join("shared.json")))))
}

/// Called after mod close handlers, so their last changes reach disk before exit.
pub fn finish_shared() {
    SHARED.with_borrow_mut(|slot| {
        if let Some(store) = slot {
            store.finish();
        }
    });
}

struct SharedStore {
    values: serde_json::Map<String, Value>,
    path: PathBuf,
    writable: bool,
    writer: Option<(std::sync::mpsc::Sender<String>, std::thread::JoinHandle<()>)>,
}

impl SharedStore {
    fn load(path: PathBuf) -> Self {
        let mut writable = true;
        let values = match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice(&bytes) {
                Ok(values) => values,
                Err(error) => {
                    let backup = crate::window::aside(&path, "corrupt");
                    match std::fs::rename(&path, &backup) {
                        Ok(()) => tracing::warn!("{} is invalid ({error}); kept in {}", path.display(), backup.display()),
                        Err(e) => {
                            writable = false;
                            tracing::warn!("{} is invalid ({error}); cannot keep it aside: {e}; shared persistence disabled", path.display());
                        }
                    }
                    serde_json::Map::new()
                }
            },
            Err(error) => {
                if error.kind() != std::io::ErrorKind::NotFound {
                    writable = false;
                    tracing::warn!("cannot read {}: {error}; shared persistence disabled", path.display());
                }
                serde_json::Map::new()
            }
        };
        Self { values, path, writable, writer: None }
    }

    fn set(&mut self, key: String, value: Value) -> bool {
        if self.values.get(&key) == Some(&value) {
            return false;
        }
        self.values.insert(key, value);
        if self.writable {
            let (writer, _) = self.writer.get_or_insert_with(|| shared_writer(self.path.clone()));
            if let Err(error) = writer.send(serde_json::to_string(&self.values).expect("shared values encode as JSON")) {
                tracing::warn!("shared writer stopped: {error}");
            }
        }
        true
    }

    fn finish(&mut self) {
        if let Some((sender, worker)) = self.writer.take() {
            drop(sender);
            if worker.join().is_err() {
                tracing::warn!("shared writer stopped before saving finished");
            }
        }
    }
}

fn shared_writer(path: PathBuf) -> (std::sync::mpsc::Sender<String>, std::thread::JoinHandle<()>) {
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    let worker = std::thread::spawn(move || {
        while let Ok(mut text) = rx.recv() {
            // A burst needs only its newest snapshot. Never let an older write land last.
            for newer in rx.try_iter() {
                text = newer;
            }
            if let Err(error) = crate::persist::write_atomic(&path, text) {
                tracing::warn!("cannot write {}: {error}", path.display());
            }
        }
    });
    (tx, worker)
}

pub fn request_sender() -> Option<async_channel::Sender<Request>> {
    REQUESTS.get().cloned()
}

pub fn request(r: Request) {
    if let Some(tx) = REQUESTS.get() {
        let _ = tx.try_send(r);
        return;
    }
    let mut pending = PENDING_REQUESTS.lock().unwrap();
    if let Some(tx) = REQUESTS.get() {
        let _ = tx.try_send(r);
    } else if pending.len() < 64 {
        pending.push(r);
    }
}

thread_local! {
    /// Snapshots the window publishes; mods read them synchronously and
    /// re-render when they change.
    static SNAPSHOT: RefCell<Snapshot> = RefCell::new(Snapshot::default());
    static PANE_VIEWS: RefCell<HashMap<String, gpui::WeakEntity<crate::terminal::TerminalView>>> = RefCell::new(HashMap::new());
    static AGENT_ORDER: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static SHARED: RefCell<Option<SharedStore>> = const { RefCell::new(None) };
    /// Where key commands for each loaded copy go: (copy, mod, sender).
    static COMMANDS: RefCell<Vec<(u64, String, async_channel::Sender<String>)>> = const { RefCell::new(Vec::new()) };
    /// The copies on screen: only they get commands (a hidden copy kept alive must
    /// not act on the person's keys).
    static SHOWN_COPIES: RefCell<std::collections::HashSet<u64>> = RefCell::new(std::collections::HashSet::new());
    static LIVE_READS: RefCell<HashMap<u64, Weak<RefCell<LiveReads>>>> = RefCell::new(HashMap::new());
    /// How often each thing mods read has changed: a snapshot key, `shared\0<key>`.
    static REVISIONS: RefCell<HashMap<String, u64>> = RefCell::new(HashMap::new());
    static COPY_SEQ: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    static OVERLAY_SEQ: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

pub struct Snapshot {
    pub layout: Value,
    pub layout_options: Value,
    unavailable_layout_options: Value,
    pub spaces: Value,
    pub machines: Value,
    pub agents: Value,
    /// Every pane: { pane, terminal, tab, title, cwd, branch, status, app, focused, zoomed }.
    pub panes: Value,
    program_backgrounds: HashMap<String, crate::vt::Rgb>,
    pub terminals: Value,
    pub focused: Value,
    /// Floating blocks by id: { edge, align, vertical }.
    pub floats: Value,
    /// { platform, titlebar, buttons, maximized, fullscreen, active, visible }.
    pub window: Value,
}

impl Default for Snapshot {
    /// Lists start empty, never null, so mods can map over them right away.
    fn default() -> Self {
        Snapshot { layout: Value::Null, layout_options: json!({}), unavailable_layout_options: json!({}), spaces: json!([]), machines: json!([]), agents: json!([]), panes: json!([]), program_backgrounds: HashMap::new(), terminals: json!([]), focused: Value::Null, floats: json!({}), window: Value::Null }
    }
}

/// Replaces one part of the snapshot; returns whether it changed.
fn publish(key: &'static str, set: impl FnOnce(&mut Snapshot) -> (Value, Value)) -> bool {
    publish_changed(key, |snapshot| {
        let (old, new) = set(snapshot);
        old != new
    })
}

fn publish_changed(key: &'static str, set: impl FnOnce(&mut Snapshot) -> bool) -> bool {
    let changed = SNAPSHOT.with(|s| set(&mut s.borrow_mut()));
    if changed {
        bump_revision(key);
    }
    changed
}

/// Something mods read changed: the copies that read it redraw.
fn bump_revision(key: &str) {
    REVISIONS.with_borrow_mut(|r| match r.get_mut(key) {
        Some(n) => *n += 1,
        None => {
            r.insert(key.to_owned(), 1);
        }
    });
}

pub fn publish_layout(layout: &Node) -> bool {
    let v = serde_json::to_value(layout).unwrap_or(Value::Null);
    fn keys(layout: &Value) -> impl Iterator<Item = &String> {
        layout.get("options").and_then(Value::as_object).into_iter().flat_map(|options| options.keys())
    }
    publish_changed("layout", |snapshot| {
        let old = std::mem::replace(&mut snapshot.layout, v);
        // Object equality ignores the order that Settings shows.
        old != snapshot.layout || keys(&old).ne(keys(&snapshot.layout))
    })
}
pub fn publish_layout_options(v: Value) -> bool {
    publish("layoutOptions", |s| (std::mem::replace(&mut s.layout_options, v.clone()), v))
}
pub fn publish_unavailable_layout_options(v: Value) -> bool {
    publish("unavailableLayoutOptions", |s| (std::mem::replace(&mut s.unavailable_layout_options, v.clone()), v))
}
pub fn publish_machines(v: Value) -> bool {
    publish("machines", |s| (std::mem::replace(&mut s.machines, v.clone()), v))
}
pub fn publish_spaces(v: Value) -> bool {
    publish("spaces", |s| (std::mem::replace(&mut s.spaces, v.clone()), v))
}
pub fn publish_agents(v: Value) -> bool {
    publish("agents", |s| (std::mem::replace(&mut s.agents, v.clone()), v))
}
pub fn panes_scrolled() {
    bump_revision("panes");
}

pub fn track_pane_view(pane: String, view: &gpui::Entity<crate::terminal::TerminalView>) {
    PANE_VIEWS.with_borrow_mut(|views| { views.insert(pane, view.downgrade()); });
}

pub fn untrack_pane_view(pane: &str) {
    PANE_VIEWS.with_borrow_mut(|views| { views.remove(pane); });
}

pub fn publish_program_backgrounds(backgrounds: HashMap<String, crate::vt::Rgb>) -> bool {
    let changed = SNAPSHOT.with_borrow_mut(|s| {
        if s.program_backgrounds == backgrounds {
            return false;
        }
        s.program_backgrounds = backgrounds;
        true
    });
    if changed {
        bump_revision("panes");
    }
    changed
}

pub fn publish_pane_program_background(pane: &str, color: Option<crate::vt::Rgb>) -> bool {
    let changed = SNAPSHOT.with_borrow_mut(|s| {
        if s.program_backgrounds.get(pane).copied() == color {
            return false;
        }
        if let Some(color) = color {
            s.program_backgrounds.insert(pane.to_owned(), color);
        } else {
            s.program_backgrounds.remove(pane);
        }
        true
    });
    if changed {
        bump_revision("panes");
    }
    changed
}

pub fn publish_panes(v: Value) -> bool {
    publish("panes", |s| (std::mem::replace(&mut s.panes, v.clone()), v))
}
pub fn publish_terminals(mut v: Value) -> bool {
    publish("terminals", |s| {
        let selections: HashMap<_, _> = s.terminals.as_array().into_iter().flatten()
            .filter_map(|t| Some((t["address"].as_str()?, t["selection"].clone()))).collect();
        for terminal in v.as_array_mut().into_iter().flatten() {
            terminal["selection"] = terminal["address"].as_str().and_then(|address| selections.get(address)).cloned().unwrap_or(Value::Null);
        }
        (std::mem::replace(&mut s.terminals, v.clone()), v)
    })
}
/// Only selection changes refresh readers; output and cursor motion do not.
pub fn publish_selection(address: &str, selection: Value) -> bool {
    publish("terminals", |s| {
        let old = s.terminals.clone();
        if let Some(terminal) = s.terminals.as_array_mut().and_then(|list| list.iter_mut().find(|t| t["address"] == address)) {
            terminal["selection"] = selection.clone();
        }
        (old, s.terminals.clone())
    })
}

pub fn publish_focused_selection(selection: Value) -> bool {
    publish("focused", |s| {
        let old = s.focused.clone();
        if s.focused.is_object() {
            s.focused["selection"] = selection;
        }
        (old, s.focused.clone())
    })
}

pub fn terminal_address(word: &str, source: &str) -> Option<String> {
    SNAPSHOT.with(|s| {
        let s = s.borrow();
        let live = s.terminals.as_array()?;
        crate::links::terminal_address(word, source, live.iter().filter_map(|t| t["address"].as_str()))
    })
}

pub fn publish_floats(v: Value) -> bool {
    publish("floats", |s| (std::mem::replace(&mut s.floats, v.clone()), v))
}
pub fn publish_window(v: Value) -> bool {
    publish("window", |s| (std::mem::replace(&mut s.window, v.clone()), v))
}
pub fn publish_focused(mut v: Value) -> bool {
    publish("focused", |s| {
        if v.is_object() {
            v["selection"] = s.focused["selection"].clone();
        }
        (std::mem::replace(&mut s.focused, v.clone()), v)
    })
}

#[derive(Default)]
struct LiveReads(HashMap<String, u64>);

impl LiveReads {
    fn record(&mut self, key: &str, revisions: &HashMap<String, u64>) {
        if !self.0.contains_key(key) {
            self.0.insert(key.to_owned(), revisions.get(key).copied().unwrap_or(0));
        }
    }

    fn changed(&mut self, revisions: &HashMap<String, u64>) -> bool {
        let mut changed = false;
        for (key, seen) in &mut self.0 {
            let revision = revisions.get(key.as_str()).copied().unwrap_or(0);
            changed |= *seen != revision;
            *seen = revision;
        }
        changed
    }
}

fn record(reads: &RefCell<LiveReads>, key: &str) {
    REVISIONS.with_borrow(|r| reads.borrow_mut().record(key, r));
}

fn read(reads: &RefCell<LiveReads>, key: &'static str, f: impl FnOnce(&Snapshot) -> &Value) -> HostValue {
    record(reads, key);
    SNAPSHOT.with(|s| {
        let snapshot = s.borrow();
        if key != "panes" {
            return to_host(f(&snapshot));
        }
        // Output and resizing change these numbers without invalidating mods.
        let mut panes = snapshot.panes.clone();
        for pane in panes.as_array_mut().into_iter().flatten() {
            let id = pane["pane"].as_str().unwrap_or_default();
            let background = snapshot.program_backgrounds.get(id).map(|&crate::vt::Rgb(r, g, b)| format!("#{r:02x}{g:02x}{b:02x}"));
            pane["program_background"] = json!(background);
        }
        herdr_shell::with_current_app(|cx| {
            PANE_VIEWS.with_borrow(|views| {
                for pane in panes.as_array_mut().into_iter().flatten() {
                    let id = pane["pane"].as_str().unwrap_or_default();
                    let view = views.get(&format!("{id}#swap")).and_then(|v| v.upgrade())
                        .or_else(|| views.get(id).and_then(|v| v.upgrade()));
                    if let Some(view) = view {
                        pane["scroll"] = view.read(cx).scroll_metrics().map(|m| m.json()).unwrap_or(Value::Null);
                    }
                }
            });
        });
        to_host(&panes)
    })
}

fn terminal_rows(args: &herdr_shell::HostArguments) -> herdr_shell::HostResult {
    let terminal = args.string(0)?;
    let from = u64::try_from(args.integer(1)?).map_err(|_| HostError::new("from must be nonnegative"))?;
    let count = u64::try_from(args.integer(2)?).map_err(|_| HostError::new("count must be nonnegative"))?;
    let rows = herdr_shell::with_current(|window, cx| {
        SNAPSHOT.with_borrow(|snapshot| {
            let own_pane = snapshot.panes.as_array().into_iter().flatten()
                .find(|p| p["terminal"].as_str() == Some(terminal)).and_then(|p| p["pane"].as_str());
            PANE_VIEWS.with_borrow(|views| {
                views.iter().filter_map(|(pane, view)| {
                    let view = view.upgrade()?;
                    let view = view.read(cx);
                    (view.address == terminal).then_some((pane, view))
                }).max_by_key(|(pane, view)| {
                    (view.owns_keyboard_focus(window, cx), view.on_screen_this_frame(), own_pane == Some(pane.as_str()))
                }).map(|(_, view)| view.text_rows(from, count))
            })
        })
    }).flatten();

    let Some(rows) = rows else { return Ok(HostValue::Null) };
    let rows_value = rows.rows.into_iter().map(|row| HostValue::Object(vec![
        ("cells".into(), HostValue::Array(row.cells.into_iter().map(|cell| HostValue::Object(vec![
            ("text".into(), HostValue::Str(cell.text)),
            ("wide".into(), HostValue::Bool(cell.wide)),
        ])).collect())),
        ("wrapped".into(), HostValue::Bool(row.wrapped)),
    ])).collect();
    Ok(HostValue::Object(vec![
        ("total".into(), HostValue::Number(rows.total as f64)),
        ("rows".into(), HostValue::Array(rows_value)),
    ]))
}

fn reader(reads: Rc<RefCell<LiveReads>>, key: &'static str, f: fn(&Snapshot) -> &Value) -> impl Fn(&herdr_shell::HostArguments) -> herdr_shell::HostResult {
    move |_| Ok(read(&reads, key, f))
}

/// Reads in callbacks and child views count too: keep their dependencies until the copy unloads.
pub fn snapshot_changed(copy: u64) -> bool {
    LIVE_READS.with_borrow(|copies| {
        copies.get(&copy).and_then(Weak::upgrade).is_some_and(|reads| {
            REVISIONS.with_borrow(|r| reads.borrow_mut().changed(r))
        })
    })
}

/// Delivers `command` to every shown copy of `mod`. Returns whether any listens.
pub fn send_command(name: &str, command: &str) -> bool {
    let shown = SHOWN_COPIES.with(|s| s.borrow().clone());
    COMMANDS.with(|c| {
        let mut c = c.borrow_mut();
        c.retain(|(_, _, tx)| !tx.is_closed());
        let mut any = false;
        for (copy, p, tx) in c.iter() {
            if p == name && shown.contains(copy) {
                any |= tx.try_send(command.to_owned()).is_ok();
            }
        }
        any
    })
}

/// Delivers `command` to one shown copy (the block given the keyboard, not
/// every copy of its mod).
pub fn send_command_to(copy: u64, command: &str) -> bool {
    if !SHOWN_COPIES.with(|s| s.borrow().contains(&copy)) {
        return false;
    }
    COMMANDS.with(|c| {
        let mut c = c.borrow_mut();
        c.retain(|(_, _, tx)| !tx.is_closed());
        c.iter().any(|(id, _, tx)| *id == copy && tx.try_send(command.to_owned()).is_ok())
    })
}

/// The copies on screen now (`prepare_load` numbers them).
pub fn set_shown_copies(copies: std::collections::HashSet<u64>) {
    SHOWN_COPIES.with(|s| *s.borrow_mut() = copies);
}

pub fn new_overlay_id() -> String {
    OVERLAY_SEQ.with(|s| {
        s.set(s.get() + 1);
        format!("o{}", s.get())
    })
}

/// One loaded copy of a mod: which folder, with which props.
#[derive(Clone, Debug, PartialEq)]
pub struct Instance {
    pub name: String,
    pub props: Value,
}

impl Instance {
    pub fn key(&self) -> String {
        if self.props.is_null() { self.name.clone() } else { format!("{}{}", self.name, self.props) }
    }
}

pub fn to_host(v: &Value) -> HostValue {
    match v {
        Value::Null => HostValue::Null,
        Value::Bool(b) => HostValue::Bool(*b),
        Value::Number(n) => HostValue::Number(n.as_f64().unwrap_or(0.0)),
        Value::String(s) => HostValue::Str(s.clone()),
        Value::Array(a) => HostValue::Array(a.iter().map(to_host).collect()),
        Value::Object(o) => HostValue::Object(o.iter().map(|(k, v)| (k.clone(), to_host(v))).collect()),
    }
}

pub fn from_host(v: &HostValue) -> Value {
    match v {
        HostValue::Null => Value::Null,
        HostValue::Bool(b) => Value::Bool(*b),
        HostValue::Number(n) if n.fract() == 0.0 && n.abs() < 9e15 => Value::from(*n as i64),
        HostValue::Number(n) => serde_json::Number::from_f64(*n).map_or(Value::Null, Value::Number),
        HostValue::Str(s) => Value::String(s.clone()),
        HostValue::Array(a) => Value::Array(a.iter().map(from_host).collect()),
        HostValue::Object(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), from_host(v))).collect()),
    }
}

pub const DECLARATIONS: &str = include_str!("../defaults/herdr.d.ts");

fn strings(v: Option<&HostValue>) -> Vec<String> {
    v.and_then(HostValue::as_array).map(|a| a.iter().filter_map(|s| s.as_str().map(str::to_owned)).collect()).unwrap_or_default()
}

fn opt_str(v: Option<&HostValue>, key: &str) -> Option<String> {
    v.and_then(|o| o.get(key)).and_then(HostValue::as_str).map(str::to_owned)
}

const EXEC_LIMIT: Duration = Duration::from_secs(30);
const EXEC_MAX: Duration = Duration::from_secs(600);
const EXEC_OUTPUT: u64 = 8 << 20;

fn exec_limit(options: Option<&HostValue>) -> Result<Duration, HostError> {
    match options.and_then(|o| o.get("timeout")) {
        // `timeout: undefined` reaches here as Null: both mean the default, as omitting it does.
        None | Some(HostValue::Null) => Ok(EXEC_LIMIT),
        Some(HostValue::Number(ms)) if ms.is_finite() && *ms > 0.0 => Ok(Duration::from_secs_f64(ms.min(EXEC_MAX.as_millis() as f64) / 1000.0)),
        _ => Err(HostError::new("timeout must be a positive number of milliseconds")),
    }
}

fn wsl_host_command(args: &[String], cwd: Option<&str>) -> Result<std::process::Command, String> {
    let cwd = match cwd {
        Some(path) => crate::wsl::host_path_if_active(Path::new(path))?,
        None => os_home(),
    };
    let mut c = crate::wsl::host_command();
    c.args(args).current_dir(cwd);
    Ok(c)
}

fn exec_output(bytes: &[u8], wsl_list: bool) -> String {
    if wsl_list { crate::wsl::decode_output(bytes) } else { String::from_utf8_lossy(bytes).into_owned() }
}

pub(crate) fn run_blocking(command: &str, args: &[String], cwd: Option<String>, limit: Duration) -> Result<(i32, String, String), String> {
    use std::io::Read;
    // Remote core: route hc commands through active transport bound to atomically installed target (paired with Core)
    if command == "hc" {
        // Use the atomically installed target that is paired with the currently installed Core
        // Hold publish lock while reading to prevent seeing half-updated state
        if let Some(crate::remote::ConnectedTarget::Remote(entry)) = crate::remote::current_installed_target_with_lock() {
            let transport = entry.kind();
            let mut remote_cmd = crate::remote::remote_command(&entry, args).map_err(|e| format!("remote hc: {e}"))?;
                    remote_cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
                    let cwd_path = cwd.map(PathBuf::from).unwrap_or_else(home);
                    // Note: cwd ignored for remote - runs on remote host/container
                    let _ = cwd_path;
                    let mut child = remote_cmd.spawn().map_err(|e| format!("cannot run hc via {transport}: {e}"))?;
                    let drain = move |r: Box<dyn Read + Send>| {
                        std::thread::spawn(move || {
                            let mut buf = Vec::new();
                            let mut r = r;
                            let _ = (&mut r).take(EXEC_OUTPUT).read_to_end(&mut buf);
                            let _ = std::io::copy(&mut r, &mut std::io::sink());
                            String::from_utf8_lossy(&buf).into_owned()
                        })
                    };
                    let out = drain(Box::new(child.stdout.take().unwrap()));
                    let err = drain(Box::new(child.stderr.take().unwrap()));
                    let start = std::time::Instant::now();
                    let status = loop {
                        match child.try_wait() {
                            Ok(Some(s)) => break s,
                            Ok(None) if start.elapsed() > limit => {
                                let _ = child.kill();
                                let _ = child.wait();
                                return Err(format!("hc via {transport} took longer than {} s and was stopped", limit.as_secs_f64()));
                            },
                            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
                            Err(e) => return Err(format!("hc via {transport}: {e}")),
                        }
                    };
                    let code = status.code().unwrap_or_else(|| if status.success() { 0 } else { 1 });
                    return Ok((code, out.join().unwrap_or_default(), err.join().unwrap_or_default()));
            }
    }
    let wsl_host = cfg!(windows) && (command.eq_ignore_ascii_case("wsl.exe") || command.eq_ignore_ascii_case("wsl"));
    // The core may have no `hc` link beside it (a Windows zip has only herdr-core.exe).
    let program = if command == "hc" { crate::core_bin::path() } else { PathBuf::from(command) };
    let mut cmd = if wsl_host {
        wsl_host_command(args, cwd.as_deref())?
    } else if crate::wsl::active().is_some() {
        let mut c = crate::wsl::command(program, cwd.as_deref());
        c.args(args);
        c
    } else {
        let mut c = crate::spawn::detached_command(program);
        c.args(args).current_dir(cwd.map(PathBuf::from).unwrap_or_else(home));
        c
    };
    // Only distro listings use wsl.exe's legacy UTF-16 output. Guest programs
    // return their own bytes, including legitimate UTF-8 NULs and CRLFs.
    let wsl_list = wsl_host && args.first().is_some_and(|a| a == "--list" || a == "-l");
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run {command}: {e}"))?;
    // Bounded: a chatty command can't fill memory; the rest is drained and dropped.
    let drain = move |r: Box<dyn Read + Send>| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let mut r = r;
            let _ = (&mut r).take(EXEC_OUTPUT).read_to_end(&mut buf);
            let _ = std::io::copy(&mut r, &mut std::io::sink());
            exec_output(&buf, wsl_list)
        })
    };
    let out = drain(Box::new(child.stdout.take().unwrap()));
    let err = drain(Box::new(child.stderr.take().unwrap()));
    let start = std::time::Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if start.elapsed() > limit => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{command} took longer than {} s and was stopped", limit.as_secs_f64()));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(e) => return Err(e.to_string()),
        }
    };
    Ok((status.code().unwrap_or(-1), out.join().unwrap_or_default(), err.join().unwrap_or_default()))
}

/// Runs a program on another machine through the core's exec: its exact output.
pub fn run_remote(machine: &str, command: &str, args: &[String], cwd: Option<String>) -> Result<(i32, Vec<u8>, Vec<u8>), String> {
    run_remote_with_limit(machine, command, args, cwd, EXEC_LIMIT)
}

fn run_remote_with_limit(machine: &str, command: &str, args: &[String], cwd: Option<String>, limit: Duration) -> Result<(i32, Vec<u8>, Vec<u8>), String> {
    use base64::Engine;
    let mut hc_args: Vec<String> = vec!["exec".into(), "--json".into(), "--on".into(), machine.into(), "--timeout".into(), limit.as_secs_f64().to_string()];
    if let Some(c) = cwd {
        hc_args.extend(["--cwd".into(), c]);
    }
    hc_args.push("--".into());
    hc_args.push(command.into());
    hc_args.extend(args.iter().cloned());
    // Let the remote timeout end the program and deliver its result before the wrapper expires.
    let (_, out, err) = run_blocking("hc", &hc_args, None, limit + Duration::from_secs(5))?;
    let v: Value = serde_json::from_str(out.trim()).or_else(|_| serde_json::from_str(err.trim())).map_err(|_| format!("hc exec: {}", err.trim()))?;
    if let Some(e) = v.get("error") {
        return Err(e.get("message").and_then(Value::as_str).unwrap_or("hc exec failed").to_owned());
    }
    if v.get("timed_out").and_then(Value::as_bool) == Some(true) {
        return Err(format!("{command} took longer than {} s on {machine} and was stopped", limit.as_secs_f64()));
    }
    let bytes = |k: &str| base64::engine::general_purpose::STANDARD.decode(v.get(k).and_then(Value::as_str).unwrap_or_default()).map_err(|e| e.to_string());
    let code = v.get("code").and_then(Value::as_i64).map_or(-1, |c| c as i32);
    Ok((code, bytes("stdout")?, bytes("stderr")?))
}

/// The agents a machine can start (`knownAgents()`), asked at most once a minute.
fn known_agents(on: Option<String>, list: Vec<Value>) -> Result<Value, String> {
    type InstalledCache = std::collections::HashMap<Option<String>, (std::time::Instant, Vec<String>, Vec<String>)>;
    static SEEN: std::sync::Mutex<Option<InstalledCache>> = std::sync::Mutex::new(None);
    let commands: Vec<String> = list.iter().filter_map(|a| a["run"][0].as_str().map(str::to_owned)).collect();
    let cached = SEEN.lock().ok().and_then(|s| s.as_ref()?.get(&on).filter(|(at, checked, _)| at.elapsed().as_secs() < 60 && checked == &commands).map(|(_, _, v)| v.clone()));
    let have = if let Some(cached) = cached { cached } else {
        let found = crate::programs::installed(&commands, on.as_deref())?;
        if let Ok(mut s) = SEEN.lock() {
            s.get_or_insert_with(std::collections::HashMap::new).insert(on.clone(), (std::time::Instant::now(), commands, found.clone()));
        }
        found
    };
    Ok(Value::Array(
        list.into_iter()
            .map(|mut a| {
                let run = a["run"][0].as_str().unwrap_or_default().to_owned();
                a["installed"] = json!(have.contains(&run));
                a
            })
            .collect(),
    ))
}

/// A text file on this machine (or inside the active WSL distribution).
fn read_local(path: &str) -> Result<Option<String>, String> {
    crate::mod_files::read(&crate::wsl::host_path_if_active(Path::new(path))?)
}

/// Only open regular files, and return at most one byte over the preview limit.
fn read_remote(machine: &str, path: &str) -> Result<Option<String>, String> {
    read_remote_with(path, |command, args| run_remote(machine, command, args, None))
}

fn windows_preview_path_allowed(path: &str) -> bool {
    if path.starts_with(r"\??\") {
        return false;
    }
    let Some(unc) = path.strip_prefix(r"\\") else { return true };
    let mut parts = unc.split('\\').filter(|part| !part.is_empty());
    let dot_alias = |part: &str| part.trim_end_matches([' ', '.']).is_empty();
    let Some(server) = parts.next() else { return false };
    let share = if matches!(server, "." | "?") {
        let Some(device) = parts.next() else { return false };
        if device.eq_ignore_ascii_case("UNC") {
            if parts.next().is_none_or(dot_alias) {
                return false;
            }
            parts.next()
        } else {
            let file_device = matches!(device.as_bytes(), [b'a'..=b'z' | b'A'..=b'Z', b':'])
                || device.get(..7).is_some_and(|prefix| prefix.eq_ignore_ascii_case("Volume{"))
                    && device.ends_with('}')
                    && device[7..device.len() - 1].bytes().all(|b| b.is_ascii_hexdigit() || b == b'-');
            if !file_device {
                return false;
            }
            None
        }
    } else {
        if dot_alias(server) {
            return false;
        }
        parts.next()
    };
    if let Some(share) = share {
        let share = share.trim_end_matches([' ', '.']);
        if share.is_empty() || share.eq_ignore_ascii_case("pipe") || share.eq_ignore_ascii_case("IPC$") {
            return false;
        }
    }
    // MSYS can resolve .. above the share or device root before checking the file.
    let mut depth = 0;
    for part in parts {
        match part.trim_end_matches(' ') {
            "" | "." => {}
            ".." if depth == 0 => return false,
            ".." => depth -= 1,
            _ => depth += 1,
        }
    }
    true
}

fn read_remote_with(
    path: &str,
    mut run: impl FnMut(&str, &[String]) -> Result<(i32, Vec<u8>, Vec<u8>), String>,
) -> Result<Option<String>, String> {
    let max = crate::mod_files::LIMIT + 1;
    let windows_path = path.replace('/', "\\");
    let mut native = windows_path.as_str();
    while let Some((_, tail)) = native.split_once("::")
        .filter(|(provider, _)| provider.eq_ignore_ascii_case("FileSystem")
            || provider.eq_ignore_ascii_case(r"Microsoft.PowerShell.Core\FileSystem"))
    {
        native = tail;
    }
    let windows_path_allowed = windows_preview_path_allowed(native);
    // Git's sh can expand path arguments before the script runs.
    if !windows_path_allowed {
        let probe = run("sh", &["-c".into(), r#"[ "${OS-}" != Windows_NT ]"#.into()]);
        match probe {
            Ok((0, _, _)) => {}
            Ok(_) => return Ok(None),
            Err(e) if e.starts_with("cannot start sh:") => return Ok(None),
            Err(e) => return Err(e),
        }
    }
    let script = r#"test -f "$1" || { [ "${OS-}" = Windows_NT ] && exit 127; exit 1; }
        exec head -c "$2" -- "$1""#;
    let read = run("sh", &["-c".into(), script.into(), "sh".into(), path.into(), max.to_string()]);
    let use_powershell = match &read {
        Ok((126 | 127, _, _)) => true,
        Err(e) => e.starts_with("cannot start sh:"),
        _ => false,
    };
    let (code, out, _) = if use_powershell {
        if !windows_path_allowed {
            return Ok(None);
        }
        let path = crate::programs::powershell_quote(native);
        let script = format!(r#"
            $path = {path}
            if ($path -match '^[a-z]:\\' -or $path.StartsWith('\\')) {{
                try {{ $full = [IO.Path]::GetFullPath($path) }} catch {{ exit 1 }}
                if ($full -match '^[a-z]:\\') {{ $path = '\\?\' + $full }}
                elseif ($full.StartsWith('\\') -and $full -notmatch '^\\\\[?.]\\') {{ $path = '\\?\UNC\' + $full.Substring(2) }}
            }}
            $file = Get-Item -LiteralPath $path -Force -ErrorAction SilentlyContinue
            if ($file -isnot [IO.FileInfo]) {{ exit 1 }}
            $reader = [IO.BinaryReader]::new($file.OpenRead())
            try {{ $bytes = $reader.ReadBytes({max}); [Console]::OpenStandardOutput().Write($bytes, 0, $bytes.Length) }}
            finally {{ $reader.Dispose() }}
        "#);
        run("powershell.exe", &["-NoProfile".into(), "-Command".into(), script])?
    } else {
        read?
    };
    if code != 0 {
        return Ok(None);
    }
    if out.len() as u64 > crate::mod_files::LIMIT {
        return Err("Text file exceeds 1 MiB".into());
    }
    Ok(Some(String::from_utf8_lossy(&out).into_owned()))
}

fn exec_future(command: String, args: Vec<String>, cwd: Option<String>, on: Option<String>, limit: Duration) -> impl std::future::Future<Output = Result<HostValue, HostError>> + Send {
    let (tx, rx) = async_channel::bounded(1);
    let run = move || {
        let r = match on {
            Some(m) => run_remote_with_limit(&m, &command, &args, cwd, limit).map(|(c, o, e)| (c, String::from_utf8_lossy(&o).into_owned(), String::from_utf8_lossy(&e).into_owned())),
            None => run_blocking(&command, &args, cwd, limit),
        };
        let _ = tx.send_blocking(r);
    };
    #[cfg(not(test))]
    std::thread::spawn(run);
    // GPUI tests cannot be woken from a foreign thread. Queue the real result
    // before polling the receiver, without changing production dispatch.
    #[cfg(test)]
    run();
    async move {
        let (code, stdout, stderr) = rx.recv().await.map_err(|_| HostError::new("the command was lost"))?.map_err(HostError::new)?;
        Ok(HostObject::new().field("code", code as f64).field("stdout", stdout).field("stderr", stderr).into())
    }
}

fn settings_frame_declarations() -> String {
    format!("{DECLARATIONS}\nexport function unavailableLayoutOptions(): unknown;")
}

fn module(inst: Instance, copy: u64, project: Option<String>) -> HostModule {
    let send = move |req| match &project {
        Some(owner) => request(Request::FromProject { owner: owner.clone(), request: Box::new(req) }),
        None => request(req),
    };
    let run = send.clone();
    let overlay = send.clone();
    let reads = Rc::new(RefCell::new(LiveReads::default()));
    LIVE_READS.with_borrow_mut(|copies| {
        copies.retain(|_, reads| reads.strong_count() > 0);
        copies.insert(copy, Rc::downgrade(&reads));
    });
    let props = inst.props.clone();
    let feedback_frame = inst.name == "frame-feedback";
    let settings_frame = inst.name == "frame-settings";
    let feedback_from = inst.props.get("from").and_then(Value::as_str).unwrap_or("person").to_owned();
    let feedback_layout = inst.props.get("layout").and_then(Value::as_str).unwrap_or("other").to_owned();
    let (cmd_tx, commands) = async_channel::unbounded::<String>();
    COMMANDS.with_borrow_mut(|commands| {
        commands.retain(|(_, _, tx)| !tx.is_closed());
        commands.push((copy, inst.name.clone(), cmd_tx));
    });
    let clicks = std::cell::OnceCell::new();
    let click_mod = inst.name.clone();
    let (notify_as, withdraw_as) = (inst.name.clone(), inst.name.clone());
    let module = HostModule::new("herdr")
        .async_function("exec", |a| {
            let command = a.string(0)?.to_owned();
            if checking() { tracing::warn!("check: mod exec'd `{command}`; the child runs for real"); }
            Ok(exec_future(command, strings(a.get(1)), opt_str(a.get(2), "cwd"), opt_str(a.get(2), "on"), exec_limit(a.get(2))?))
        })
        .async_function("readTextFile", |a| {
            let path = a.string(0)?.to_owned();
            let on = opt_str(a.get(1), "on");
            let read = crate::mod_files::read_with(on, path, |on, path| match on {
                Some(m) => read_remote(m, path),
                None => read_local(path),
            });
            Ok(async move {
                let text = read.recv().await.map_err(|e| HostError::new(e.to_string()))?.map_err(HostError::new)?;
                Ok(text.map(HostValue::from).unwrap_or(HostValue::Null))
            })
        })
        .async_function("writeTextFile", |a| {
            let expected = a.get(2).and_then(|v| match v { HostValue::Str(s) => Some(s.clone()), _ => None });
            let path = a.string(0)?.to_owned();
            if checking() { tracing::warn!("check: mod wrote `{path}`; the write lands for real"); }
            Ok(crate::mod_files::write_text(path, a.string(1)?.to_owned(), expected))
        })
        .async_function("hc", |a| {
            if checking() { tracing::warn!("check: mod called hc; it runs for real"); }
            Ok(exec_future("hc".into(), strings(a.get(0)), None, None, EXEC_LIMIT))
        })
        .function("checking", |_| Ok(HostValue::Bool(checking())))
        .function("home", |_| Ok(home().to_string_lossy().into_owned().into()))
        .function("appHome", |_| Ok(app_dir().to_string_lossy().into_owned().into()))
        .function("fonts", |_| Ok(to_host(&json!(*FONTS.lock().unwrap()))))
        .function("updates", |_| Ok(to_host(&crate::update::status())))
        .function("presentUpdateNotes", |a| {
            crate::update_notes::presented(&strings(a.get(0)));
            Ok(HostValue::Null)
        })
        .function("telemetry", |_| Ok(to_host(&crate::telemetry::status())))
        .function("feedbackPreview", move |a| {
            let images = a.get(2).and_then(|v| match v { HostValue::Number(n) => Some(*n as usize), _ => None }).unwrap_or(0);
            let body = crate::feedback::draft(a.string(0)?, a.string(1)?, images, &feedback_from, &feedback_layout);
            Ok(to_host(&json!({ "body": body, "available": crate::feedback::available() })))
        })
        .function("feedbackPasteImage", move |_| {
            if !feedback_frame { return Err(HostError::new("feedback screenshots are frame-only")); }
            let bytes = herdr_shell::with_current_app(|cx| {
                cx.read_from_clipboard()?.entries().iter().find_map(|e| match e {
                    gpui::ClipboardEntry::Image(i) => Some(i.bytes.clone()),
                    _ => None,
                })
            }).flatten();
            Ok(match bytes {
                None => HostValue::Null,
                Some(b) => to_host(&match crate::feedback::attach(&b) { Ok(path) => json!({ "path": path }), Err(e) => json!({ "error": e }) }),
            })
        })
        .function("feedbackAttachImages", move |a| {
            if !feedback_frame { return Err(HostError::new("feedback screenshots are frame-only")); }
            let paths = strings(a.get(0)).into_iter().map(std::path::PathBuf::from).collect::<Vec<_>>();
            Ok(to_host(&json!(crate::feedback::attach_files(&paths))))
        })
        .async_function("feedbackPickImages", move |_| {
            if !feedback_frame { return Err(HostError::new("feedback screenshots are frame-only")); }
            let picked = herdr_shell::with_current_app(|cx| cx.prompt_for_paths(gpui::PathPromptOptions {
                files: true, directories: false, multiple: true, prompt: Some("Add".into()),
            })).ok_or_else(|| HostError::new("no window to pick from"))?;
            Ok(async move {
                let paths = picked.await.ok().and_then(Result::ok).flatten().unwrap_or_default();
                let out = crate::feedback::attach_files(&paths);
                Ok(to_host(&Value::Array(out)))
            })
        })
        .async_function("knownAgents", |a| {
            let on = opt_str(a.get(0), "on");
            // The table is loaded on the window thread; workers have only defaults.
            let list = crate::programs::startable();
            let (tx, rx) = async_channel::bounded(1);
            std::thread::spawn(move || {
                let _ = tx.send_blocking(known_agents(on, list));
            });
            Ok(async move {
                let agents = rx.recv().await.map_err(|_| HostError::new("the agent check was lost"))?.map_err(HostError::new)?;
                Ok(to_host(&agents))
            })
        })
        .async_function("pickFolder", |a| {
            let prompt = a.get(0).map(from_host).and_then(|v| v.get("prompt").and_then(Value::as_str).map(str::to_owned)).unwrap_or_else(|| "Open".into());
            let picked = herdr_shell::with_current_app(|cx| cx.prompt_for_paths(gpui::PathPromptOptions {
                files: false, directories: true, multiple: false, prompt: Some(prompt.into()),
            })).ok_or_else(|| HostError::new("no window to pick from"))?;
            Ok(async move {
                let path = picked.await.ok().and_then(Result::ok).flatten().and_then(|p| p.into_iter().next());
                let Some(path) = path else { return Ok(HostValue::Null) };
                let (tx, rx) = async_channel::bounded(1);
                std::thread::spawn(move || { let _ = tx.send_blocking(crate::wsl::linux_path_if_active(&path)); });
                let path = rx.recv().await.map_err(|e| HostError::new(e.to_string()))?.map_err(HostError::new)?;
                Ok(HostValue::Str(path))
            })
        })
        .async_function("pickFiles", |a| {
            let options = a.get(0);
            let prompt = opt_str(options, "prompt").unwrap_or_else(|| "Open".into());
            let multiple = options.and_then(|o| o.get("multiple")).and_then(HostValue::as_bool).unwrap_or(false);
            let picked = herdr_shell::with_current_app(|cx| cx.prompt_for_paths(gpui::PathPromptOptions {
                files: true, directories: false, multiple, prompt: Some(prompt.into()),
            })).ok_or_else(|| HostError::new("no window to pick from"))?;
            Ok(async move {
                let paths = picked.await.map_err(|_| HostError::new("the file picker was lost"))?
                    .map_err(|error| HostError::new(error.to_string()))?;
                picked_files(paths)
            })
        })
        .async_function("remote.testConnection", |a| {
            let entry: crate::settings::RemoteEntry = serde_json::from_value(from_host(a.value(0)?)).map_err(|e| HostError::new(e.to_string()))?;
            let opts = a.get(1).map(from_host).unwrap_or(serde_json::Value::Null);
            let timeout = opts
                .get("timeoutMs")
                .and_then(|v| v.as_u64().or_else(|| v.as_f64().filter(|f| *f > 0.0).map(|f| f as u64)))
                .filter(|&ms| ms > 0)
                .map(|ms| Duration::from_millis(ms.min(600_000)));
            Ok(async move {
                // Run blocking probe off the JS thread
                let (tx, rx) = async_channel::bounded(1);
                std::thread::spawn(move || {
                    let result = match timeout {
                        Some(limit) => crate::remote::test_connection_with_timeout(&entry, limit),
                        None => crate::remote::test_connection(&entry),
                    };
                    let _ = tx.send_blocking(result);
                });
                let result = rx.recv().await.map_err(|e| HostError::new(e.to_string()))?;
                match result {
                    Ok(version) => Ok(to_host(&json!({"ok": true, "version": version}))),
                    Err(error) => Ok(to_host(&json!({"ok": false, "error": error}))),
                }
            })
        })
        .async_function("remote.saveRemote", |a| {
            let entry: crate::settings::RemoteEntry = serde_json::from_value(from_host(a.value(0)?)).map_err(|e| HostError::new(e.to_string()))?;
            let original = a.get(1).and_then(|v| match v { HostValue::Str(s) => Some(s.clone()), _ => None });
            let opts = a.get(2).map(from_host).unwrap_or(serde_json::Value::Null);
            let create_only = opts.get("createOnly").and_then(|v| v.as_bool()).unwrap_or(false);
            Ok(async move {
                // Use atomic save with original name / createOnly to handle rename & duplicate conflicts atomically
                crate::settings::save_remote_and_activate_checked(original.as_deref(), &entry, create_only)
                    .map_err(|e| HostError::new(e.to_string()))?;
                Ok(to_host(&json!({})))
            })
        })
        .async_function("remote.removeRemote", |a| {
            let name = a.string(0)?.to_owned();
            Ok(async move {
                crate::settings::remove_remote(&name).map_err(|e| HostError::new(e.to_string()))?;
                Ok(HostValue::Null)
            })
        })
        .async_function("remote.setActiveRemote", |a| {
            let name = match a.get(0) {
                Some(HostValue::Null) | None => None,
                Some(_) => Some(a.string(0)?.to_owned()),
            };
            Ok(async move {
                crate::settings::set_active_remote(name.as_deref()).map_err(|e| HostError::new(e.to_string()))?;
                Ok(HostValue::Null)
            })
        })
        .function("remote.load", |_| {
            let choices = crate::settings::load_connection_choices().map_err(|e| HostError::new(e))?;
            Ok(to_host(&remote_load_value(choices)))
        })
        .async_function("remote.listDockerContainers", |_| {
            Ok(async move {
                let (tx, rx) = async_channel::bounded(1);
                std::thread::spawn(move || {
                    let result = crate::remote::list_docker_containers();
                    let _ = tx.send_blocking(result);
                });
                let containers = rx.recv().await.map_err(|e| HostError::new(e.to_string()))?
                    .map_err(HostError::new)?;
                Ok(to_host(&json!(containers)))
            })
        })
        .function("remote.reconnectNow", |_| {
            crate::remote::trigger_reconnect().map_err(HostError::new)?;
            Ok(HostValue::Null)
        })
        .function("feedbackClearImages", move |_| {
            if feedback_frame { crate::feedback::clear_shots(); }
            Ok(HostValue::Null)
        })
        .async_function("sendFeedback", move |a| {
            if !feedback_frame { return Err(HostError::new("sending feedback is frame-only")); }
            let body = from_host(a.value(0)?);
            let shots: Vec<String> = from_host(a.value(1).unwrap_or(&HostValue::Null)).as_array()
                .map(|l| l.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect()).unwrap_or_default();
            Ok(async move {
                Ok(match crate::feedback::send(body, shots).await {
                    Ok(()) => HostValue::Null,
                    Err(why) => HostValue::Str(why),
                })
            })
        })
        .function("themes", |_| {
            let list: Vec<Value> = crate::settings::themes().into_iter().map(|(name, colors)| json!({ "light": crate::settings::theme_is_light(&name), "name": name, "colors": colors })).collect();
            Ok(to_host(&Value::Array(list)))
        })
        .function("playSound", |a| {
            crate::sound::play(a.string(0)?);
            Ok(HostValue::Null)
        })
        .function("run", move |a| {
            let name = a.string(0)?.to_owned();
            let args = a.get(1).map(from_host).unwrap_or(Value::Null);
            if let Some(command) = crate::commands::find(&name) {
                crate::commands::validate_args(command, &args).map_err(HostError::new)?;
            }
            let final_kill = (name == "terminal.kill").then(|| FINAL_KILLS.with_borrow(Clone::clone)).flatten();
            if let Some((core, deadline)) = final_kill {
                if let Err(error) = core.call_timeout(&name, args, deadline.saturating_duration_since(std::time::Instant::now())) {
                    tracing::warn!("final terminal.kill: {error:#}");
                }
            } else {
                run(Request::Run { name, args });
            }
            Ok(HostValue::Null)
        })
        .function("spaces", reader(reads.clone(), "spaces", |s| &s.spaces))
        .function("machines", reader(reads.clone(), "machines", |s| &s.machines))
        .function("agents", reader(reads.clone(), "agents", |s| &s.agents))
        .function("panes", reader(reads.clone(), "panes", |s| &s.panes))
        .function("setAgentOrder", |a| {
            AGENT_ORDER.with(|s| *s.borrow_mut() = strings(a.get(0)));
            Ok(HostValue::Null)
        })
        .function("setWindowTitle", |a| {
            let title = match a.get(0) {
                Some(v) if !v.is_null() => Some(a.string(0)?.to_owned()),
                _ => None,
            };
            request(Request::SetWindowTitle(title));
            Ok(HostValue::Null)
        })
        .function("setBadge", |a| {
            let text = match a.get(0) {
                Some(v) if !v.is_null() => Some(a.string(0)?.to_owned()),
                _ => None,
            };
            request(Request::SetBadge(text));
            Ok(HostValue::Null)
        })
        .function("systemNotify", move |a| {
            let n = from_host(a.value(0)?);
            let field = |k: &str| n.get(k).and_then(Value::as_str).unwrap_or_default().to_owned();
            let (tag, title) = (field("tag"), field("title"));
            if tag.is_empty() || title.is_empty() {
                return Err(HostError::new("systemNotify needs { tag, title }"));
            }
            request(Request::SystemNotify(crate::alert::notification(&notify_as, &tag, title, field("body"))));
            Ok(HostValue::Null)
        })
        .function("withdrawSystemNotification", move |a| {
            request(Request::WithdrawSystemNotification(crate::alert::system_tag(&withdraw_as, a.string(0)?)));
            Ok(HostValue::Null)
        })
        .function("terminals", reader(reads.clone(), "terminals", |s| &s.terminals))
        .function("terminalRows", terminal_rows)
        .function("focused", reader(reads.clone(), "focused", |s| &s.focused))
        .function("layout", reader(reads.clone(), "layout", |s| &s.layout))
        .function("layoutOptions", reader(reads.clone(), "layoutOptions", |s| &s.layout_options))
        .function("layouts", |_| Ok(to_host(&json!(crate::window::layout_names()))))
        .function("commands", |_| {
            let list: Vec<Value> = crate::commands::COMMANDS
                .iter()
                .map(|c| {
                    let args: Vec<Value> = c.args.iter().map(|a| json!({ "name": a.name, "required": a.required })).collect();
                    json!({ "name": c.name, "args": args, "about": c.about })
                })
                .collect();
            Ok(to_host(&Value::Array(list)))
        })
        .function("window", reader(reads.clone(), "window", |s| &s.window))
        .function("theme", |_| Ok(to_host(&serde_json::to_value(&*crate::settings::theme()).unwrap_or(Value::Null))))
        .function("settings", |_| Ok(to_host(&serde_json::to_value(&*crate::settings::get()).unwrap_or(Value::Null))))
        .function("keys", |_| {
            let list: Vec<Value> = crate::keys::listing().into_iter().map(|(s, k, a)| json!({ "section": s, "keys": k, "action": a })).collect();
            Ok(to_host(&Value::Array(list)))
        })
        .function("openOverlay", move |a| {
            let mut spec = from_host(a.value(0)?);
            if spec.get("mod").is_none()
                && let Some(old) = spec.get("piece").cloned()
            {
                spec["mod"] = old;
            }
            if spec.get("mod").and_then(Value::as_str).is_none() && !spec.get("layout").is_some_and(Value::is_object) {
                return Err(HostError::new("openOverlay needs { mod: \"<folder>\" } or { layout: {...} }"));
            }
            let id = new_overlay_id();
            overlay(Request::OpenOverlay { id: id.clone(), spec });
            Ok(id.into())
        })
        .function("closeOverlay", |a| {
            request(Request::CloseOverlay { id: a.string(0)?.to_owned() });
            Ok(HostValue::Null)
        })
        .function("notify", move |a| {
            let id = new_overlay_id();
            let n = from_host(a.value(0)?);
            send(Request::OpenOverlay { id: id.clone(), spec: json!({ "kind": "toast", "notification": n }) });
            Ok(id.into())
        })
        .function("placement", {
            let float = props.get("float").and_then(Value::as_str).map(str::to_owned);
            let reads = reads.clone();
            move |_| Ok(float.as_ref().map_or(HostValue::Null, |id| read(&reads, "floats", |s| s.floats.get(id).unwrap_or(&Value::Null))))
        })
        .function("props", move |_| Ok(to_host(&props)))
        .function("shared", {
            let reads = reads.clone();
            move |a| {
                let k = a.string(0)?;
                if k == "herd.enabled" {
                    return Ok(HostValue::Bool(std::env::var_os("HERDR_HERD").is_some_and(|v| v == "1")));
                }
                record(&reads, &shared_key(k));
                Ok(with_shared(|s| s.values.get(k).map(to_host).unwrap_or(HostValue::Null)))
            }
        })
        .function("setShared", |a| {
            set_shared(a.string(0)?.to_owned(), from_host(a.value(1)?));
            Ok(HostValue::Null)
        })
        .cancellable_async_function("watchFolder", HostValue::Array(vec![]), |a| {
            let path = a.string(0)?.to_owned();
            let executor = if crate::wsl::active().is_some() {
                Some(herdr_shell::with_current_app(|cx| cx.background_executor().clone())
                    .ok_or_else(|| HostError::new("no app to watch folders"))?)
            } else {
                None
            };
            Ok(async move {
                let watch = crate::files::next_change(path);
                let result = match executor {
                    Some(executor) => executor.spawn(watch).await,
                    None => watch.await,
                };
                result.map(|v| to_host(&json!(v))).map_err(HostError::new)
            })
        })
        .async_function("nextCommand", move |_| {
            let rx = commands.clone();
            Ok(async move { rx.recv().await.map(HostValue::Str).map_err(|_| HostError::new("herdr-app is shutting down")) })
        })
        .async_function("nextSystemNotificationClick", move |_| {
            let rx = clicks.get_or_init(|| crate::alert::listen(&click_mod)).clone();
            Ok(async move {
                let tag = rx.recv().await.map_err(|_| HostError::new("herdr-app is shutting down"))?;
                Ok(HostObject::new().field("tag", tag).into())
            })
        });
    if settings_frame {
        module
            .function("unavailableLayoutOptions", reader(reads, "unavailableLayoutOptions", |s| &s.unavailable_layout_options))
            .declarations(settings_frame_declarations())
    } else {
        module.declarations(DECLARATIONS)
    }
}

fn remote_load_value(choices: crate::settings::ConnectionChoices) -> serde_json::Value {
    let entries: Vec<serde_json::Value> = choices.remotes.iter().map(|r| serde_json::to_value(r).unwrap()).collect();
    let remotes: Vec<serde_json::Value> = choices
        .remotes
        .iter()
        .filter_map(|r| match r {
            crate::settings::RemoteEntry::Ssh { name, host, port, user, key } => Some(json!({
                "name": name,
                "host": host,
                "port": port,
                "user": user,
                "key": key,
            })),
            crate::settings::RemoteEntry::Docker { .. } => None,
        })
        .collect();
    let docker_remotes: Vec<serde_json::Value> = choices
        .remotes
        .iter()
        .filter_map(|r| match r {
            crate::settings::RemoteEntry::Docker { .. } => Some(serde_json::to_value(r).unwrap()),
            crate::settings::RemoteEntry::Ssh { .. } => None,
        })
        .collect();
    let errors: Vec<serde_json::Value> = choices
        .remote_errors
        .into_iter()
        .map(|e| json!({"raw_name": e.raw_name, "detail": e.detail, "raw_value": e.raw_value}))
        .collect();
    json!({
        "remotes": remotes,
        "docker_remotes": docker_remotes,
        "entries": entries,
        "active_remote": choices.active_remote,
        "remote_errors": errors,
        "active_remote_error": choices.active_remote_error.map(|e| json!({"detail": e.detail, "raw_value": e.raw_value})),
    })
}

/// The runtime's base layer, themed from settings.json.
pub fn init(cx: &mut App) {
    herdr_shell::init(cx);
    apply_theme(cx);
}

/// Maps the theme onto the tokens mods read through `cx.theme().colors`.
pub fn apply_theme(cx: &mut App) {
    let t = crate::settings::theme();
    let g = |k: &str| t.get(k).cloned().unwrap_or_default();
    let palette = json!({
        "background": g("background"), "foreground": g("foreground"),
        "surface": g("surface"), "surface_foreground": g("foreground"),
        "primary": g("accent"), "primary_foreground": g("accent_foreground"),
        "secondary": g("raised"), "secondary_foreground": g("foreground"),
        "muted": g("raised"), "muted_foreground": g("muted"),
        "accent": g("hover"), "accent_foreground": g("foreground"),
        "destructive": g("blocked"), "destructive_foreground": g("background"),
        "border": g("border"), "input": g("input"), "ring": g("ring"),
        "selection": g("selection"),
    });
    match serde_json::from_value::<gpui_base::ColorTokens>(palette) {
        Ok(colors) => {
            let theme = gpui_base::Theme::global_mut(cx);
            theme.appearance = if crate::settings::get().dark { gpui_base::ThemeAppearance::Dark } else { gpui_base::ThemeAppearance::Light };
            theme.tokens.colors = colors;
        }
        Err(e) => tracing::error!("theme did not map onto mod tokens: {e}"),
    }
}

fn capabilities() -> Capabilities {
    capabilities_at(home(), app_dir(), false)
}

fn capabilities_at(home: PathBuf, app: PathBuf, read_mods: bool) -> Capabilities {
    let mut read_roots = vec![home];
    if crate::wsl::active().is_some() {
        read_roots.push(os_home());
    }
    if read_mods {
        read_roots.push(app.join("mods"));
    }
    Capabilities::new()
        .read_roots(read_roots)
        .write_roots([app])
        .execute(ExecuteGrant::Unrestricted)
        .network(NetworkGrant::Unrestricted)
        .storage(true)
        .clipboard_read(true)
        .clipboard_write(true)
}

/// Checks exercise shared state in memory, without reading or writing the person's
/// file. A check still loads the mod for real, so mods are told (`herdr.checking()`)
/// and its exec and write side effects warn.
pub fn install_check_policy() {
    CHECKING.with(|c| c.set(true));
    SHARED.with_borrow_mut(|slot| *slot = Some(SharedStore { values: Default::default(), path: app_dir().join("shared.json"), writable: false, writer: None }));
    install_policy();
}

/// What mods may touch, and the `herdr` module they import.
pub fn install_policy() -> async_channel::Receiver<Request> {
    herdr_shell::policy::update_default(|p| {
        p.with_capabilities(capabilities())
            .with_host_module(module(Instance { name: String::new(), props: Value::Null }, 0, None))
            .expect("herdr module is valid")
    });
    let (tx, rx) = async_channel::unbounded();
    {
        let mut pending = PENDING_REQUESTS.lock().unwrap();
        let _ = REQUESTS.set(tx.clone());
        for r in pending.drain(..) {
            let _ = tx.try_send(r);
        }
    }
    rx
}

/// Gives the next mod copy to load a policy of its own: its `herdr` module
/// (its props, its identity) and its localStorage file. The shell hands every
/// view a copy of the default, so each copy needs a fresh policy for its host
/// module. Persistent storage is shared by path.
/// Readies the next load of `inst`; returns the copy's number (for commands).
pub fn prepare_load(inst: &Instance, project: Option<String>) -> u64 {
    let (copy, policy) = mod_policy(inst, project);
    herdr_shell::policy::set_default(policy);
    copy
}

fn mod_policy(inst: &Instance, project: Option<String>) -> (u64, herdr_shell::policy::Policy) {
    let copy = COPY_SEQ.with(|s| {
        s.set(s.get() + 1);
        s.get()
    });
    let path = mod_store_path(&app_dir(), inst);
    let _ = std::fs::create_dir_all(path.parent().unwrap());
    let policy = herdr_shell::policy::Policy::new()
        .with_application(inst.key())
        // The shipped palette reads manifests even when the app home is outside the login home.
        .with_capabilities(capabilities_at(home(), app_dir(), inst.name == "frame-palette"))
        .with_shared_storage_path(path)
        .with_host_module(module(inst.clone(), copy, project))
        .expect("herdr module is valid");
    (copy, policy)
}

fn mod_store_path(home: &Path, inst: &Instance) -> PathBuf {
    let file = if inst.props.is_null() {
        "store.json".to_owned()
    } else {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        inst.props.to_string().hash(&mut h);
        format!("store-{:016x}.json", h.finish())
    };
    home.join("data").join(&inst.name).join(file)
}

pub fn handle_link(
    name: &str,
    dir: &Path,
    click: &Value,
    window: &mut gpui::Window,
    cx: &mut App,
) -> impl std::future::Future<Output = anyhow::Result<String>> + use<> {
    use std::{future::{Future, poll_fn}, pin::pin, task::Poll};
    let (_, policy) = mod_policy(&Instance { name: name.to_owned(), props: Value::Null }, None);
    let call = herdr_shell::ShellRuntime::call_module(dir, "link.js", "handleLink", click, Rc::new(policy), window, cx);
    let timeout = cx.background_executor().timer(Duration::from_secs(30));
    async move {
        let mut call = pin!(call);
        let mut timeout = pin!(timeout);
        poll_fn(|cx| {
            if let Poll::Ready(result) = call.as_mut().poll(cx) {
                return Poll::Ready(result);
            }
            timeout.as_mut().poll(cx).map(|()| Err(anyhow::anyhow!("The link handler did not answer within 30 seconds.")))
        }).await
    }
}

pub fn check_link_mod(dir: &Path) -> anyhow::Result<bool> {
    let has_link = dir.join("link.js").is_file();
    let standalone = has_link && !dir.join("main.js").is_file();
    let source = std::fs::read_to_string(dir.join("mod.json"));
    let rules = parse_link_rules(&source, standalone).map_err(anyhow::Error::msg)?;
    anyhow::ensure!(rules.is_empty() || has_link, "mod.json declares link_handlers but link.js is missing");
    let handles_links = standalone || !rules.is_empty();
    if handles_links {
        herdr_shell::ShellRuntime::check_module(dir, "link.js", "handleLink")?;
    }
    Ok(handles_links)
}

fn picked_files(paths: Option<Vec<PathBuf>>) -> herdr_shell::HostResult {
    let Some(paths) = paths.filter(|paths| !paths.is_empty()) else {
        return Ok(HostValue::Null);
    };
    paths.into_iter().map(|path| {
        path.into_os_string().into_string().map(HostValue::Str)
            .map_err(|_| HostError::new("a selected file path is not valid UTF-8"))
    }).collect::<Result<Vec<_>, _>>().map(HostValue::Array)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wsl_host_exec_preserves_explicit_cwd_and_guest_output_bytes() {
        let cwd = Path::new(r"C:\Users\Alice Smith\repo");
        let command = wsl_host_command(&["-e".into(), "pwd".into()], Some(cwd.to_str().unwrap())).unwrap();
        assert_eq!(command.get_current_dir(), Some(cwd));
        assert_eq!(exec_output(b"a\0b\r\n", false), "a\0b\r\n");
        let list: Vec<u8> = "Ubuntu\r\n".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(exec_output(&list, true), "Ubuntu\n");
    }

    #[test]
    fn link_check_requires_the_named_export_without_running_the_module() {
        let dir = crate::test_tmp().join(format!("herdr-link-export-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let entry = dir.join("link.js");
        std::fs::write(&entry, "export default function handleLink() {}").unwrap();
        let error = check_link_mod(&dir).unwrap_err().to_string();
        assert!(error.contains("handleLink"), "{error}");

        std::fs::write(dir.join("implementation.js"), r#"
            throw new Error("dependency ran");
            export function open() { throw new Error("handler ran"); }
        "#).unwrap();
        std::fs::write(&entry, r#"
            throw new Error("module ran");
            export { open as handleLink } from "./implementation.js";
        "#).unwrap();
        assert!(check_link_mod(&dir).unwrap());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn scan_and_check_reject_a_broken_manifest_when_the_mod_handles_links() {
        let root = std::env::temp_dir().join(format!("herdr-link-manifest-{}", std::process::id()));
        let dir = root.join("example");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("main.js"), "export default class {}").unwrap();
        std::fs::write(dir.join("mod.json"), r#"{"place":"none",}"#).unwrap();

        let views = scan_dir(&root, "", &BTreeMap::new());
        assert!(!check_link_mod(&dir).unwrap(), "a plain view still runs the normal view check");
        assert!(views["example"].manifest_error.is_none());

        std::fs::write(dir.join("link.js"), "export function helper() {}").unwrap();
        assert!(!check_link_mod(&dir).unwrap(), "a view with an ordinary helper still uses the view check");
        let helpers = scan_dir(&root, "", &views);
        assert!(helpers["example"].manifest_error.is_none());

        let manifest = dir.join("mod.json");
        std::fs::write(&manifest, r#"{"link_handlers":[{"kind":"url","pattern":"^http://localhost:"}]}"#).unwrap();
        assert!(check_link_mod(&dir).unwrap_err().to_string().contains("handleLink"));

        std::fs::remove_file(dir.join("main.js")).unwrap();
        std::fs::write(&manifest, r#"{"place":"none",}"#).unwrap();
        let error = check_link_mod(&dir).unwrap_err().to_string();
        assert!(error.starts_with("mod.json:"), "{error}");
        let links = scan_dir(&root, "", &views);
        assert_eq!(links["example"].manifest_error.as_deref(), Some(error.as_str()));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_nonobject_link_manifest_is_rejected_and_keeps_working_rules() {
        let root = std::env::temp_dir().join(format!("herdr-link-manifest-object-{}", std::process::id()));
        let dir = root.join("example");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("link.js"), "export function handleLink() {}").unwrap();
        let manifest = dir.join("mod.json");
        std::fs::write(&manifest, r#"{"link_handlers":[{"kind":"url","pattern":"^http://localhost:"}]}"#).unwrap();
        let original = scan_dir(&root, "", &BTreeMap::new());
        assert_eq!(original["example"].link_rules.len(), 1);

        for invalid in ["[]", "null", "\"rules\"", "7", "false"] {
            std::fs::write(&manifest, invalid).unwrap();
            let error = "mod.json: expected a top-level object";
            assert_eq!(check_link_mod(&dir).unwrap_err().to_string(), error);
            let found = scan_dir(&root, "", &original);
            assert_eq!(found["example"].manifest_error.as_deref(), Some(error));
            assert!(Rc::ptr_eq(&found["example"].link_rules, &original["example"].link_rules));
        }

        std::fs::write(&manifest, "{}").unwrap();
        assert!(check_link_mod(&dir).unwrap());
        let found = scan_dir(&root, "", &original);
        assert!(found["example"].link_rules.is_empty());
        assert!(found["example"].manifest_error.is_none());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_input_selection_uses_the_theme_selection_colour() {
        let mut tokens = gpui_base::SemanticThemeTokens::default();
        tokens.colors.accent = gpui::hsla(0.1, 0.5, 0.5, 1.0);
        tokens.colors.selection = gpui::hsla(0.6, 0.5, 0.5, 0.3);

        let style = gpui_base::input::InputEditorStyle::default().resolved(&tokens);

        assert_eq!(style.selection, tokens.colors.selection);
    }

    #[test]
    fn remote_preview_falls_back_when_the_shell_reader_is_unavailable() {
        let path = r"C:\test/a [b]'é.txt";
        for shell in [
            Ok((126, vec![], vec![])),
            Ok((127, vec![], vec![])),
            Err("cannot start sh: program not found".into()),
        ] {
            let mut commands = [
                ("sh", shell),
                ("powershell.exe", Ok((0, b"preview".to_vec(), vec![]))),
            ].into_iter();
            let text = read_remote_with(path, |command, args| {
                let (expected, result) = commands.next().expect("unexpected remote command");
                assert_eq!(command, expected);
                match command {
                    "sh" => assert_eq!(args[3], path),
                    "powershell.exe" => {
                        assert_eq!(&args[..2], ["-NoProfile", "-Command"]);
                        assert!(args[2].contains(r"$path = 'C:\test\a [b]''é.txt'"));
                    }
                    _ => unreachable!(),
                }
                result
            }).unwrap();
            assert_eq!(text.as_deref(), Some("preview"));
            assert!(commands.next().is_none());
        }
    }

    #[test]
    fn remote_preview_returns_shell_reads_misses_and_transport_errors() {
        let long_path = format!("C:/test/{}/{}/README.md", "a".repeat(150), "b".repeat(150));
        for (path, shell, expected) in [
            ("/c/test/README.md", Ok((0, b"preview".to_vec(), vec![])), Ok(Some("preview".into()))),
            (&long_path, Ok((0, b"preview".to_vec(), vec![])), Ok(Some("preview".into()))),
            ("/test/README.md", Ok((1, vec![], vec![])), Ok(None)),
            ("/test/README.md", Err("sh took longer than 30 s".into()), Err("sh took longer than 30 s".into())),
        ] {
            let mut reply = Some(shell);
            let actual = read_remote_with(path, |command, args| {
                assert_eq!(command, "sh");
                assert_eq!(args[3], path);
                reply.take().expect("unexpected retry")
            });
            assert_eq!(actual, expected);
        }
    }

    #[test]
    #[cfg(unix)]
    fn remote_preview_confirms_only_windows_shell_misses() {
        for (os, expected) in [("Windows_NT", Some("preview")), ("Linux", None)] {
            let path = r"C:\test\don't.md";
            let actual = read_remote_with(path, |command, args| {
                if command == "sh" {
                    let output = std::process::Command::new("sh")
                        .args(args)
                        .env("OS", os)
                        .output()
                        .unwrap();
                    return Ok((output.status.code().unwrap(), output.stdout, output.stderr));
                }
                assert_eq!(command, "powershell.exe");
                assert!(args[2].contains(r"$path = 'C:\test\don''t.md'"));
                Ok((0, b"preview".to_vec(), vec![]))
            }).unwrap();
            assert_eq!(actual.as_deref(), expected);
        }
    }

    #[test]
    fn remote_preview_guards_windows_pipe_paths_before_metadata_checks() {
        for path in [
            r"\\.\pipe\preview",
            r"//localhost/pipe/preview",
            r"\\..\localhost\pipe\preview",
            r"//../localhost/pipe/preview",
            r"\\localhost\\IPC$\preview",
            r"\\localhost\c$\..\pipe\preview",
            r"\\.\C:\..\pipe\preview",
            r"\\.\UNC\localhost\c$\..\pipe\preview",
            r"\\?\UNC\localhost\.\pipe\preview",
            r"FileSystem::\\?\GLOBALROOT\Device\NamedPipe\preview",
            r"FileSystem::FileSystem::\\.\pipe\preview",
            r"Microsoft.PowerShell.Core\FileSystem::FileSystem::\\.\pipe\preview",
            r"\\localhost\pipe\{preview,preview}",
            r"\??\pipe\preview",
        ] {
            let actual = read_remote_with(path, |command, args| {
                assert_eq!(command, "sh");
                assert_eq!(args.len(), 2);
                Ok((1, vec![], vec![]))
            });
            assert_eq!(actual, Ok(None), "{path}");
        }
        for path in [r"C:\pipe\file", r"\\server\share\folder\..\pipe\file", r"\\?\C:\pipe\file", r"\\?\UNC\server\share\file"] {
            assert!(windows_preview_path_allowed(path), "{path}");
        }
    }

    #[test]
    fn picked_files_keep_the_pickers_order_and_cancel_is_null() {
        let picked = picked_files(Some(vec!["/b/2.txt".into(), "/a/1.txt".into()])).unwrap();
        assert_eq!(from_host(&picked), json!(["/b/2.txt", "/a/1.txt"]));
        assert_eq!(picked_files(None).unwrap(), HostValue::Null);
        assert_eq!(picked_files(Some(vec![])).unwrap(), HostValue::Null);
    }

    #[cfg(unix)]
    #[test]
    fn picked_files_rejects_a_path_that_would_name_a_different_file_after_conversion() {
        use std::os::unix::ffi::OsStringExt;

        let exact = "/a/bad-\u{fffd}.txt";
        let invalid = std::ffi::OsString::from_vec(b"/a/bad-\xff.txt".to_vec());
        let picked = picked_files(Some(vec![exact.into()])).unwrap();
        assert_eq!(from_host(&picked), json!([exact]));
        assert!(picked_files(Some(vec![exact.into(), invalid.into()])).is_err());
    }

    #[test]
    fn exec_timeout_defaults_caps_and_rejects_invalid_values() {
        assert_eq!(exec_limit(None).unwrap(), EXEC_LIMIT);
        assert_eq!(exec_limit(Some(&HostObject::new().field("timeout", HostValue::Null).into())).unwrap(), EXEC_LIMIT);
        let options = |ms| HostObject::new().field("timeout", ms).into();
        assert_eq!(exec_limit(Some(&options(1250.0))).unwrap(), Duration::from_millis(1250));
        assert_eq!(exec_limit(Some(&options(900_000.0))).unwrap(), EXEC_MAX);
        for ms in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert!(exec_limit(Some(&options(ms))).is_err());
        }
        assert!(exec_limit(Some(&HostObject::new().field("timeout", "30").into())).is_err());
    }

    #[test]
    fn hc_runs_the_core_the_app_uses_even_without_an_hc_link() {
        const CHILD: &str = "HERDR_TEST_HC_IS_THE_CORE";
        if std::env::var_os(CHILD).is_none() {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "mods::tests::hc_runs_the_core_the_app_uses_even_without_an_hc_link", "--nocapture"])
                .env(CHILD, "1").output().unwrap();
            assert!(output.status.success(), "{}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
            return;
        }
        let dir = std::env::temp_dir().join(format!("herdr-hc-is-the-core-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        #[cfg(unix)]
        let core = {
            use std::os::unix::fs::PermissionsExt;
            let core = dir.join("herdr-core");
            std::fs::write(&core, "#!/bin/sh\necho \"the chosen core: $*\"\n").unwrap();
            std::fs::set_permissions(&core, std::fs::Permissions::from_mode(0o755)).unwrap();
            core
        };
        #[cfg(windows)]
        let core = {
            let core = dir.join("herdr-core.cmd");
            std::fs::write(&core, "@echo the chosen core: %*\r\n").unwrap();
            core
        };
        crate::core_bin::use_core(core);
        let (code, stdout, stderr) = run_blocking("hc", &["ls".into()], None, Duration::from_secs(5)).unwrap();
        assert_eq!((code, stdout.trim()), (0, "the chosen core: ls"), "{stderr}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn exec_uses_the_requested_deadline_and_reports_it() {
        let args = ["-c".into(), "sleep 0.15; printf done".into()];
        let error = run_blocking("sh", &args, None, Duration::from_millis(30)).unwrap_err();
        assert!(error.contains("0.03 s"), "{error}");
        let (code, stdout, _) = run_blocking("sh", &args, None, Duration::from_secs(2)).unwrap();
        assert_eq!((code, stdout.as_str()), (0, "done"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn exec_keeps_a_background_job_running() {
        const CHILD: &str = "HERDR_TEST_BACKGROUND_EXEC";
        if std::env::var_os(CHILD).is_some() {
            let args = ["--noprofile", "--norc", "-ic", "printf ready"].map(String::from);
            let (code, stdout, stderr) = run_blocking("/bin/bash", &args, None, Duration::from_secs(2)).unwrap();
            assert_eq!((code, stdout.as_str()), (0, "ready"), "{stderr}");
            return;
        }

        // util-linux `script` gives Bash a real controlling PTY; some desktops don't have it.
        if std::process::Command::new("script").arg("--version").output().is_err() {
            eprintln!("skipped: util-linux script is not installed");
            return;
        }
        // Give Bash a real controlling PTY and run the test in a background job.
        let output = std::process::Command::new("timeout")
            .args([
                "15s",
                "script",
                "-qec",
                r#"exec /bin/bash --noprofile --norc -mc '
                    "$HERDR_TEST_BINARY" --exact mods::tests::exec_keeps_a_background_job_running &
                    child=$!
                    wait "$child"
                    status=$?
                    if [ "$status" -ne 0 ]; then
                        jobs -l
                        kill -KILL -- "-$child" 2>/dev/null || :
                    fi
                    exit "$status"
                '"#,
                "/dev/null",
            ])
            .env(CHILD, "1")
            .env("HERDR_TEST_BINARY", std::env::current_exe().unwrap())
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(output.status.success(), "background job: {}\n{}{}", output.status, String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    }

    #[cfg(unix)]
    #[gpui::test]
    async fn exec_returns_real_output_and_errors_under_the_test_scheduler(_cx: &mut gpui::TestAppContext) {
        let result = exec_future("sh".into(), vec!["-c".into(), "printf out; printf err >&2; exit 7".into()], None, None, EXEC_LIMIT).await.unwrap();
        assert!(matches!(result.get("code"), Some(HostValue::Number(7.0))));
        assert!(matches!(result.get("stdout"), Some(HostValue::Str(s)) if s == "out"));
        assert!(matches!(result.get("stderr"), Some(HostValue::Str(s)) if s == "err"));
        assert!(exec_future("herdr_test_missing_command_638".into(), vec![], None, None, EXEC_LIMIT).await.is_err());
        let error = exec_future("sh".into(), vec!["-c".into(), "sleep 0.15; printf late".into()], None, None, Duration::from_millis(30)).await.unwrap_err();
        assert!(error.to_string().contains("0.03 s"), "{error}");
    }

    #[test]
    fn live_reads_ignore_unread_inputs_and_keep_pending_changes() {
        let mut revisions = HashMap::new();
        let mut list = LiveReads::default();
        let mut chrome = LiveReads::default();
        list.record("agents", &revisions);
        chrome.record("layout", &revisions);
        revisions.insert("terminals".into(), 1);
        assert!(!list.changed(&revisions));
        assert!(!chrome.changed(&revisions));
        revisions.insert("agents".into(), 1);
        // A callback reading the new snapshot must not swallow a pending redraw.
        list.record("agents", &revisions);
        assert!(list.changed(&revisions));
        assert!(!chrome.changed(&revisions));
        assert!(!list.changed(&revisions));
        // Dependencies first read by a child or a callback remain subscribed.
        list.record("focused", &revisions);
        revisions.insert("focused".into(), 1);
        assert!(list.changed(&revisions));
    }

    #[test]
    fn a_shared_value_redraws_only_the_copies_that_read_it() {
        let root = if cfg!(target_os = "linux") { crate::test_tmp() } else { std::env::temp_dir() };
        let dir = root.join(format!("herdr-shared-reads-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let _ = std::fs::remove_file(dir.join("shared.json"));
        let shared_path = dir.join("shared.json");
        std::thread::spawn(move || {
            SHARED.with_borrow_mut(|s| *s = Some(SharedStore::load(shared_path)));
            let (theme, list) = (Rc::new(RefCell::new(LiveReads::default())), Rc::new(RefCell::new(LiveReads::default())));
            LIVE_READS.with_borrow_mut(|copies| {
                copies.insert(1, Rc::downgrade(&theme));
                copies.insert(2, Rc::downgrade(&list));
            });
            record(&theme, &shared_key("test.theme"));
            record(&list, &shared_key("test.sort"));
            set_shared("test.theme".into(), json!("light"));
            set_shared("test.sort".into(), json!("size"));
            assert!(snapshot_changed(1) && snapshot_changed(2));
            set_shared("test.sort".into(), json!("name"));
            assert!(!snapshot_changed(1), "a key it never read");
            assert!(snapshot_changed(2));
            set_shared("test.sort".into(), json!("name"));
            assert!(!snapshot_changed(2), "the same value is no change");
            set_shared("test.theme".into(), json!("dark"));
            assert!(snapshot_changed(1));
            assert!(!snapshot_changed(2));
            finish_shared();
        }).join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn selection_snapshots_survive_core_refresh() {
        std::thread::spawn(|| {
            let list = json!([{"address":"t1"}, {"address":"t2"}]);
            publish_terminals(list.clone());
            let selection = json!({"start":{"row":5,"col":2},"end":{"row":1,"col":8}});
            publish_selection("t1", selection.clone());
            publish_terminals(list);
            SNAPSHOT.with_borrow(|s| {
                assert_eq!(s.terminals[0]["selection"], selection);
                assert_eq!(s.terminals[1]["selection"], Value::Null);
            });
            publish_selection("t1", Value::Null);
            SNAPSHOT.with_borrow(|s| assert_eq!(s.terminals[0]["selection"], Value::Null));
        }).join().unwrap();
    }

    #[test]
    fn panes_expose_program_background_without_a_window_scope() {
        std::thread::spawn(|| {
            publish_panes(json!([{"pane":"p1"}, {"pane":"p2"}]));
            assert!(publish_pane_program_background("p1", Some(crate::vt::Rgb(24, 87, 149))));
            let panes = read(&RefCell::new(LiveReads::default()), "panes", |s| &s.panes);
            assert_eq!(panes, to_host(&json!([
                {"pane":"p1", "program_background":"#185795"},
                {"pane":"p2", "program_background":null},
            ])));
        }).join().unwrap();
    }

    #[test]
    fn equal_snapshots_do_not_refresh_readers() {
        std::thread::spawn(|| {
            let reads = Rc::new(RefCell::new(LiveReads::default()));
            LIVE_READS.with_borrow_mut(|copies| { copies.insert(1, Rc::downgrade(&reads)); });
            read(&reads, "agents", |s| &s.agents);
            assert!(!snapshot_changed(1));
            assert!(!publish_agents(json!([])));
            assert!(!snapshot_changed(1));
            assert!(publish_terminals(json!([{"address":"t1"}])));
            assert!(!snapshot_changed(1));
            assert!(publish_agents(json!([{"address":"t1","status":"working"}])));
            assert!(snapshot_changed(1));
            assert!(!snapshot_changed(1));
            assert!(!publish_agents(json!([{"address":"t1","status":"working"}])));
            assert!(!snapshot_changed(1));
            drop(reads);
            assert!(!snapshot_changed(1));
        }).join().unwrap();
    }

    #[test]
    fn loading_copies_reclaims_closed_command_channels_without_dispatch() {
        std::thread::spawn(|| {
            let inst = Instance { name: "test".into(), props: Value::Null };
            let live = module(inst.clone(), 1, None);
            for copy in 2..102 {
                drop(module(inst.clone(), copy, None));
                COMMANDS.with_borrow(|commands| assert!(commands.len() <= 2));
            }
            drop(live);
            let last = module(inst, 102, None);
            COMMANDS.with_borrow(|commands| assert_eq!(commands.len(), 1));
            drop(last);
        }).join().unwrap();
    }

    #[test]
    fn keyboard_focus_is_opt_in_and_commands_only_reach_the_shown_copy() {
        for metadata in [json!({}), json!({"focusable": false})] {
            assert!(!serde_json::from_value::<Hint>(metadata).unwrap().focusable);
        }
        assert!(serde_json::from_value::<Hint>(json!({"focusable": true})).unwrap().focusable);

        let (first_tx, first) = async_channel::unbounded();
        let (second_tx, second) = async_channel::unbounded();
        let (hidden_tx, hidden) = async_channel::unbounded();
        COMMANDS.with_borrow_mut(|c| *c = vec![
            (1, "same-mod".into(), first_tx),
            (2, "same-mod".into(), second_tx),
            (3, "same-mod".into(), hidden_tx),
        ]);
        set_shown_copies([1, 2].into());
        assert!(send_command_to(2, "focus"));
        assert_eq!(second.try_recv().unwrap(), "focus");
        assert!(first.is_empty());
        assert!(hidden.is_empty());
        assert!(!send_command_to(3, "focus"));
        assert!(!send_command_to(99, "focus"));
        // Existing mod key bindings still broadcast to every shown copy.
        assert!(send_command("same-mod", "existing-key"));
        assert_eq!(first.try_recv().unwrap(), "existing-key");
        assert_eq!(second.try_recv().unwrap(), "existing-key");
        assert!(hidden.is_empty());
        COMMANDS.with_borrow_mut(Vec::clear);
        set_shown_copies(Default::default());
    }

    #[cfg(unix)]
    #[test]
    fn known_agents_uses_snapshot_and_refreshes_changed_commands() {
        let snapshot = vec![json!({"key": "claude", "run": ["herdr_issue57_not_installed"]})];
        let first = std::thread::spawn(move || known_agents(None, snapshot)).join().unwrap().unwrap();
        assert_eq!(first[0]["run"], json!(["herdr_issue57_not_installed"]));
        assert_eq!(first[0]["installed"], false);
        let snapshot = vec![json!({"key": "claude", "run": ["printf"]}), json!({"key": "claude-alt", "run": ["printf"]})];
        let next = std::thread::spawn(move || known_agents(None, snapshot)).join().unwrap().unwrap();
        assert_eq!(next.as_array().unwrap().len(), 2);
        assert_eq!(next[0]["installed"], true);
        assert_eq!(next[1]["key"], "claude-alt");
        assert_eq!(next[1]["installed"], true);
    }

    #[test]
    fn shared_bursts_persist_only_complete_snapshots_and_finish_at_final_state() {
        let root = if cfg!(target_os = "linux") { crate::test_tmp() } else { std::env::temp_dir() };
        let dir = root.join(format!("herdr-shared-stress-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("shared.json");
        let reading = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let reader = {
            let path = path.clone();
            let reading = reading.clone();
            std::thread::spawn(move || {
                while reading.load(std::sync::atomic::Ordering::Relaxed) {
                    match std::fs::read(&path) {
                        Ok(bytes) => { serde_json::from_slice::<Value>(&bytes).unwrap(); }
                        // Windows refuses to open a file while a rename replaces it. The reader
                        // got no bytes, so that is not a torn snapshot.
                        Err(e) if cfg!(windows) && e.kind() == std::io::ErrorKind::PermissionDenied => {}
                        Err(e) => assert_eq!(e.kind(), std::io::ErrorKind::NotFound),
                    }
                    std::thread::yield_now();
                }
            })
        };
        let expected = std::thread::spawn(move || {
            SHARED.with_borrow_mut(|s| *s = Some(SharedStore::load(path)));
            for i in 0..2000 {
                set_shared("changing".into(), json!("x".repeat(if i % 2 == 0 { 16000 } else { 3 })));
                set_shared("revision".into(), json!(i));
            }
            set_shared("final".into(), json!(true));
            finish_shared();
            with_shared(|s| s.values.clone())
        }).join().unwrap();
        reading.store(false, std::sync::atomic::Ordering::Relaxed);
        reader.join().unwrap();
        let actual: serde_json::Map<String, Value> = serde_json::from_slice(&std::fs::read(dir.join("shared.json")).unwrap()).unwrap();
        assert_eq!(actual, expected);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn corrupt_shared_file_is_kept_before_starting_empty() {
        let root = if cfg!(target_os = "linux") { crate::test_tmp() } else { std::env::temp_dir() };
        let dir = root.join(format!("herdr-shared-corrupt-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("shared.json");
        let corrupt = b"{\"kept\":true} old snapshot tail";
        std::fs::write(&path, corrupt).unwrap();
        let store = SharedStore::load(path.clone());
        assert!(store.values.is_empty());
        assert!(store.writable);
        assert!(!path.exists());
        let backup = std::fs::read_dir(&dir).unwrap().next().unwrap().unwrap().path();
        assert!(backup.file_name().unwrap().to_string_lossy().starts_with("shared.json.corrupt-"));
        assert_eq!(std::fs::read(&backup).unwrap(), corrupt);
        crate::persist::write_atomic(&path, "{}").unwrap();
        assert_eq!(std::fs::read(backup).unwrap(), corrupt);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn navigation_follows_mod_order() {
        let available = || vec!["t1".into(), "t2".into(), "t3".into()];
        AGENT_ORDER.with(|s| s.borrow_mut().clear());
        assert_eq!(agent_order(available()), available());
        AGENT_ORDER.with(|s| *s.borrow_mut() = vec!["t3".into(), "gone".into(), "t1".into(), "t3".into()]);
        assert_eq!(agent_order(available()), vec!["t3", "t1", "t2"]);
        assert!(agent_order(Vec::new()).is_empty());
        AGENT_ORDER.with(|s| *s.borrow_mut() = vec!["t2".into(), "t1".into(), "t3".into()]);
        assert_eq!(agent_order(available()), vec!["t2", "t1", "t3"]);
        AGENT_ORDER.with(|s| s.borrow_mut().clear());
    }

    #[test]
    fn an_added_file_makes_a_shipped_mod_edited() {
        let dir = std::env::temp_dir().join(format!("herdr-app-shipped-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("icons")).unwrap();
        std::fs::write(dir.join("main.js"), "a").unwrap();
        std::fs::write(dir.join("icons/x.svg"), "b").unwrap();
        let files: Files = [("main.js".to_owned(), fingerprint(b"a")), ("icons/x.svg".to_owned(), fingerprint(b"b"))].into();
        assert!(as_shipped(&dir, &files));
        std::fs::write(dir.join("gpui-kit.d.ts"), "generated").unwrap();
        std::fs::write(dir.join("jsconfig.json"), "generated").unwrap();
        assert!(as_shipped(&dir, &files));
        std::fs::write(dir.join(".DS_Store"), "finder").unwrap();
        std::fs::create_dir(dir.join(".vscode")).unwrap();
        std::fs::write(dir.join(".vscode/settings.json"), "{}").unwrap();
        assert!(as_shipped(&dir, &files));
        std::fs::write(dir.join("mine.js"), "c").unwrap();
        assert!(!as_shipped(&dir, &files));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn cloned_mods_rewrite_assets_and_self_overlays_and_reject_nonobject_metadata() {
        let root = std::env::temp_dir().join(format!("herdr-mod-clone-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("original")).unwrap();
        std::fs::write(root.join("original/mod.json"), "{}").unwrap();
        std::fs::write(root.join("original/main.js"), r#"const ASSETS = "mods/original"; const icon = 'mods/original/icon.svg'; openOverlay({ mod: "original" });"#).unwrap();
        std::fs::write(root.join("original/icon.svg"), "<svg/>").unwrap();
        clone_mod_at(&root, "original", "copy").unwrap();
        let text = std::fs::read_to_string(root.join("copy/main.js")).unwrap();
        assert!(text.contains("\"mods/copy\"") && text.contains("'mods/copy/icon.svg'") && text.contains("mod: \"copy\""));
        assert_eq!(std::fs::read_to_string(root.join("copy/icon.svg")).unwrap(), "<svg/>");
        assert!(clone_mod_at(&root, "original", "copy").is_err());
        for invalid in ["[]", "42", "true", "null", "\"text\""] {
            std::fs::write(root.join("original/mod.json"), invalid).unwrap();
            assert!(clone_mod_at(&root, "original", "bad").is_err());
            assert!(!root.join("bad").exists());
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn layout_formatting_is_not_an_edit_and_rescued_clicks_still_apply() {
        use crate::layout::{Node, Size};
        use crate::layout_sync::State;
        let root = std::env::temp_dir().join(format!("herdr-layout-click-rescue-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("layouts");
        std::fs::create_dir_all(dir.join(".state")).unwrap();
        std::fs::create_dir_all(dir.join(".base")).unwrap();
        let shipped = r#"{"id":"root","type":"block","content":{"mod":"files"},"size":{"px":360}}"#;
        // No record: formatting, BOM and whole-number floats are not edits.
        std::fs::write(dir.join("main.json"), "\u{feff}{\r\n \"type\":\"block\", \"id\":\"root\", \"size\":{\"px\":360.0}, \"content\":{\"mod\":\"files\"}}").unwrap();
        sync_layouts(&root, &[("main", shipped)]).unwrap();
        assert!(!dir.join("main-edited.json").exists());
        assert!(!dir.join(".base").exists());
        let mut file: Node = serde_json::from_str(shipped).unwrap();
        file.size = Some(Size::Px { px: 400.0 });
        std::fs::write(dir.join("main.json"), crate::layout_sync::text_of(&file)).unwrap();
        let path = root.join("settings.json");
        std::fs::write(&path, r#"{"layouts":{"main":{"compact":true},"main-edited":{"keep":false}},"extra":17}"#).unwrap();
        let mut shown = file.clone();
        shown.size = Some(Size::Px { px: 500.0 });
        let mut state = State::between(&file, &shown);
        state.file = serde_json::to_value(&file).ok();
        std::fs::write(dir.join(".state/main.json"), serde_json::to_string(&state).unwrap()).unwrap();
        sync_layouts(&root, &[("main", shipped)]).unwrap();
        let mut rescued: Node = serde_json::from_str(&std::fs::read_to_string(dir.join("main-edited-2.json")).unwrap()).unwrap();
        let mut clicks: State = serde_json::from_str(&std::fs::read_to_string(dir.join(".state/main-edited-2.json")).unwrap()).unwrap();
        clicks.forget_since_saved(&rescued);
        clicks.apply(&mut rescued);
        assert_eq!(rescued.size, Some(Size::Px { px: 500.0 }));
        let settings: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(settings, json!({"layouts":{"main":{"compact":true},"main-edited":{"keep":false},"main-edited-2":{"compact":true}},"extra":17}));

        std::fs::write(dir.join("main.json"), crate::layout_sync::text_of(&file)).unwrap();
        let oversized_copy = json!({"layouts":{"main":{"keep":"x".repeat(crate::mod_files::LIMIT as usize * 3 / 4)}}}).to_string();
        std::fs::write(&path, &oversized_copy).unwrap();
        sync_layouts(&root, &[("main", shipped)]).unwrap();
        assert!(dir.join("main-edited.json").exists());
        assert_eq!(std::fs::read_to_string(dir.join("main.json")).unwrap(), shipped);
        assert_eq!(std::fs::read_to_string(path).unwrap(), oversized_copy);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn oversized_legacy_stores_do_not_create_a_replacement() {
        let root = std::env::temp_dir().join(format!("herdr-legacy-store-size-{}", std::process::id()));
        std::fs::create_dir_all(root.join("data/tabs")).unwrap();
        let source = root.join("data/tabs/store.json");
        let destination = Instance { name: "sheet-tabs".into(), props: Value::Null };
        let path = mod_store_path(&root, &destination);
        let seed = || import_shipped_store(&root, "tabs", &destination, &[("panels", "panels")]);

        for data in [
            json!({"panels": "{}", "ignored": "x".repeat(8 * 1024 * 1024)}),
            json!({"panels": "\"".repeat(512 * 1024)}),
        ] {
            std::fs::write(&source, data.to_string()).unwrap();
            assert!(seed().is_err());
            assert!(!path.exists());
        }

        let at_limit = json!({"panels": "x".repeat(1024 * 1024 - 2)});
        std::fs::write(source, at_limit.to_string()).unwrap();
        seed().unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&std::fs::read(path).unwrap()).unwrap(), at_limit);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_untouched_preview_layout_is_upgraded_without_a_rescue_copy() {
        let root = std::env::temp_dir().join(format!("herdr-preview-layout-{}", std::process::id()));
        let dir = root.join("layouts");
        std::fs::create_dir_all(&dir).unwrap();
        let preview = r#"{"id":"root","type":"block","options":{"z":{"kind":"switch","label":"Z","default":false},"a":{"kind":"switch","label":"A","default":false}}}"#;
        let shipped = r#"{"id":"root","type":"block","padding":8}"#;
        let hash = layout_fingerprint(preview);
        assert_ne!(hash.sorted, hash.ordered);
        std::fs::write(dir.join("main.json"), preview).unwrap();
        std::fs::write(root.join("installed.json"), json!({"layout:main": {"json": hash.ordered}}).to_string()).unwrap();
        sync_layouts(&root, &[("main", shipped)]).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("main.json")).unwrap(), shipped);
        assert!(!dir.join("main-edited.json").exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_0_1_x_layout_is_kept_aside_quietly_not_rescued() {
        let root = std::env::temp_dir().join(format!("herdr-layout-0-1-x-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("layouts");
        std::fs::create_dir_all(&dir).unwrap();
        // 0.1.x wrote no record of what it installed.
        std::fs::write(dir.join("main.json"), r#"{"id":"root","type":"block","content":{"mod":"old"}}"#).unwrap();
        take_sync_notes();
        sync_layouts(&root, &[("main", r#"{"id":"root","type":"block","content":{"mod":"new"}}"#)]).unwrap();
        assert!(std::fs::read_to_string(dir.join("main.json")).unwrap().contains("new"));
        let aside = dir.join(format!("main.json.before-{}", env!("CARGO_PKG_VERSION")));
        assert!(std::fs::read_to_string(aside).unwrap().contains("old"));
        assert!(!dir.join("main-edited.json").exists());
        assert!(take_sync_notes().is_empty(), "no toast for a file nobody can say was edited");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn layouts_restore_preserve_edits_clicks_and_drop_only_untouched() {
        let root = std::env::temp_dir().join(format!("herdr-layout-sync-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("layouts");
        sync_layouts(&root, &[("a", "a1"), ("b", "b1"), ("c", "c1")]).unwrap();
        std::fs::create_dir_all(dir.join(".state")).unwrap();
        std::fs::write(dir.join(".state/a.json"), "clicks").unwrap();
        std::fs::write(dir.join("a.json"), "mine").unwrap();
        std::fs::write(dir.join("b.json"), "kept").unwrap();
        sync_layouts(&root, &[("a", "a2")]).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("a.json")).unwrap(), "a2");
        assert_eq!(std::fs::read_to_string(dir.join("a-edited.json")).unwrap(), "mine");
        assert_eq!(std::fs::read_to_string(dir.join("b.json")).unwrap(), "kept");
        assert!(!dir.join("c.json").exists());
        assert_eq!(std::fs::read_to_string(dir.join(".state/a.json")).unwrap(), "clicks");
        std::fs::write(dir.join("a.json"), "again").unwrap();
        sync_layouts(&root, &[("a", "a2")]).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("a-edited-2.json")).unwrap(), "again");
        assert_eq!(std::fs::read_to_string(dir.join("a-edited.json")).unwrap(), "mine");
        std::fs::remove_file(dir.join("a.json")).unwrap();
        sync_layouts(&root, &[("a", "a3")]).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("a.json")).unwrap(), "a3");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn default_mods_restore_shipped_and_move_edits_to_clones() {
        let root = std::env::temp_dir().join(format!("herdr-app-sync-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (mods, record) = (root.join("mods"), root.join("installed.json"));
        let read = |p: &str| std::fs::read_to_string(mods.join(p)).unwrap_or_default();

        let v1: &[(&str, &[u8])] = &[("a/main.js", b"a1"), ("a/old.js", b"x"), ("b/main.js", b"b1"), ("c/main.js", b"c1")];
        sync_defaults(&mods, &record, v1).unwrap();
        assert_eq!(read("a/main.js"), "a1");
        let before = std::fs::metadata(mods.join("a/main.js")).unwrap().modified().unwrap();
        sync_defaults(&mods, &record, v1).unwrap();
        assert_eq!(std::fs::metadata(mods.join("a/main.js")).unwrap().modified().unwrap(), before, "untouched mods are not rewritten");

        std::fs::write(mods.join("b/main.js"), "mine").unwrap();
        std::fs::remove_dir_all(mods.join("c")).unwrap();
        let v2: &[(&str, &[u8])] = &[("a/main.js", b"a2"), ("b/main.js", b"b2"), ("c/main.js", b"c2")];
        sync_defaults(&mods, &record, v2).unwrap();
        assert_eq!(read("a/main.js"), "a2", "untouched mods update");
        assert!(!mods.join("a/old.js").exists(), "files the update dropped go");
        assert_eq!(read("b/main.js"), "b2", "edited mods are restored");
        assert_eq!(read("b-edited/main.js"), "mine", "edits become a clone");
        assert_eq!(read("c/main.js"), "c2", "deleted mods are restored");
        std::fs::write(mods.join("b/main.js"), "changed again").unwrap();

        // No longer shipped: untouched ones go, edited ones stay, and so do
        // ones someone added a file to.
        let v3: &[(&str, &[u8])] = &[("c/main.js", b"c2"), ("d/main.js", b"d1")];
        sync_defaults(&mods, &record, v3).unwrap();
        std::fs::write(mods.join("d/notes.md"), "my notes").unwrap();
        let v4: &[(&str, &[u8])] = &[("c/main.js", b"c2")];
        sync_defaults(&mods, &record, v4).unwrap();
        assert!(!mods.join("a").exists(), "untouched dropped defaults go");
        assert_eq!(read("b/main.js"), "changed again", "edited dropped defaults stay");
        assert_eq!(read("b-edited/main.js"), "mine", "clones stay untouched");
        assert_eq!(read("d/notes.md"), "my notes", "a dropped default with an added file stays");

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn remote_load_value_preserves_ssh_only_remotes_and_ordered_entries() {
        let choices = crate::settings::ConnectionChoices {
            remotes: vec![
                crate::settings::RemoteEntry::Docker {
                    name: "dev".into(),
                    container: "dev-box".into(),
                    user: Some("alice".into()),
                },
                crate::settings::RemoteEntry::Ssh {
                    name: "prod".into(),
                    host: "10.0.0.1".into(),
                    port: 2222,
                    user: "bob".into(),
                    key: "~/.ssh/id_prod".into(),
                },
            ],
            active_remote: Some("dev".into()),
            ..Default::default()
        };
        let loaded = remote_load_value(choices);
        assert_eq!(loaded["remotes"], json!([{
            "name": "prod",
            "host": "10.0.0.1",
            "port": 2222,
            "user": "bob",
            "key": "~/.ssh/id_prod",
        }]));
        assert_eq!(loaded["docker_remotes"], json!([{
            "kind": "docker",
            "name": "dev",
            "container": "dev-box",
            "user": "alice",
        }]));
        assert_eq!(loaded["entries"], json!([
            {
                "kind": "docker",
                "name": "dev",
                "container": "dev-box",
                "user": "alice",
            },
            {
                "kind": "ssh",
                "name": "prod",
                "host": "10.0.0.1",
                "port": 2222,
                "user": "bob",
                "key": "~/.ssh/id_prod",
            },
        ]));
        assert_eq!(loaded["active_remote"], "dev");
    }

    #[test]
    fn early_requests_queue_until_install_policy_initializes_channel() {
        const CHILD: &str = "HERDR_TEST_EARLY_REQUEST_QUEUE";
        if std::env::var_os(CHILD).is_none() {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "mods::tests::early_requests_queue_until_install_policy_initializes_channel", "--nocapture"])
                .env(CHILD, "1")
                .output()
                .unwrap();
            assert!(output.status.success(), "{}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
            return;
        }
        request(Request::Refresh);
        let rx = install_policy();
        assert!(matches!(rx.try_recv(), Ok(Request::Refresh)));
        request(Request::Refresh);
        assert!(matches!(rx.try_recv(), Ok(Request::Refresh)));
    }
}
