//! External live frame surfaces for mods (`native_surface(name)`).
//!
//! Aligned with PR #1787's `native_surface(name)` component API, backed on Linux/WGPU by a
//! local Unix domain socket (`<app_home>/native-surface.sock`, path written to
//! `<app_home>/native-surface.service`):
//! - `HSF1`: producer streams BGRA8 frames (88-byte header + payload -> 8-byte LE `seq` ack).
//! - `HSI1`: producer receives NDJSON pointer, key, scroll, and resize events from the focused view.

use gpui::{
    AnyElement, AppContext as _, Bounds, Context, DevicePixels, Entity, ExternalFrame, FocusHandle,
    InteractiveElement as _, IntoElement, KeyDownEvent, KeyUpEvent, Keystroke, Modifiers,
    ModifiersChangedEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    NavigationDirection, ObjectFit, ParentElement as _, Pixels, Point, Refineable as _, Render,
    ScrollDelta, ScrollEvent, SharedString, Styled as _,
    Subscription, Window, black, div, px, size, surface,
};
use herdr_shell::{
    ArgumentDescriptor, ArgumentSchema, COMPONENT_REGISTRY_API_VERSION, ComponentArgument,
    ComponentDescriptor, ComponentMaterializer, ComponentPayload, ComponentRegistry,
    ConstructorDescriptor, DEFAULT_COMPONENT_MODULE, FrozenComponentRegistry, MaterializeRequest,
};
use serde::Serialize;
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::io::{Read as _, Write as _};
use std::path::Path;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex, OnceLock};

const HEADER_MAGIC: &[u8; 4] = b"HSF1";
const INPUT_MAGIC: &[u8; 4] = b"HSI1";
const NAME_FIELD_LEN: usize = 64;
const HEADER_LEN: usize = 4 + 4 + 4 + 4 + 8 + NAME_FIELD_LEN; // 88 bytes
const MAX_DIMENSION: u32 = 8192;
const MAX_FRAME_BYTES: usize = 64 * 1024 * 1024;
const INPUT_QUEUE_CAPACITY: usize = 256;

const EVDEV_BTN_LEFT: u32 = 0x110;
const EVDEV_BTN_RIGHT: u32 = 0x111;
const EVDEV_BTN_MIDDLE: u32 = 0x112;
const EVDEV_BTN_SIDE: u32 = 0x113;
const EVDEV_BTN_EXTRA: u32 = 0x114;

const EVDEV_KEY_LEFTCTRL: u32 = 29;
const EVDEV_KEY_LEFTSHIFT: u32 = 42;
const EVDEV_KEY_LEFTALT: u32 = 56;
const EVDEV_KEY_LEFTMETA: u32 = 125;

#[derive(Clone, Debug, PartialEq)]
enum Spec {
    Surface(String),
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum SurfaceInputEvent {
    PointerMove {
        nx: f64,
        ny: f64,
    },
    PointerButton {
        button: u32,
        pressed: bool,
    },
    PointerAxis {
        axis: &'static str,
        value: f64,
        #[serde(skip_serializing_if = "Option::is_none")]
        discrete: Option<i32>,
        stop: bool,
    },
    Key {
        keycode: u32,
        pressed: bool,
    },
    Resize {
        width: u32,
        height: u32,
        scale: f32,
    },
}

fn admit(enabled: bool) -> Result<(), String> {
    if !cfg!(target_os = "linux") {
        return Err("Linux WGPU PoC native_surface supports Linux only".into());
    }
    if !enabled {
        return Err("native views are off: set \"native_views\": true in settings.json".into());
    }
    Ok(())
}

fn enabled() -> bool {
    crate::settings::get().native_views
        || (crate::mods::checking()
            && crate::settings::load_person().is_ok_and(|person| person.native_views))
}

fn surface_name(name: &str) -> Result<String, String> {
    if name.is_empty() || name.len() > 63 || name.contains('\0') {
        Err("native_surface needs a name of 1 to 63 bytes".into())
    } else {
        Ok(name.to_owned())
    }
}

fn parse_surface_name(bytes: &[u8]) -> Option<&str> {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    let name = std::str::from_utf8(&bytes[..end]).ok()?;
    surface_name(name).ok()?;
    Some(name)
}

/// Registers `native_surface(name)` in the shell component module (`gpui-component`).
pub fn components() -> FrozenComponentRegistry {
    let text = |args: &[ComponentArgument]| match args.first() {
        Some(ComponentArgument::String(text)) => text.clone(),
        _ => String::new(),
    };
    let mut registry =
        ComponentRegistry::new(COMPONENT_REGISTRY_API_VERSION, DEFAULT_COMPONENT_MODULE)
            .expect("the component module is free");
    registry
        .register(
            ComponentDescriptor::new("NativeSurface", Arc::new(NativeSurfaceMaterializer))
                .with_constructors(vec![ConstructorDescriptor::new(
                    "native_surface",
                    vec![ArgumentDescriptor::new("name", ArgumentSchema::String)],
                    move |args| {
                        admit(enabled())?;
                        Ok(ComponentPayload::new(Spec::Surface(surface_name(&text(args))?)))
                    },
                )])
                .with_documentation(
                    "Displays live BGRA8 frames streamed over `<app_home>/native-surface.sock` for `name`. Requires `native_views: true` in settings.json.",
                ),
        )
        .expect("NativeSurface registers");
    registry.freeze().expect("the native catalog freezes")
}

struct SurfaceSlot {
    surface_id: u64,
    generation: u64,
    frame: Option<ExternalFrame>,
    subscribers: Vec<async_channel::Sender<()>>,
    input_tx: Option<(u64, SyncSender<String>)>,
    last_size: Option<(u32, u32, f32)>,
}

struct SurfaceState {
    next_surface_id: u64,
    next_input_id: u64,
    surfaces: HashMap<String, SurfaceSlot>,
}

impl SurfaceState {
    fn ensure_slot_mut(&mut self, name: &str) -> &mut SurfaceSlot {
        if !self.surfaces.contains_key(name) {
            let surface_id = self.next_surface_id;
            self.next_surface_id = surface_id.wrapping_add(1).max(1);
            self.surfaces.insert(
                name.to_owned(),
                SurfaceSlot {
                    surface_id,
                    generation: 0,
                    frame: None,
                    subscribers: Vec::new(),
                    input_tx: None,
                    last_size: None,
                },
            );
        }
        self.surfaces.get_mut(name).expect("slot inserted above")
    }
}

pub struct SurfaceHub {
    state: Mutex<SurfaceState>,
    started: OnceLock<()>,
}

impl SurfaceHub {
    fn new() -> Self {
        Self {
            state: Mutex::new(SurfaceState {
                next_surface_id: 1,
                next_input_id: 1,
                surfaces: HashMap::new(),
            }),
            started: OnceLock::new(),
        }
    }

