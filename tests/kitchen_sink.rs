//! Headless kitchen-sink mod runtime test.
//!
//! Loads `tests/fixtures/kitchen-sink/main.js` without an OS window, renders
//! multiple frames, fires hover, click, pinch, checkbox, key, bound-action,
//! focus/blur, input change, scroll, and async close events, and fails on JS
//! errors in view lifecycle/handlers/`cx.spawn`/timers/`close`, render/materialization
//! errors, or shell `WARN`s ("draws nothing", "drives nothing", `View.close`
//! failures, etc.). Note: bare detached `Promise.reject(...)` outside `cx.spawn`
//! is not logged by `herdr-shell`.
//!
//! Coverage split (kept explicit):
//! - Static coverage (every non-style `NativeElement` method, interface method,
//!   value export, default export, object type alias, and `View` method) is
//!   enforced by the TypeScript compiler in `scripts/api-lock.test.ts`.
//! - Runtime execution here verifies zero JS/render/shell-WARN diagnostics,
//!   exact event payloads in the rendered `events:...` line, bounded completion
//!   of the async `herdr` chain and timers, and execution of every exported
//!   function in `defaults/herdr.d.ts` (against deterministic in-memory stubs;
//!   real `src/mods.rs` handlers are tested separately).

use gpui::{
    Entity, KeyDownEvent, KeyUpEvent, Keystroke, Modifiers, ModifiersChangedEvent, MouseButton,
    PinchEvent, ScrollDelta, ScrollEvent, TestAppContext, TouchPhase, VisualTestContext,
    WindowBounds, WindowOptions, bounds, point, px, size,
};
use herdr_shell::{
    Capabilities, HostModule, HostValue, RenderSnapshot, ScriptView, ShellRoot, ShellRuntime,
    policy::Policy,
};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

struct DiagnosticCollector {
    issues: Arc<Mutex<Vec<String>>>,
}

impl tracing::Subscriber for DiagnosticCollector {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        *metadata.level() <= tracing::Level::WARN
    }

    fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        let level = *event.metadata().level();
        if level > tracing::Level::WARN {
            return;
        }
        let target = event.metadata().target();
        if !target.starts_with("herdr_shell") && !target.starts_with("gpui_shell") {
            return;
        }
        struct Visitor(String);
        impl tracing::field::Visit for Visitor {
            fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                if field.name() == "message" {
                    self.0.push_str(&format!("{value:?}"));
                } else {
                    self.0.push_str(&format!(" {}={value:?}", field.name()));
                }
            }
            fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
                if field.name() == "message" {
                    self.0.push_str(value);
                } else {
                    self.0.push_str(&format!(" {}={value}", field.name()));
                }
            }
        }
        let mut visitor = Visitor(String::new());
        event.record(&mut visitor);
        let msg = visitor.0;
        if target == "gpui_shell::script"
            && (msg.contains("kitchen-sink:expected-console-error")
                || msg.contains("kitchen-sink:expected-console-warn"))
        {
            return;
        }
        self.issues
            .lock()
            .unwrap()
            .push(format!("[{level} {target}] {msg}"));
    }

    fn enter(&self, _span: &tracing::span::Id) {}
    fn exit(&self, _span: &tracing::span::Id) {}
}

fn to_host(value: &Value) -> HostValue {
    match value {
        Value::Null => HostValue::Null,
        Value::Bool(b) => HostValue::Bool(*b),
        Value::Number(n) => HostValue::Number(n.as_f64().unwrap_or(0.0)),
        Value::String(s) => HostValue::Str(s.clone()),
        Value::Array(items) => HostValue::Array(items.iter().map(to_host).collect()),
        Value::Object(map) => HostValue::Object(
            map.iter().map(|(k, v)| (k.clone(), to_host(v))).collect(),
        ),
    }
}

fn from_host(value: &HostValue) -> Value {
    match value {
        HostValue::Null => Value::Null,
        HostValue::Bool(b) => Value::Bool(*b),
        HostValue::Number(n) => json!(n),
        HostValue::Str(s) => Value::String(s.clone()),
        HostValue::Array(items) => Value::Array(items.iter().map(from_host).collect()),
        HostValue::Object(map) => {
            Value::Object(map.iter().map(|(k, v)| (k.clone(), from_host(v))).collect())
        }
    }
}

#[derive(Default)]
struct StubState {
    shared: BTreeMap<String, Value>,
    called: BTreeSet<String>,
}