    pub fn global() -> &'static Arc<Self> {
        static HUB: OnceLock<Arc<SurfaceHub>> = OnceLock::new();
        HUB.get_or_init(|| Arc::new(Self::new()))
    }

    fn ensure_started(self: &Arc<Self>) {
        self.started.get_or_init(|| {
            let dir = crate::mods::app_dir();
            if let Err(err) = std::fs::create_dir_all(&dir) {
                tracing::error!("native_surface failed to create app dir {}: {err}", dir.display());
                return;
            }
            let sock_path = dir.join("native-surface.sock");
            let service_path = dir.join("native-surface.service");
            match self.bind_and_serve(&sock_path) {
                Ok(()) => {
                    if let Err(err) =
                        std::fs::write(&service_path, sock_path.to_string_lossy().as_bytes())
                    {
                        tracing::warn!(
                            "native_surface could not write {}: {err}",
                            service_path.display()
                        );
                    }
                    tracing::info!("native_surface listening on {}", sock_path.display());
                }
                Err(err) => {
                    tracing::error!(
                        "native_surface failed to bind {}: {err}",
                        sock_path.display()
                    );
                }
            }
        });
    }

    #[cfg(unix)]
    fn bind_and_serve(self: &Arc<Self>, sock_path: &Path) -> std::io::Result<()> {
        use std::os::unix::fs::PermissionsExt;
        use std::os::unix::net::UnixListener;

        let _ = std::fs::remove_file(sock_path);
        let listener = UnixListener::bind(sock_path)?;
        let _ = std::fs::set_permissions(sock_path, std::fs::Permissions::from_mode(0o600));
        let hub = Arc::clone(self);
        std::thread::Builder::new()
            .name("native-surface-accept".into())
            .spawn(move || {
                for incoming in listener.incoming() {
                    match incoming {
                        Ok(stream) => {
                            let hub = Arc::clone(&hub);
                            let _ = std::thread::Builder::new()
                                .name("native-surface-conn".into())
                                .spawn(move || serve_connection(hub, stream));
                        }
                        Err(err) => {
                            tracing::warn!("native_surface accept error: {err}");
                            break;
                        }
                    }
                }
            })?;
        Ok(())
    }

    #[cfg(not(unix))]
    fn bind_and_serve(self: &Arc<Self>, _sock_path: &Path) -> std::io::Result<()> {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "Unix domain sockets are unsupported on this OS",
        ))
    }

    fn subscribe(&self, name: &str) -> async_channel::Receiver<()> {
        let (tx, rx) = async_channel::bounded(1);
        let mut guard = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.ensure_slot_mut(name).subscribers.push(tx);
        rx
    }

    fn latest_frame(&self, name: &str) -> Option<ExternalFrame> {
        let guard = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.surfaces.get(name).and_then(|slot| slot.frame.clone())
    }

    fn push_frame(&self, name: &str, width: u32, height: u32, stride: u32, data: Arc<[u8]>) {
        let subscribers = {
            let mut guard = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let slot = guard.ensure_slot_mut(name);
            slot.generation = slot.generation.wrapping_add(1).max(1);
            slot.frame = Some(ExternalFrame {
                surface_id: slot.surface_id,
                width,
                height,
                stride,
                generation: slot.generation,
                data,
            });
            slot.subscribers.retain(|tx| !tx.is_closed());
            slot.subscribers.clone()
        };

        for tx in subscribers {
            let _ = tx.try_send(());
        }
    }

    fn subscribe_input(&self, name: &str) -> (u64, Receiver<String>) {
        let (tx, rx) = sync_channel(INPUT_QUEUE_CAPACITY);
        let mut guard = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let input_id = guard.next_input_id;
        guard.next_input_id = input_id.wrapping_add(1).max(1);
        let slot = guard.ensure_slot_mut(name);
        if let Some((w, h, scale)) = slot.last_size {
            if let Ok(line) = serde_json::to_string(&SurfaceInputEvent::Resize {
                width: w,
                height: h,
                scale,
            }) {
                let _ = tx.try_send(line);
            }
        }
        slot.input_tx = Some((input_id, tx));
        (input_id, rx)
    }

    fn clear_input(&self, name: &str, input_id: u64) {
        let mut guard = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(slot) = guard.surfaces.get_mut(name) {
            if slot.input_tx.as_ref().is_some_and(|(id, _)| *id == input_id) {
                slot.input_tx = None;
            }
        }
    }

    fn push_input(&self, name: &str, json_line: String) {
        let tx = {
            let guard = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.surfaces.get(name).and_then(|slot| slot.input_tx.as_ref().map(|(_, tx)| tx.clone()))
        };
        if let Some(tx) = tx {
            let _ = tx.try_send(json_line);
        }
    }

    fn emit_event(&self, name: &str, event: &SurfaceInputEvent) {
        if let Ok(line) = serde_json::to_string(event) {
            self.push_input(name, line);
        }
    }

    fn record_size(&self, name: &str, width: u32, height: u32, scale: f32) {
        let tx = {
            let mut guard = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let slot = guard.ensure_slot_mut(name);
            if slot.last_size == Some((width, height, scale)) {
                return;
            }
            slot.last_size = Some((width, height, scale));
            slot.input_tx.as_ref().map(|(_, tx)| tx.clone())
        };
        if let Some(tx) = tx {
            if let Ok(line) =
                serde_json::to_string(&SurfaceInputEvent::Resize { width, height, scale })
            {
                let _ = tx.try_send(line);
            }
        }
    }
}

#[cfg(unix)]
fn serve_connection(hub: Arc<SurfaceHub>, mut stream: std::os::unix::net::UnixStream) {
    let mut magic = [0u8; 4];
    if stream.read_exact(&mut magic).is_err() {
        return;
    }
    if &magic == HEADER_MAGIC {
        serve_frame_stream(hub, stream, magic);
    } else if &magic == INPUT_MAGIC {
        serve_input_stream(hub, stream);
    } else {
        tracing::warn!("native_surface closing stream: invalid connection magic");
    }
}

#[cfg(unix)]
fn serve_frame_stream(
    hub: Arc<SurfaceHub>,
    mut stream: std::os::unix::net::UnixStream,
    first_magic: [u8; 4],
) {
    let mut header = [0u8; HEADER_LEN];
    header[0..4].copy_from_slice(&first_magic);
    if stream.read_exact(&mut header[4..]).is_err() {
        return;
    }

    loop {
        if &header[0..4] != HEADER_MAGIC {
            tracing::warn!("native_surface closing stream: invalid frame magic");
            break;
        }
        let width = u32::from_le_bytes(header[4..8].try_into().unwrap());
        let height = u32::from_le_bytes(header[8..12].try_into().unwrap());
        let stride = u32::from_le_bytes(header[12..16].try_into().unwrap());
        let seq = u64::from_le_bytes(header[16..24].try_into().unwrap());
        let Some(name) = parse_surface_name(&header[24..88]) else {
            tracing::warn!("native_surface closing stream: invalid surface name");
            break;
        };
        let min_stride = width.checked_mul(4).unwrap_or(u32::MAX);
        let payload_len = (stride as usize).checked_mul(height as usize);
        if width == 0
            || height == 0
            || width > MAX_DIMENSION
            || height > MAX_DIMENSION
            || stride < min_stride
            || payload_len.is_none_or(|n| n > MAX_FRAME_BYTES)
        {
            tracing::warn!(
                "native_surface closing stream: invalid frame geometry {width}x{height} stride={stride}"
            );
            break;
        }
        let payload_len = payload_len.unwrap();
        let mut buf = vec![0u8; payload_len];
        if stream.read_exact(&mut buf).is_err() {
            break;
        }
        hub.push_frame(name, width, height, stride, Arc::from(buf));
        if stream.write_all(&seq.to_le_bytes()).is_err() {
            break;
        }
        if stream.read_exact(&mut header).is_err() {
            break;
        }
    }
}