/// Deterministic in-memory stub for the `herdr` host module, validated against
/// `defaults/herdr.d.ts` via `HostModule::declarations`. This exercises the
/// JS -> host binding path without spawning real processes or touching disk;
/// production `src/mods.rs` handlers are tested separately by unit tests.
fn build_herdr_stub(state: Rc<RefCell<StubState>>) -> HostModule {
    let declarations = include_str!("../defaults/herdr.d.ts");
    let program = json!({
        "key": "pi",
        "name": "Pi",
        "icon": null,
        "tint": true,
        "tile": "#334455",
        "color": "#aabbcc",
        "shell": false,
        "agent": true
    });

    let sync_values: Vec<(&str, Value)> = vec![
        ("home", json!("/fixture")),
        ("appHome", json!("/fixture/app")),
        ("checking", json!(false)),
        ("machines", json!([{ "name": null, "layout": "ready" }])),
        (
            "spaces",
            json!([{
                "id": "s1",
                "index": 1,
                "name": "Local",
                "folder": "/fixture/project",
                "machine": null,
                "branch": "main",
                "active": true,
                "status": "working",
                "tabs": [{
                    "id": "tab1",
                    "index": 1,
                    "name": "Main",
                    "active": true,
                    "status": "working",
                    "panes": 1,
                    "zoomed": false,
                    "settled": false,
                    "settled_at": null,
                    "changed_at": 1700000000000i64,
                    "working_since": 1700000000000i64
                }]
            }]),
        ),
        (
            "agents",
            json!([{
                "address": "t1",
                "pane": "p1",
                "space": "s1",
                "space_name": "Local",
                "tab": "tab1",
                "tab_index": 1,
                "tab_name": "Main",
                "status": "working",
                "app": "pi",
                "program": program,
                "title": "Main",
                "seq": 1,
                "focused": true
            }]),
        ),
        (
            "panes",
            json!([{
                "pane": "p1",
                "terminal": "t1",
                "tab": "tab1",
                "title": "Main",
                "cwd": "/fixture/project",
                "branch": "main",
                "status": "working",
                "app": "pi",
                "program": program,
                "program_background": null,
                "focused": true,
                "zoomed": false,
                "movable": true
            }]),
        ),
        (
            "terminals",
            json!([{
                "address": "t1",
                "name": "Main",
                "title": "Main",
                "argv": ["pi"],
                "parent": null,
                "labels": {},
                "state": "running",
                "status": "working",
                "report": { "app": "pi" },
                "program": program,
                "cwd": "/fixture/project",
                "selection": null
            }]),
        ),
        ("terminalRows", json!({ "total": 1, "from": 0, "rows": ["ready"] })),
        (
            "focused",
            json!({
                "space": "s1",
                "tab": "tab1",
                "pane": "p1",
                "terminal": "t1",
                "shown": null,
                "agent": "t1",
                "cwd": "/fixture/project",
                "selection": null
            }),
        ),
        ("layout", json!({ "kind": "terminal" })),
        ("layoutOptions", json!({"compact": true})),
        ("layouts", json!(["main"])),
        ("commands", json!([{ "name": "space.next", "args": [], "about": "Next space" }])),
        (
            "window",
            json!({
                "platform": "linux",
                "titlebar": "none",
                "buttons": true,
                "maximized": false,
                "fullscreen": false,
                "active": true,
                "visible": true
            }),
        ),
        ("placement", Value::Null),
        ("theme", json!({ "background": "#111827", "foreground": "#f8fafc" })),
        ("themes", json!([{ "name": "graphite", "light": false, "colors": { "background": "#111827" } }])),
        ("fonts", json!(["Monospace", "Sans"])),
        (
            "updates",
            json!({
                "app": { "version": "0.1.18", "updates": false, "ready": null },
                "core": { "version": "0.1.22", "ready": null, "managed": null, "error": null, "updating": false },
                "checked": 1700000000,
                "checks": false,
                "checking": false
            }),
        ),
        (
            "telemetry",
            json!({
                "enabled": false,
                "setting": false,
                "sends": false,
                "off_because": "test",
                "endpoint": "https://invalid.example",
                "draft": {},
                "queued": [],
                "last_sent": null
            }),
        ),
        ("settings", json!({ "dark": true, "zoom": 1.0 })),
        ("keys", json!([{ "section": "spaces", "keys": "ctrl-tab", "action": "space.next" }])),
        ("props", json!({ "overlay": "ks-overlay" })),
        ("feedbackPasteImage", Value::Null),
        ("feedbackAttachImages", json!([])),
        ("feedbackClearImages", Value::Null),
        ("remote.load", json!({ "remotes": [], "docker_remotes": [], "entries": [], "active_remote": null, "remote_errors": [], "active_remote_error": null })),
    ];

    let mut module = HostModule::new("herdr").declarations(declarations);

    for (name, value) in sync_values {
        let state = state.clone();
        let key = name.to_owned();
        module = module.function(name, move |_| {
            state.borrow_mut().called.insert(key.clone());
            Ok(to_host(&value))
        });
    }

    {
        let state = state.clone();
        module = module.function("feedbackPreview", move |a| {
            state.borrow_mut().called.insert("feedbackPreview".into());
            Ok(to_host(&json!({
                "available": true,
                "body": { "message": a.string(0)?, "email": a.string(1)? }
            })))
        });
    }
    {
        let state = state.clone();
        module = module.function("shared", move |a| {
            state.borrow_mut().called.insert("shared".into());
            Ok(state
                .borrow()
                .shared
                .get(a.string(0)?)
                .map(to_host)
                .unwrap_or(HostValue::Null))
        });
    }
    {
        let state = state.clone();
        module = module.function("setShared", move |a| {
            let mut s = state.borrow_mut();
            s.called.insert("setShared".into());
            s.shared.insert(a.string(0)?.to_owned(), from_host(a.value(1)?));
            Ok(HostValue::Null)
        });
    }

    for name in [
        "playSound",
        "run",
        "setAgentOrder",
        "setWindowTitle",
        "setBadge",
        "systemNotify",
        "withdrawSystemNotification",
        "presentUpdateNotes",
        "openOverlay",
        "closeOverlay",
        "notify",
        "remote.reconnectNow",
    ] {
        let state = state.clone();
        let key = name.to_owned();
        module = module.function(name, move |_| {
            state.borrow_mut().called.insert(key.clone());
            Ok(if name == "openOverlay" || name == "notify" {
                "ks-overlay-1".into()
            } else {
                HostValue::Null
            })
        });
    }

    let async_replies: Vec<(&str, Value)> = vec![
        ("exec", json!({ "code": 0, "stdout": "ok\n", "stderr": "" })),
        ("hc", json!({ "code": 0, "stdout": "0.1.22\n", "stderr": "" })),
        ("readTextFile", json!("{}")),
        ("writeTextFile", Value::Null),
        ("knownAgents", json!([])),
        ("pickFolder", Value::Null),
        ("pickFiles", Value::Null),
        ("feedbackPickImages", json!([])),
        ("sendFeedback", Value::Null),
        ("nextCommand", json!("focus")),
        ("nextSystemNotificationClick", json!({ "tag": "ks" })),
        ("remote.testConnection", json!({ "ok": true, "version": "0.1.22" })),
        ("remote.saveRemote", json!({})),
        ("remote.removeRemote", Value::Null),
        ("remote.setActiveRemote", Value::Null),
        ("remote.listDockerContainers", json!([])),
    ];
    for (name, reply) in async_replies {
        let state = state.clone();
        let key = name.to_owned();
        module = module.async_function(name, move |_| {
            state.borrow_mut().called.insert(key.clone());
            Ok(std::future::ready(Ok(to_host(&reply))))
        });
    }

    {
        let state = state.clone();
        module = module.cancellable_async_function(
            "watchFolder",
            HostValue::Array(vec![]),
            move |_| {
                state.borrow_mut().called.insert("watchFolder".into());
                Ok(std::future::pending::<herdr_shell::HostResult>())
            },
        );
    }

    module
}