#[cfg(unix)]
fn serve_input_stream(hub: Arc<SurfaceHub>, mut stream: std::os::unix::net::UnixStream) {
    let mut name_buf = [0u8; NAME_FIELD_LEN];
    if stream.read_exact(&mut name_buf).is_err() {
        return;
    }
    let Some(name) = parse_surface_name(&name_buf) else {
        tracing::warn!("native_surface closing input stream: invalid surface name");
        return;
    };
    let name = name.to_owned();
    let (input_id, rx) = hub.subscribe_input(&name);
    while let Ok(line) = rx.recv() {
        if stream.write_all(line.as_bytes()).is_err()
            || stream.write_all(b"\n").is_err()
            || stream.flush().is_err()
        {
            break;
        }
    }
    hub.clear_input(&name, input_id);
}

fn compute_normalized_pointer(
    container: Bounds<Pixels>,
    frame_size: Option<(u32, u32)>,
    pos: Point<Pixels>,
) -> Option<(f64, f64)> {
    if container.size.width <= px(0.) || container.size.height <= px(0.) {
        return None;
    }
    let painted = match frame_size {
        Some((w, h)) if w > 0 && h > 0 => ObjectFit::Contain.get_bounds(
            container,
            size(DevicePixels(w as i32), DevicePixels(h as i32)),
        ),
        _ => container,
    };
    let pw = f32::from(painted.size.width).max(1.0);
    let ph = f32::from(painted.size.height).max(1.0);
    let nx = (f32::from(pos.x - painted.origin.x) / pw).clamp(0.0, 1.0) as f64;
    let ny = (f32::from(pos.y - painted.origin.y) / ph).clamp(0.0, 1.0) as f64;
    Some((nx, ny))
}

fn evdev_button(btn: MouseButton) -> u32 {
    match btn {
        MouseButton::Left => EVDEV_BTN_LEFT,
        MouseButton::Right => EVDEV_BTN_RIGHT,
        MouseButton::Middle => EVDEV_BTN_MIDDLE,
        MouseButton::Navigate(NavigationDirection::Back) => EVDEV_BTN_SIDE,
        MouseButton::Navigate(NavigationDirection::Forward) => EVDEV_BTN_EXTRA,
    }
}

fn keystroke_to_evdev(ks: &Keystroke) -> Option<u32> {
    let code = match ks.key.as_str() {
        "escape" => 1,
        "1" | "!" => 2,
        "2" | "@" => 3,
        "3" | "#" => 4,
        "4" | "$" => 5,
        "5" | "%" => 6,
        "6" | "^" => 7,
        "7" | "&" => 8,
        "8" | "*" => 9,
        "9" | "(" => 10,
        "0" | ")" => 11,
        "-" | "_" => 12,
        "=" | "+" => 13,
        "backspace" => 14,
        "tab" => 15,
        "q" => 16,
        "w" => 17,
        "e" => 18,
        "r" => 19,
        "t" => 20,
        "y" => 21,
        "u" => 22,
        "i" => 23,
        "o" => 24,
        "p" => 25,
        "[" | "{" => 26,
        "]" | "}" => 27,
        "enter" => 28,
        "a" => 30,
        "s" => 31,
        "d" => 32,
        "f" => 33,
        "g" => 34,
        "h" => 35,
        "j" => 36,
        "k" => 37,
        "l" => 38,
        ";" | ":" => 39,
        "'" | "\"" => 40,
        "`" | "~" => 41,
        "\\" | "|" => 43,
        "z" => 44,
        "x" => 45,
        "c" => 46,
        "v" => 47,
        "b" => 48,
        "n" => 49,
        "m" => 50,
        "," | "<" => 51,
        "." | ">" => 52,
        "/" | "?" => 53,
        "space" => 57,
        "f1" => 59,
        "f2" => 60,
        "f3" => 61,
        "f4" => 62,
        "f5" => 63,
        "f6" => 64,
        "f7" => 65,
        "f8" => 66,
        "f9" => 67,
        "f10" => 68,
        "f11" => 87,
        "f12" => 88,
        "home" => 102,
        "up" => 103,
        "pageup" => 104,
        "left" => 105,
        "right" => 106,
        "end" => 107,
        "down" => 108,
        "pagedown" => 109,
        "insert" => 110,
        "delete" => 111,
        _ => return None,
    };
    Some(code)
}

fn emit_scroll_axis(
    hub: &SurfaceHub,
    name: &str,
    axis: &'static str,
    delta: f64,
    discrete: Option<i32>,
) {
    if delta == 0.0 && discrete.is_none_or(|d| d == 0) {
        return;
    }
    hub.emit_event(
        name,
        &SurfaceInputEvent::PointerAxis {
            axis,
            value: delta,
            discrete,
            stop: false,
        },
    );
}

fn is_release_chord(ks: &Keystroke) -> bool {
    ks.key == "escape" && ks.modifiers.shift && !ks.modifiers.control && !ks.modifiers.alt && !ks.modifiers.platform
}

struct LiveSurfaceView {
    name: String,
    hub: Arc<SurfaceHub>,
    focus: FocusHandle,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    scale_factor: Rc<Cell<f32>>,
    last_size_sent: Rc<Cell<(u32, u32, u32)>>,
    last_modifiers: Modifiers,
    pressed_keys: HashSet<u32>,
    _focus_sub: Subscription,
    _blur_sub: Subscription,
    _keystroke_sub: Subscription,
    _wake_task: gpui::Task<()>,
}

impl LiveSurfaceView {
    fn map_pointer(&self, pos: Point<Pixels>) -> Option<(f64, f64)> {
        let frame_size = self
            .hub
            .latest_frame(&self.name)
            .map(|f| (f.width, f.height));
        compute_normalized_pointer(self.bounds.get(), frame_size, pos)
    }

    fn release_all_keys(&mut self) {
        for keycode in self.pressed_keys.drain() {
            self.hub.emit_event(
                &self.name,
                &SurfaceInputEvent::Key {
                    keycode,
                    pressed: false,
                },
            );
        }
        self.last_modifiers = Modifiers::default();
    }

    fn press_keystroke(&mut self, ks: &Keystroke) -> bool {
        let Some(keycode) = gpui::current_evdev_keycode().or_else(|| keystroke_to_evdev(ks))
        else {
            return false;
        };
        if self.pressed_keys.insert(keycode) {
            self.hub.emit_event(
                &self.name,
                &SurfaceInputEvent::Key {
                    keycode,
                    pressed: true,
                },
            );
        }
        true
    }

    fn handle_mouse_move(&self, ev: &MouseMoveEvent) {
        if let Some((nx, ny)) = self.map_pointer(ev.position) {
            self.hub
                .emit_event(&self.name, &SurfaceInputEvent::PointerMove { nx, ny });
        }
    }

    fn handle_mouse_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        window.set_keyboard_shortcuts_inhibited(true);
        if let Some((nx, ny)) = self.map_pointer(ev.position) {
            self.hub
                .emit_event(&self.name, &SurfaceInputEvent::PointerMove { nx, ny });
        }
        self.hub.emit_event(
            &self.name,
            &SurfaceInputEvent::PointerButton {
                button: evdev_button(ev.button),
                pressed: true,
            },
        );
        cx.stop_propagation();
    }

    fn handle_mouse_up(&self, ev: &MouseUpEvent) {
        self.hub.emit_event(
            &self.name,
            &SurfaceInputEvent::PointerButton {
                button: evdev_button(ev.button),
                pressed: false,
            },
        );
    }

    fn handle_scroll(&self, ev: &ScrollEvent, cx: &mut Context<Self>) {
        match ev.delta {
            ScrollDelta::Pixels(p) => {
                emit_scroll_axis(&self.hub, &self.name, "vertical", -f32::from(p.y) as f64, None);
                emit_scroll_axis(
                    &self.hub,
                    &self.name,
                    "horizontal",
                    -f32::from(p.x) as f64,
                    None,
                );
            }
            ScrollDelta::Lines(l) => {
                if l.y != 0.0 {
                    emit_scroll_axis(
                        &self.hub,
                        &self.name,
                        "vertical",
                        (-l.y as f64) * 15.0,
                        Some((-l.y).signum() as i32),
                    );
                }
                if l.x != 0.0 {
                    emit_scroll_axis(
                        &self.hub,
                        &self.name,
                        "horizontal",
                        (-l.x as f64) * 15.0,
                        Some((-l.x).signum() as i32),
                    );
                }
            }
        }
        cx.stop_propagation();
    }

    fn handle_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if is_release_chord(&ev.keystroke) {
            self.release_all_keys();
            window.set_keyboard_shortcuts_inhibited(false);
            window.blur(cx);
            cx.stop_propagation();
            return;
        }
        if ev.is_held {
            cx.stop_propagation();
            return;
        }
        if self.press_keystroke(&ev.keystroke) {
            cx.stop_propagation();
        }
    }

    fn handle_key_up(&mut self, ev: &KeyUpEvent, cx: &mut Context<Self>) {
        let Some(keycode) = gpui::current_evdev_keycode().or_else(|| keystroke_to_evdev(&ev.keystroke))
        else {
            return;
        };
        if self.pressed_keys.remove(&keycode) {
            self.hub.emit_event(
                &self.name,
                &SurfaceInputEvent::Key {
                    keycode,
                    pressed: false,
                },
            );
        }
        cx.stop_propagation();
    }

    fn handle_modifiers_changed(&mut self, ev: &ModifiersChangedEvent) {
        let pairs = [
            (EVDEV_KEY_LEFTCTRL, self.last_modifiers.control, ev.modifiers.control),
            (EVDEV_KEY_LEFTSHIFT, self.last_modifiers.shift, ev.modifiers.shift),
            (EVDEV_KEY_LEFTALT, self.last_modifiers.alt, ev.modifiers.alt),
            (EVDEV_KEY_LEFTMETA, self.last_modifiers.platform, ev.modifiers.platform),
        ];
        for (keycode, prev, next) in pairs {
            if prev != next {
                if next {
                    self.pressed_keys.insert(keycode);
                } else {
                    self.pressed_keys.remove(&keycode);
                }
                self.hub.emit_event(
                    &self.name,
                    &SurfaceInputEvent::Key {
                        keycode,
                        pressed: next,
                    },
                );
            }
        }
        self.last_modifiers = ev.modifiers;
    }
}