struct ScratchDir(PathBuf);

impl ScratchDir {
    fn new(tag: &str) -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "herdr-kitchen-sink-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn parse_events(tree: &str) -> BTreeSet<String> {
    for line in tree.lines() {
        if let Some((_, rest)) = line.split_once("\"events:") {
            let payload = rest.split_once('"').map(|(p, _)| p).unwrap_or(rest);
            return payload
                .split(',')
                .filter(|token| !token.is_empty())
                .map(str::to_owned)
                .collect();
        }
    }
    panic!("missing `\"events:...\"` text node in render tree:\n{tree}");
}

fn declared_herdr_functions() -> BTreeSet<String> {
    let dts = include_str!("../defaults/herdr.d.ts");
    let mut names = BTreeSet::new();
    let mut ns: Option<String> = None;
    for line in dts.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("export namespace ")
            && let Some(name) = rest.split(|c: char| !c.is_ascii_alphanumeric() && c != '_').next()
            && !name.is_empty()
        {
            ns = Some(name.to_owned());
            continue;
        }
        if trimmed.starts_with('}') {
            ns = None;
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("export function ")
            && let Some(name) = rest.split(|c: char| !c.is_ascii_alphanumeric() && c != '_').next()
            && !name.is_empty()
        {
            let full = match &ns {
                Some(prefix) => format!("{prefix}.{name}"),
                None => name.to_owned(),
            };
            names.insert(full);
        }
    }
    assert!(
        !names.is_empty(),
        "failed to parse exported functions from defaults/herdr.d.ts"
    );
    names
}