impl Render for LiveSurfaceView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let name_for_paint = self.name.clone();
        let hub_for_paint = Arc::clone(&self.hub);
        let bounds_cell = Rc::clone(&self.bounds);
        let scale_cell = Rc::clone(&self.scale_factor);
        let last_size_cell = Rc::clone(&self.last_size_sent);

        let content = if let Some(frame) = self.hub.latest_frame(&self.name) {
            surface(frame).object_fit(ObjectFit::Contain).size_full().into_any_element()
        } else {
            div().size_full().into_any_element()
        };

        let mut root = div()
            .size_full()
            .bg(black())
            .on_paint(move |bounds, window, _cx| {
                bounds_cell.set(bounds);
                let scale = window.scale_factor();
                scale_cell.set(scale);
                let w = ((f32::from(bounds.size.width) * scale).round() as u32).max(64) & !1;
                let h = ((f32::from(bounds.size.height) * scale).round() as u32).max(64) & !1;
                let scale_milli = (scale * 1000.0).round() as u32;
                if (w, h, scale_milli) != last_size_cell.get() {
                    last_size_cell.set((w, h, scale_milli));
                    hub_for_paint.record_size(&name_for_paint, w, h, scale);
                }
            })
            .id(SharedString::from(format!("native-surface-{}", self.name)))
            .track_focus(&self.focus)
            .key_context("NativeSurface")
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, _| this.handle_mouse_move(ev)))
            .on_any_mouse_down(cx.listener(Self::handle_mouse_down))
            .on_scroll(cx.listener(|this, ev: &ScrollEvent, _, cx| this.handle_scroll(ev, cx)))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                this.handle_key_down(ev, window, cx)
            }))
            .on_key_up(cx.listener(|this, ev: &KeyUpEvent, _, cx| this.handle_key_up(ev, cx)))
            .on_modifiers_changed(
                cx.listener(|this, ev: &ModifiersChangedEvent, _, _| this.handle_modifiers_changed(ev)),
            );

        for btn in [
            MouseButton::Left,
            MouseButton::Right,
            MouseButton::Middle,
            MouseButton::Navigate(NavigationDirection::Back),
            MouseButton::Navigate(NavigationDirection::Forward),
        ] {
            root = root.on_mouse_up(btn, cx.listener(|this, ev: &MouseUpEvent, _, _| this.handle_mouse_up(ev)));
        }

        root.child(content)
    }
}

struct WindowSlot {
    view: Entity<LiveSurfaceView>,
    window: gpui::AnyWindowHandle,
    owners: usize,
}

std::thread_local! {
    static SLOTS: std::cell::RefCell<HashMap<String, WindowSlot>> = std::cell::RefCell::new(HashMap::new());
}

fn attached(name: &str, window: &Window) -> Option<Entity<LiveSurfaceView>> {
    SLOTS.with_borrow(|slots| {
        slots
            .get(name)
            .filter(|slot| slot.window == window.window_handle())
            .map(|slot| slot.view.clone())
    })
}

fn hold(name: &str) {
    SLOTS.with_borrow_mut(|slots| {
        if let Some(slot) = slots.get_mut(name) {
            slot.owners += 1;
        }
    });
}

fn release(name: &str) {
    SLOTS.with_borrow_mut(|slots| {
        let remove = slots.get_mut(name).is_some_and(|slot| {
            slot.owners = slot.owners.saturating_sub(1);
            slot.owners == 0
        });
        if remove {
            slots.remove(name);
        }
    });
}

struct NativeSurfaceMaterializer;