#[gpui::test]
fn kitchen_sink_mod_loads_renders_and_handles_events(cx: &mut TestAppContext) {
    let issues = Arc::new(Mutex::new(Vec::<String>::new()));
    let _guard = tracing::subscriber::set_default(DiagnosticCollector {
        issues: issues.clone(),
    });

    cx.update(herdr_shell::init);

    let stub_state = Rc::new(RefCell::new(StubState::default()));
    let scratch = ScratchDir::new("main");
    let policy = Policy::new()
        .with_application("kitchen-sink")
        .with_capabilities(
            Capabilities::new()
                .storage(true)
                .clipboard_read(true)
                .clipboard_write(true),
        )
        .with_shared_storage_path(scratch.0.join("store.json"))
        .with_host_module(build_herdr_stub(stub_state.clone()))
        .expect("herdr stub matches defaults/herdr.d.ts");
    herdr_shell::policy::set_default(policy);

    let fixture_src = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/kitchen-sink");
    // Stage into a scratch directory so ShellRuntime::try_load does not write
    // gpui-kit.d.ts / jsconfig.json into the checked-in fixture folder.
    let fixture_dir = scratch.0.join("mod");
    std::fs::create_dir_all(&fixture_dir).unwrap();
    for entry in std::fs::read_dir(&fixture_src).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_file() {
            std::fs::copy(entry.path(), fixture_dir.join(entry.file_name())).unwrap();
        }
    }

    let runtime = ShellRuntime::new_isolated().expect("isolated shell runtime");
    let window_options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds(
            point(px(0.), px(0.)),
            size(px(1000.), px(800.)),
        ))),
        ..Default::default()
    };
    let window = cx
        .update(|cx| {
            cx.open_window(window_options, |window, cx| {
                runtime
                    .try_load(&fixture_dir, window, cx)
                    .expect("kitchen-sink mod failed to load")
            })
        })
        .expect("open headless test window");

    let mut context = VisualTestContext::from_window(window.into(), cx);
    let root: Entity<ShellRoot> = window.root(&mut context).unwrap();
    let view: Entity<ScriptView> = root.read_with(&context, |r, _| {
        r.content().clone().downcast().expect("ScriptView")
    });

    // GPUI reports focus and blur events only in an active test window.
    context.update(|window, _| window.activate_window());

    // Render initial frames and advance the test clock so timers & async tasks settle.
    for _ in 0..3 {
        context.update(|window, cx| window.draw(cx).clear(cx));
        context.executor().advance_clock(Duration::from_millis(5));
        context.run_until_parked();
    }

    let assert_clean = |ctx: &mut VisualTestContext| {
        let build_err = ctx.update(|_, cx| view.read(cx).build_error().map(str::to_owned));
        assert!(build_err.is_none(), "render/build error: {build_err:?}");
        let logged = issues.lock().unwrap().clone();
        assert!(
            logged.is_empty(),
            "JS/render errors or shell warnings logged:\n{}",
            logged.join("\n")
        );
    };
    assert_clean(&mut context);

    // Interactive target coordinates in top row:
    let btn_pt = point(px(60.), px(20.));
    let key_pt = point(px(180.), px(20.));
    let input_pt = point(px(300.), px(20.));
    let scroll_pt = point(px(420.), px(20.));
    let alt_focus_pt = point(px(540.), px(20.));
    let check_pt = point(px(660.), px(20.));
    let outside_pt = point(px(820.), px(20.));

    // 1. Hover & pinch over the button, then click and click outside.
    context.simulate_mouse_move(btn_pt, None, Modifiers::default());
    context.simulate_event(PinchEvent {
        position: btn_pt,
        delta: 0.25,
        modifiers: Modifiers::default(),
        phase: TouchPhase::Moved,
    });
    context.run_until_parked();
    context.update(|window, cx| window.draw(cx).clear(cx));

    context.simulate_mouse_down(btn_pt, MouseButton::Left, Modifiers::default());
    context.simulate_mouse_up(btn_pt, MouseButton::Left, Modifiers::default());
    context.simulate_mouse_move(outside_pt, None, Modifiers::default());
    context.simulate_mouse_down(outside_pt, MouseButton::Left, Modifiers::default());
    context.simulate_mouse_up(outside_pt, MouseButton::Left, Modifiers::default());
    context.run_until_parked();
    context.update(|window, cx| window.draw(cx).clear(cx));

    // 2. Click checkbox (on_change).
    context.simulate_mouse_down(check_pt, MouseButton::Left, Modifiers::default());
    context.simulate_mouse_up(check_pt, MouseButton::Left, Modifiers::default());
    context.run_until_parked();
    context.update(|window, cx| window.draw(cx).clear(cx));

    // 3. Focus the key target and send key_down, key_up, modifiers_changed, and bound action chord.
    context.simulate_mouse_down(key_pt, MouseButton::Left, Modifiers::default());
    context.simulate_mouse_up(key_pt, MouseButton::Left, Modifiers::default());
    context.run_until_parked();
    context.update(|window, cx| window.draw(cx).clear(cx));

    let a_key = Keystroke::parse("a").unwrap();
    context.simulate_event(KeyDownEvent {
        keystroke: a_key.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    context.simulate_event(KeyUpEvent { keystroke: a_key });
    context.simulate_event(ModifiersChangedEvent {
        modifiers: Modifiers { shift: true, ..Modifiers::default() },
        capslock: Default::default(),
    });
    context.simulate_keystrokes("ctrl-k");
    context.run_until_parked();
    context.update(|window, cx| window.draw(cx).clear(cx));

    // 4. Focus the Input, type into it (input change), then click alt focus target (blur).
    context.simulate_mouse_down(input_pt, MouseButton::Left, Modifiers::default());
    context.simulate_mouse_up(input_pt, MouseButton::Left, Modifiers::default());
    context.run_until_parked();
    context.update(|window, cx| window.draw(cx).clear(cx));
    context.simulate_input("xyz");
    context.run_until_parked();
    context.simulate_mouse_down(alt_focus_pt, MouseButton::Left, Modifiers::default());
    context.simulate_mouse_up(alt_focus_pt, MouseButton::Left, Modifiers::default());
    context.run_until_parked();
    context.update(|window, cx| window.draw(cx).clear(cx));
    context.update(|window, cx| window.draw(cx).clear(cx));

    // 5. Scroll wheel over the scroll target.
    context.simulate_mouse_move(scroll_pt, None, Modifiers::default());
    context.simulate_event(ScrollEvent {
        position: scroll_pt,
        delta: ScrollDelta::Pixels(point(px(0.), px(-24.))),
        modifiers: Modifiers::default(),
        touch_phase: TouchPhase::Moved,
        ..Default::default()
    });
    context.run_until_parked();
    context.update(|window, cx| window.draw(cx).clear(cx));

    assert_clean(&mut context);

    // Wait (with a bounded virtual-clock timeout) for timers and the async herdr
    // chain to finish and re-render `events:...`.
    let mut tree = String::new();
    let mut events = BTreeSet::new();
    let mut async_settled = false;
    for _ in 0..20 {
        context.executor().advance_clock(Duration::from_millis(5));
        context.run_until_parked();
        context.update(|window, cx| window.draw(cx).clear(cx));
        tree = context.update(|_, cx| {
            view.read(cx)
                .snapshot()
                .map(RenderSnapshot::debug_tree)
                .unwrap_or_default()
        });
        events = parse_events(&tree);
        if events.contains("timer-after") && events.contains("async-done") {
            async_settled = true;
            break;
        }
    }
    let expected_herdr_fns = declared_herdr_functions();
    let called_so_far = stub_state.borrow().called.clone();
    let missing_so_far: Vec<_> = expected_herdr_fns.difference(&called_so_far).cloned().collect();
    assert!(
        async_settled,
        "timed out waiting for async herdr chain (`async-done`) and timer (`timer-after`) to complete; recorded events: {events:?}; missing herdr calls: {missing_so_far:?}"
    );

    // Confirm the previously conditional Select popup content (`aria_selected` /
    // `aria_active_descendant`) actually rendered at runtime.
    assert!(
        tree.contains("\"Option 1\""),
        "expected Select popup content (`Option 1`) to render at runtime; tree:\n{tree}"
    );

    // Confirm our event handlers fired with real event payloads by matching exact
    // tokens parsed strictly from the `events:...` text node (never substring
    // matching against element IDs or labels in the rest of the debug tree).
    for expected in [
        "size-change",
        "timer-after",
        "async-done",
        "hover:true",
        "hover:false",
        "pinch:0.25:moved",
        "click:count=1:shift=false",
        "mouse-down",
        "mouse-up",
        "mouse-down-out",
        "check:true",
        "key-down:a",
        "key-up:a",
        "modifiers:shift=true",
        "action-ping",
        "input-focus",
        "input-change:seedxyz",
        "input-blur",
        "scroll:-24",
    ] {
        assert!(
            events.contains(expected),
            "expected exact event token `{expected}` in `events:...`; got: {events:?}"
        );
    }

    // 6. Close the mod and confirm async close(cx) completes cleanly with zero warnings/errors.
    context.update(|window, cx| {
        let deadline = Instant::now() + Duration::from_millis(500);
        runtime.close(&root, deadline, window, cx).detach();
    });
    context.executor().advance_clock(Duration::from_millis(5));
    context.run_until_parked();
    assert_eq!(
        stub_state.borrow().shared.get("ks-closed"),
        Some(&json!(true)),
        "expected async close(cx) to run to completion"
    );

    // Confirm every single exported function in defaults/herdr.d.ts was executed.
    let expected_herdr_fns = declared_herdr_functions();
    let called = stub_state.borrow().called.clone();
    let missing: Vec<_> = expected_herdr_fns.difference(&called).cloned().collect();
    assert!(
        missing.is_empty(),
        "kitchen-sink did not execute all declared `herdr` functions; missing: {missing:?} (called {}/{})",
        called.len(),
        expected_herdr_fns.len()
    );

    assert_clean(&mut context);
    context.update(|window, _| window.remove_window());
    context.run_until_parked();
}

/// Negative test: proves that a JS exception thrown inside `async close(cx)`
/// (which `herdr-shell` logs at `WARN`) is captured by `DiagnosticCollector`
/// even if the mod already wrote its completion marker before throwing.
#[gpui::test]
fn close_js_error_is_captured_by_harness(cx: &mut TestAppContext) {
    let issues = Arc::new(Mutex::new(Vec::<String>::new()));
    let _guard = tracing::subscriber::set_default(DiagnosticCollector {
        issues: issues.clone(),
    });

    cx.update(herdr_shell::init);
    let stub_state = Rc::new(RefCell::new(StubState::default()));
    let policy = Policy::new()
        .with_application("kitchen-sink-close-err")
        .with_host_module(build_herdr_stub(stub_state.clone()))
        .expect("herdr stub valid");
    herdr_shell::policy::set_default(policy);

    let scratch = ScratchDir::new("close-err");
    std::fs::write(
        scratch.0.join("main.js"),
        r#"
import { View, div } from "gpui-kit";
import { setShared } from "herdr";
export default class BrokenClose extends View {
  async close() {
    setShared("ks-closed", true);
    throw new Error("close exploded");
  }
  render() { return div().child("ok"); }
}
"#,
    )
    .unwrap();

    let runtime = ShellRuntime::new_isolated().expect("runtime");
    let window = cx
        .update(|cx| {
            cx.open_window(WindowOptions::default(), |window, cx| {
                runtime.try_load(&scratch.0, window, cx).expect("load")
            })
        })
        .expect("open window");
    let mut context = VisualTestContext::from_window(window.into(), cx);
    let root: Entity<ShellRoot> = window.root(&mut context).unwrap();

    context.update(|window, cx| {
        let deadline = Instant::now() + Duration::from_millis(500);
        runtime.close(&root, deadline, window, cx).detach();
    });
    context.run_until_parked();

    assert_eq!(stub_state.borrow().shared.get("ks-closed"), Some(&json!(true)));
    let logged = issues.lock().unwrap().clone();
    assert!(
        logged.iter().any(|m| m.contains("close exploded")),
        "expected DiagnosticCollector to capture View.close JS error, got: {logged:#?}"
    );

    context.update(|window, _| window.remove_window());
    context.run_until_parked();
}