impl ComponentMaterializer for NativeSurfaceMaterializer {
    fn materialize(&self, mut request: MaterializeRequest<'_>) -> anyhow::Result<AnyElement> {
        let mut wrapper = div().size_full();
        wrapper.style().refine(&request.take_style());
        if crate::mods::checking() {
            return Ok(wrapper.into_any_element());
        }
        let Spec::Surface(name) = request
            .payload()
            .downcast_ref::<Spec>()
            .ok_or_else(|| anyhow::anyhow!("not a native_surface component"))?
            .clone();

        let effects = request.app_effects()?;
        let view = request.with_window_app(|window, cx| {
            let hub = Arc::clone(SurfaceHub::global());
            hub.ensure_started();

            let view = if let Some(existing) = attached(&name, window) {
                existing
            } else {
                let rx = hub.subscribe(&name);
                let slot_name = name.clone();
                let view = cx.new(|cx| {
                    let focus = cx.focus_handle();
                    let focus_sub = cx.on_focus(&focus, window, |_this: &mut LiveSurfaceView, window, _| {
                        window.set_keyboard_shortcuts_inhibited(true);
                    });
                    let blur_sub = cx.on_blur(&focus, window, |this: &mut LiveSurfaceView, window, _| {
                        this.release_all_keys();
                        window.set_keyboard_shortcuts_inhibited(false);
                    });
                    let focus_for_intercept = focus.clone();
                    let weak_view = cx.weak_entity();
                    let keystroke_sub = cx.intercept_keystrokes(move |event, window, cx| {
                        if !focus_for_intercept.is_focused(window) {
                            return;
                        }
                        if event.keystroke.is_modifier_key() {
                            return;
                        }
                        if is_release_chord(&event.keystroke) {
                            let _ = weak_view.update(cx, |this, _| this.release_all_keys());
                            window.set_keyboard_shortcuts_inhibited(false);
                            window.blur(cx);
                            cx.stop_propagation();
                            return;
                        }
                        let _ = weak_view.update(cx, |this, _| {
                            this.press_keystroke(&event.keystroke);
                        });
                        cx.stop_propagation();
                    });
                    let wake_task = cx.spawn(async move |this, cx| {
                        while rx.recv().await.is_ok() {
                            if this.update(cx, |_, cx| cx.notify()).is_err() {
                                break;
                            }
                        }
                    });
                    LiveSurfaceView {
                        name: slot_name,
                        hub,
                        focus,
                        bounds: Rc::new(Cell::new(Bounds::default())),
                        scale_factor: Rc::new(Cell::new(1.0)),
                        last_size_sent: Rc::new(Cell::new((0, 0, 0))),
                        last_modifiers: Modifiers::default(),
                        pressed_keys: HashSet::new(),
                        _focus_sub: focus_sub,
                        _blur_sub: blur_sub,
                        _keystroke_sub: keystroke_sub,
                        _wake_task: wake_task,
                    }
                });
                SLOTS.with_borrow_mut(|slots| {
                    let owners = slots.get(&name).map_or(0, |old| old.owners);
                    slots.insert(
                        name.clone(),
                        WindowSlot {
                            view: view.clone(),
                            window: window.window_handle(),
                            owners,
                        },
                    );
                });
                view
            };

            let held = name.clone();
            effects.replace(format!("native-surface:{name}"), "", window, cx, move |_| {
                hold(&held);
                Box::new(move |_| release(&held))
            })?;

            Ok(view)
        })?;

        Ok(wrapper.child(view).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::BufRead as _;

    #[test]
    fn typings_declare_native_surface() {
        let decl = herdr_shell::type_declarations(&components());
        assert!(decl.contains("export const native_surface: { new("), "{decl}");
        assert!(decl.contains("NativeSurfaceElement"), "{decl}");
    }

    #[test]
    fn gate_requires_native_views_setting() {
        assert!(admit(false).is_err());
        assert_eq!(admit(true).is_ok(), cfg!(target_os = "linux"));
    }

    #[test]
    fn surface_name_validates_bounds() {
        assert!(surface_name("").is_err());
        assert!(surface_name(&"a".repeat(64)).is_err());
        assert!(surface_name("bad\0name").is_err());
        assert_eq!(surface_name("demo").unwrap(), "demo");
    }

    #[cfg(unix)]
    #[test]
    fn socket_frame_roundtrip_updates_hub_and_acks() {
        use std::os::unix::net::UnixStream;

        let dir = crate::test_tmp().join(format!("herdr-surface-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let sock = dir.join("test.sock");
        let hub = Arc::new(SurfaceHub::new());
        hub.bind_and_serve(&sock).expect("bind test socket");

        let mut client = UnixStream::connect(&sock).expect("connect test socket");
        let mut header = [0u8; HEADER_LEN];
        header[0..4].copy_from_slice(HEADER_MAGIC);
        header[4..8].copy_from_slice(&2u32.to_le_bytes());
        header[8..12].copy_from_slice(&2u32.to_le_bytes());
        header[12..16].copy_from_slice(&8u32.to_le_bytes());
        header[16..24].copy_from_slice(&42u64.to_le_bytes());
        header[24..28].copy_from_slice(b"demo");

        let payload = [
            0u8, 0, 255, 255, 0, 255, 0, 255,
            255, 0, 0, 255, 255, 255, 255, 255,
        ];
        client.write_all(&header).unwrap();
        client.write_all(&payload).unwrap();

        let mut ack = [0u8; 8];
        client.read_exact(&mut ack).unwrap();
        assert_eq!(u64::from_le_bytes(ack), 42);

        let frame = hub.latest_frame("demo").expect("frame stored");
        assert_eq!(frame.width, 2);
        assert_eq!(frame.height, 2);
        assert_eq!(frame.stride, 8);
        assert_eq!(frame.generation, 1);
        assert_eq!(&*frame.data, &payload);

        drop(client);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn hsi1_input_stream_receives_initial_resize_and_events() {
        use std::os::unix::net::UnixStream;

        let dir = crate::test_tmp().join(format!("herdr-input-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let sock = dir.join("test.sock");
        let hub = Arc::new(SurfaceHub::new());
        hub.bind_and_serve(&sock).expect("bind test socket");
        hub.record_size("gliff-test", 1280, 720, 2.0);

        let mut client = UnixStream::connect(&sock).expect("connect test socket");
        let mut init = [0u8; 4 + NAME_FIELD_LEN];
        init[0..4].copy_from_slice(INPUT_MAGIC);
        init[4..14].copy_from_slice(b"gliff-test");
        client.write_all(&init).unwrap();

        let mut reader = std::io::BufReader::new(client);
        let mut line1 = String::new();
        reader.read_line(&mut line1).unwrap();
        let v1: serde_json::Value = serde_json::from_str(&line1).unwrap();
        assert_eq!(v1["type"], "resize");
        assert_eq!(v1["width"], 1280);
        assert_eq!(v1["height"], 720);
        assert_eq!(v1["scale"], 2.0);

        hub.emit_event("gliff-test", &SurfaceInputEvent::PointerMove { nx: 0.25, ny: 0.75 });
        hub.emit_event(
            "gliff-test",
            &SurfaceInputEvent::Key {
                keycode: 28,
                pressed: true,
            },
        );

        let mut line2 = String::new();
        let mut line3 = String::new();
        reader.read_line(&mut line2).unwrap();
        reader.read_line(&mut line3).unwrap();
        let v2: serde_json::Value = serde_json::from_str(&line2).unwrap();
        let v3: serde_json::Value = serde_json::from_str(&line3).unwrap();
        assert_eq!(v2["type"], "pointer_move");
        assert_eq!(v2["nx"], 0.25);
        assert_eq!(v2["ny"], 0.75);
        assert_eq!(v3["type"], "key");
        assert_eq!(v3["keycode"], 28);
        assert_eq!(v3["pressed"], true);

        drop(reader);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn keystroke_to_evdev_maps_common_keys() {
        let parse = |s: &'static str| Keystroke::parse(s).unwrap();
        assert_eq!(keystroke_to_evdev(&parse("a")), Some(30));
        assert_eq!(keystroke_to_evdev(&parse("enter")), Some(28));
        assert_eq!(keystroke_to_evdev(&parse("escape")), Some(1));
        assert_eq!(keystroke_to_evdev(&parse("left")), Some(105));
        assert_eq!(keystroke_to_evdev(&parse("f12")), Some(88));
        assert_eq!(keystroke_to_evdev(&parse("0")), Some(11));
    }

    #[test]
    fn map_pointer_accounts_for_contain_letterboxing() {
        let container = Bounds {
            origin: gpui::point(px(0.), px(0.)),
            size: size(px(800.), px(600.)),
        };
        // 16:9 (1920x1080) inside 800x600 => painted region is 800x450 at y=[75..525]
        let center = compute_normalized_pointer(
            container,
            Some((1920, 1080)),
            gpui::point(px(400.), px(300.)),
        )
        .unwrap();
        assert!((center.0 - 0.5).abs() < 1e-6);
        assert!((center.1 - 0.5).abs() < 1e-6);

        let top_bar = compute_normalized_pointer(
            container,
            Some((1920, 1080)),
            gpui::point(px(400.), px(10.)),
        )
        .unwrap();
        assert!((top_bar.0 - 0.5).abs() < 1e-6);
        assert_eq!(top_bar.1, 0.0);

        let bottom_bar = compute_normalized_pointer(
            container,
            Some((1920, 1080)),
            gpui::point(px(400.), px(590.)),
        )
        .unwrap();
        assert!((bottom_bar.0 - 0.5).abs() < 1e-6);
        assert_eq!(bottom_bar.1, 1.0);
    }

    #[test]
    fn release_chord_matches_shift_escape_only() {
        assert!(is_release_chord(&Keystroke::parse("shift-escape").unwrap()));
        assert!(!is_release_chord(&Keystroke::parse("escape").unwrap()));
        assert!(!is_release_chord(&Keystroke::parse("ctrl-shift-escape").unwrap()));
        assert!(!is_release_chord(&Keystroke::parse("ctrl-shift-t").unwrap()));
    }
}
