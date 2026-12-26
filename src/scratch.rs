//! The scratch space (macOS): with `quick_terminal.scratch`, the quick terminal
//! key drops down a panel of its own instead of the main window. It starts
//! one shell in the home folder and splits like a tab. Its terminals are
//! ordinary core terminals without a space, so the main window lists the
//! agents in them; `scratch.keep` moves them into a tab there.

use std::cell::RefCell;
use std::sync::Arc;

use gpui::*;
use herdr_shell::action::ShellAction;
use serde_json::json;

use crate::hc::Core;
use crate::terminal::{TerminalEvent, TerminalView};

/// The label that marks a scratch terminal in core; its value is the id of the Herdr process that owns it.
pub const LABEL: &str = "herdr.scratch";

thread_local! {
    static SCRATCH: RefCell<Option<Scratch>> = const { RefCell::new(None) };
    /// The scratch terminals' addresses, readable while the panel is being updated.
    static ADDRESSES: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

#[derive(Clone)]
struct Scratch {
    window: WindowHandle<ScratchWindow>,
    #[cfg(target_os = "macos")]
    panel: gpui_macos::QuickPanel,
}

pub fn on() -> bool {
    cfg!(target_os = "macos") && !crate::quick::on() && crate::settings::get().quick_terminal.as_ref().is_some_and(|q| q.scratch)
}

/// `app.toggle` while the scratch space is on: down, or away when it's down.
pub fn toggle(core: Arc<Core>, cx: &mut App) {
    let Some(scratch) = SCRATCH.with(|s| s.borrow().clone()) else {
        open(core, cx);
        return;
    };
    #[cfg(target_os = "macos")]
    {
        let panel = scratch.panel;
        if panel.shown() {
            let slide = crate::quick::wanted().slide;
            cx.foreground_executor().spawn(async move { panel.hide(slide) }).detach();
            return;
        }
    }
    show(&scratch, None, cx);
}

/// The terminals in the scratch space, for the main window's agent list.
pub fn addresses() -> Vec<String> {
    ADDRESSES.with(|a| a.borrow().clone())
}

/// Settings changed: its terminals take the new look and size, as the main window's do.
pub fn restyle(cx: &mut App) {
    let Some(scratch) = SCRATCH.with(|s| s.borrow().clone()) else { return };
    let _ = scratch.window.update(cx, |this, window, cx| {
        for view in this.root.as_ref().map(Node::leaves).unwrap_or_default() {
            view.read(cx).refresh_theme();
        }
        window.refresh();
    });
}

/// Brings the scratch space down with `address`'s terminal taking the keys;
/// false when it isn't one of its terminals.
pub fn reveal(address: &str, cx: &mut App) -> bool {
    let Some(scratch) = SCRATCH.with(|s| s.borrow().clone()).filter(|_| ADDRESSES.with(|a| a.borrow().iter().any(|t| t == address))) else {
        return false;
    };
    show(&scratch, Some(address), cx);
    true
}

/// The scratch terminals `movable` accepts, taken out of the panel for
/// `scratch.keep`, which then hides it; the rest stay in it.
pub fn take(cx: &mut App, movable: impl Fn(&str) -> bool) -> Vec<String> {
    let Some(scratch) = SCRATCH.with(|s| s.borrow().clone()) else { return Vec::new() };
    let taken: Vec<String> = scratch
        .window
        .update(cx, |this, _, cx| {
            let mut taken = Vec::new();
            for view in this.root.as_ref().map(Node::leaves).unwrap_or_default() {
                let address = view.read(cx).address.clone();
                if !movable(&address) {
                    continue;
                }
                this.root = this.root.take().and_then(|r| r.remove(view.entity_id()));
                this.subscriptions.remove(&view.entity_id());
                ADDRESSES.with(|a| a.borrow_mut().retain(|t| *t != address));
                taken.push(address);
            }
            cx.notify();
            taken
        })
        .unwrap_or_default();
    #[cfg(target_os = "macos")]
    if !taken.is_empty() {
        let panel = scratch.panel;
        let slide = crate::quick::wanted().slide;
        cx.foreground_executor().spawn(async move { panel.hide(slide) }).detach();
    }
    taken
}

/// Ends scratch terminals whose Herdr is gone (it crashed or was force-quit
/// before `quit` ran); another Herdr's stay. Once, from the first listing.
pub fn sweep(live: &std::collections::HashMap<String, serde_json::Value>, core: Arc<Core>, cx: &App) {
    thread_local! {
        static SWEPT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    if SWEPT.replace(true) {
        return;
    }
    let orphans: Vec<String> = live
        .iter()
        // Another machine's (`vps/t7`) process ids aren't this machine's.
        .filter(|(address, _)| !address.contains('/'))
        .filter(|(_, t)| {
            let owner = t.pointer(&format!("/labels/{LABEL}")).and_then(serde_json::Value::as_str).and_then(|p| p.parse::<u32>().ok());
            owner.is_some_and(|pid| pid != std::process::id() && !alive(pid))
        })
        .map(|(address, _)| address.clone())
        .collect();
    if orphans.is_empty() {
        return;
    }
    cx.background_executor()
        .spawn(async move {
            for address in orphans {
                let _ = core.call("terminal.kill", json!({ "terminal": address }));
            }
        })
        .detach();
}

#[cfg(unix)]
fn alive(pid: u32) -> bool {
    // Signal 0 checks the process exists; EPERM means it does, under another user.
    unsafe { libc::kill(pid as libc::pid_t, 0) == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM) }
}

#[cfg(not(unix))]
fn alive(_: u32) -> bool {
    true
}

/// Ends the scratch terminals as the app quits: a scratch space doesn't outlive Herdr.
pub fn quit(cx: &App) {
    let Some(scratch) = SCRATCH.with(|s| s.borrow().clone()) else { return };
    let Ok(this) = scratch.window.read(cx) else { return };
    for view in this.root.as_ref().map(Node::leaves).unwrap_or_default() {
        let _ = this.core.call_timeout("terminal.kill", json!({ "terminal": view.read(cx).address }), std::time::Duration::from_millis(100));
    }
}

fn open(core: Arc<Core>, cx: &mut App) {
    let app_id = std::env::var("HERDR_APP_ID").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "herdr-app".into());
    let options = WindowOptions { kind: WindowKind::PopUp, titlebar: None, show: false, focus: false, is_movable: false, app_id: Some(app_id), ..Default::default() };
    let window = match cx.open_window(options, |_, cx| cx.new(|cx| ScratchWindow { core, root: None, focus: cx.focus_handle(), subscriptions: Default::default() })) {
        Ok(window) => window,
        Err(e) => {
            tracing::error!("cannot open the scratch space: {e:#}");
            return;
        }
    };
    #[cfg(target_os = "macos")]
    {
        let panel = window.update(cx, |_, window, cx| {
            let panel = gpui_macos::QuickPanel::new(window)?;
            cx.observe_window_activation(window, |_, window, cx| focus_changed(window.is_window_active(), cx)).detach();
            Some(panel)
        });
        let Ok(Some(panel)) = panel else {
            tracing::error!("cannot make the scratch space a drop-down panel");
            let _ = window.update(cx, |_, window, _| window.remove_window());
            return;
        };
        let scratch = Scratch { window, panel };
        SCRATCH.with(|s| *s.borrow_mut() = Some(scratch.clone()));
        cx.foreground_executor()
            .spawn(async move {
                panel.style();
                panel.apart_from_app();
            })
            .detach();
        show(&scratch, None, cx);
    }
}

/// Down, with `address`'s terminal (else the last focused one) taking the keys.
fn show(scratch: &Scratch, address: Option<&str>, cx: &mut App) {
    let _ = scratch.window.update(cx, |this, window, cx| {
        if this.root.is_none() {
            this.start(Axis::Row, window, cx);
        }
        let leaf = address.and_then(|address| this.root.as_ref()?.leaves().into_iter().find(|v| v.read(cx).address == address));
        match leaf {
            Some(view) => view.read(cx).focus_handle().clone().focus(window, cx),
            None => this.focus_some(window, cx),
        }
    });
    #[cfg(target_os = "macos")]
    {
        let panel = scratch.panel;
        cx.foreground_executor()
            .spawn(async move {
                let q = crate::quick::wanted();
                panel.hide_on_click_elsewhere(q.auto_hide.then_some(q.slide));
                panel.show(q.height.clamp(0.1, 1.0), q.fullscreen, q.slide);
            })
            .detach();
    }
}

fn focus_changed(active: bool, cx: &mut App) {
    if active || !crate::quick::wanted().auto_hide {
        return;
    }
    #[cfg(target_os = "macos")]
    if let Some(scratch) = SCRATCH.with(|s| s.borrow().clone()) {
        let panel = scratch.panel;
        let slide = crate::quick::wanted().slide;
        cx.foreground_executor().spawn(async move { panel.hide(slide) }).detach();
    }
    let _ = cx;
}

#[derive(Clone, Copy, PartialEq)]
enum Axis {
    Row,
    Column,
}

enum Node {
    Leaf(Entity<TerminalView>),
    Split(Axis, Vec<Node>),
}

impl Node {
    fn leaves(&self) -> Vec<Entity<TerminalView>> {
        match self {
            Node::Leaf(v) => vec![v.clone()],
            Node::Split(_, kids) => kids.iter().flat_map(Node::leaves).collect(),
        }
    }

    /// Puts `new` beside `at`, in `axis`.
    fn split(&mut self, at: EntityId, axis: Axis, new: Entity<TerminalView>) -> bool {
        match self {
            Node::Leaf(v) if v.entity_id() == at => {
                let old = std::mem::replace(self, Node::Split(axis, Vec::new()));
                *self = Node::Split(axis, vec![old, Node::Leaf(new)]);
                true
            }
            Node::Leaf(_) => false,
            Node::Split(own, kids) => {
                let Some(i) = kids.iter().position(|k| matches!(k, Node::Leaf(v) if v.entity_id() == at)) else {
                    return kids.iter_mut().any(|k| k.split(at, axis, new.clone()));
                };
                if *own == axis {
                    kids.insert(i + 1, Node::Leaf(new));
                    true
                } else {
                    kids[i].split(at, axis, new)
                }
            }
        }
    }

    /// Takes `gone` out; None when nothing is left.
    fn remove(self, gone: EntityId) -> Option<Node> {
        match self {
            Node::Leaf(v) => (v.entity_id() != gone).then_some(Node::Leaf(v)),
            Node::Split(axis, kids) => {
                let mut kids: Vec<Node> = kids.into_iter().filter_map(|k| k.remove(gone)).collect();
                match kids.len() {
                    0 => None,
                    1 => kids.pop(),
                    _ => Some(Node::Split(axis, kids)),
                }
            }
        }
    }

    fn render(&self, cx: &App) -> AnyElement {
        match self {
            Node::Leaf(v) => div().flex_1().min_w(px(0.)).min_h(px(0.)).overflow_hidden().child(crate::window::shown_terminal(v, cx)).into_any_element(),
            Node::Split(axis, kids) => {
                let line = crate::settings::color_or_literal("border");
                let mut box_ = div().flex_1().min_w(px(0.)).min_h(px(0.)).flex().gap(px(1.)).bg(line);
                box_ = if *axis == Axis::Row { box_.flex_row() } else { box_.flex_col() };
                box_.children(kids.iter().map(|k| k.render(cx))).into_any_element()
            }
        }
    }
}

pub struct ScratchWindow {
    core: Arc<Core>,
    root: Option<Node>,
    focus: FocusHandle,
    /// Each terminal's end, by its view.
    subscriptions: std::collections::HashMap<EntityId, Subscription>,
}

impl ScratchWindow {
    fn focused(&self, window: &Window, cx: &App) -> Option<Entity<TerminalView>> {
        let leaves = self.root.as_ref()?.leaves();
        leaves.iter().find(|v| v.read(cx).focus_handle().contains_focused(window, cx)).or(leaves.first()).cloned()
    }

    fn focus_some(&self, window: &mut Window, cx: &mut Context<Self>) {
        match self.focused(window, cx) {
            Some(view) => view.read(cx).focus_handle().clone().focus(window, cx),
            None => self.focus.focus(window, cx),
        }
    }

    /// A shell beside the focused terminal (in its folder), or the first one in the home folder.
    fn start(&mut self, axis: Axis, window: &mut Window, cx: &mut Context<Self>) {
        let beside = self.focused(window, cx);
        let cwd = beside.as_ref().and_then(|v| v.read(cx).cwd.clone()).unwrap_or_else(crate::mods::home).to_string_lossy().into_owned();
        let core = self.core.clone();
        let display = crate::terminal::initial_display(window);
        let run = cx.background_executor().spawn(async move { core.run(Vec::new(), Some(cwd), json!({ LABEL: std::process::id().to_string() }), None, Some((100, 30)), display) });
        cx.spawn_in(window, async move |this, cx| {
            let address = run.await;
            let _ = this.update_in(cx, |this, window, cx| match address {
                Ok(address) => this.add(address, beside.map(|v| v.entity_id()), axis, window, cx),
                Err(e) => tracing::error!("cannot start a scratch terminal: {e:#}"),
            });
        })
        .detach();
    }

    fn add(&mut self, address: String, beside: Option<EntityId>, axis: Axis, window: &mut Window, cx: &mut Context<Self>) {
        let core = self.core.clone();
        ADDRESSES.with(|a| a.borrow_mut().push(address.clone()));
        let view = cx.new(|cx| TerminalView::attach_with_mode(core, address, (100, 30), false, cx));
        let subscription = cx.subscribe_in(&view, window, |this, view, ev: &TerminalEvent, window, cx| {
            if matches!(ev, TerminalEvent::Ended) {
                this.root = this.root.take().and_then(|r| r.remove(view.entity_id()));
                let gone = view.read(cx).address.clone();
                ADDRESSES.with(|a| a.borrow_mut().retain(|t| *t != gone));
                if this.root.is_none() {
                    #[cfg(target_os = "macos")]
                    if let Some(scratch) = SCRATCH.with(|s| s.borrow().clone()) {
                        let panel = scratch.panel;
                        cx.foreground_executor().spawn(async move { panel.hide(false) }).detach();
                    }
                }
                this.focus_some(window, cx);
                cx.notify();
            }
        });
        self.subscriptions.insert(view.entity_id(), subscription);
        self.root = Some(match self.root.take() {
            None => Node::Leaf(view.clone()),
            Some(mut root) => {
                if beside.is_some_and(|at| root.split(at, axis, view.clone())) {
                    root
                } else {
                    Node::Split(axis, vec![root, Node::Leaf(view.clone())])
                }
            }
        });
        view.read(cx).focus_handle().clone().focus(window, cx);
        cx.notify();
    }

    fn kill_focused(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(view) = self.focused(window, cx) else { return };
        let (core, address) = (self.core.clone(), view.read(cx).address.clone());
        cx.background_executor()
            .spawn(async move {
                if let Err(e) = core.call("terminal.kill", json!({ "terminal": address })) {
                    tracing::error!("cannot close a scratch terminal: {e:#}");
                }
            })
            .detach();
    }

    fn go(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(leaves) = self.root.as_ref().map(Node::leaves) else { return };
        let Some(at) = self.focused(window, cx).and_then(|f| leaves.iter().position(|v| v.entity_id() == f.entity_id())) else { return };
        let next = (at as isize + step).rem_euclid(leaves.len() as isize) as usize;
        leaves[next].read(cx).focus_handle().clone().focus(window, cx);
    }

    /// Runs the key's command here; false when it's not the scratch space's to run.
    fn action(&mut self, id: &str, args: &serde_json::Value, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let (name, value) = id.split_once(':').unwrap_or((id, ""));
        let name = crate::keys::current(name);
        // The focused scratch terminal's own commands (select all, search, scroll, ...).
        if name.starts_with("terminal.") && !matches!(name.as_str(), "terminal.copy" | "terminal.paste" | "terminal.paste_image") {
            let Some(view) = self.focused(window, cx) else { return true };
            let result = match name.as_str() {
                "terminal.select_all" => Ok(view.update(cx, |v, cx| v.select_all(cx))),
                "terminal.search" => Ok(view.update(cx, |v, cx| v.open_search(window, cx))),
                "terminal.scroll" => crate::terminal::scroll_target(args).map(|target| view.update(cx, |v, cx| v.scroll_history(target, cx))),
                "terminal.send_key" => match args.get("keys").and_then(serde_json::Value::as_str) {
                    Some(keys) => view.update(cx, |v, cx| v.send_key(keys, cx)),
                    None => Err("terminal.send_key keys must be a string".into()),
                },
                "terminal.select" | "terminal.adjust_selection" | "terminal.clear_selection" => view.update(cx, |v, cx| v.selection_command(&name, args, cx)),
                // Others (peek, keep, pin, ...) name the main window's terminals.
                _ => Ok(()),
            };
            if let Err(error) = result {
                tracing::warn!("{name} in the scratch space: {error}");
            }
            return true;
        }
        match name.as_str() {
            "pane.split" => self.start(if value == "down" { Axis::Column } else { Axis::Row }, window, cx),
            "pane.close" | "tab.close" => self.kill_focused(window, cx),
            "pane.go" | "tab.next" => self.go(if matches!(value, "left" | "up") { -1 } else { 1 }, window, cx),
            "tab.prev" => self.go(-1, window, cx),
            "terminal.copy" => {
                if let Some(view) = self.focused(window, cx)
                    && !view.update(cx, |v, cx| v.copy(cx))
                {
                    cx.propagate();
                }
            }
            "terminal.paste" => {
                if let Some(view) = self.focused(window, cx) {
                    view.update(cx, |v, cx| v.paste(cx));
                }
            }
            "terminal.paste_image" => {
                if let Some(view) = self.focused(window, cx) {
                    view.update(cx, |v, cx| v.paste_image(cx));
                }
            }
            _ => return false,
        }
        true
    }

    /// The main window runs the keys the scratch space doesn't. App-wide ones
    /// (zoom, quit, `scratch.keep`) leave it down; the rest put it away and
    /// bring the main window to the front, where what they open shows.
    fn forward(name: String, args: serde_json::Value, cx: &mut App) {
        let current = crate::keys::current(name.split(':').next().unwrap_or(&name));
        if !matches!(current.as_str(), "app.zoom_in" | "app.zoom_out" | "app.zoom_reset" | "app.quit" | "scratch.keep") {
            // Put away without `hide`'s hiding of the app (no other Herdr window is up while
            // it's hidden), then unhidden: after Cmd-H, activating alone would leave it hidden.
            #[cfg(target_os = "macos")]
            let panel = SCRATCH.with(|s| s.borrow().clone()).map(|s| s.panel);
            cx.spawn(async move |cx| {
                #[cfg(target_os = "macos")]
                if let Some(panel) = panel {
                    panel.put_away();
                    gpui_macos::unhide_app();
                }
                cx.update(|cx| {
                    cx.activate(true);
                    if let Some(main) = cx.windows().into_iter().find_map(|w| w.downcast::<crate::window::AppWindow>()) {
                        let _ = main.update(cx, |_, window, _| window.activate_window());
                    }
                })
            })
            .detach();
        }
        crate::mods::request(crate::mods::Request::Run { name, args });
    }
}

impl Render for ScratchWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::terminal::next_frame(window.window_handle().window_id());
        div()
            .id("scratch")
            .track_focus(&self.focus)
            .key_context("Herdr")
            .size_full()
            .flex()
            .bg(crate::settings::color_or_literal("background"))
            .on_action(cx.listener(|this, a: &ShellAction, window, cx| {
                if !this.action(a.id(), &serde_json::Value::Null, window, cx) {
                    Self::forward(a.id().to_string(), serde_json::Value::Null, cx);
                }
            }))
            .on_action(cx.listener(|this, a: &crate::keys::CommandBinding, window, cx| {
                if let Ok((name, args)) = a.command() {
                    let value = ["direction", "value"].iter().find_map(|k| args.get(*k).and_then(serde_json::Value::as_str)).unwrap_or("");
                    if !this.action(&format!("{name}:{value}"), &args, window, cx) {
                        Self::forward(name, args, cx);
                    }
                }
            }))
            .children(self.root.as_ref().map(|r| r.render(cx)))
    }
}

#[cfg(test)]
mod tests {
    use super::{Axis, Node};
    use crate::terminal::TerminalView;
    use gpui::{AppContext, Entity, EntityId};

    #[gpui::test]
    fn splits_go_beside_the_pane_and_closing_one_collapses_its_split(cx: &mut gpui::TestAppContext) {
        let views: Vec<Entity<TerminalView>> = (1..=3)
            .map(|n| cx.new(|cx| TerminalView::attach_with_mode(crate::hc::offline(), format!("t{n}"), (40, 5), false, cx)))
            .collect();
        let ids: Vec<EntityId> = views.iter().map(|v| v.entity_id()).collect();
        let mut root = Node::Leaf(views[0].clone());
        assert!(root.split(ids[0], Axis::Row, views[1].clone()));
        assert!(root.split(ids[1], Axis::Column, views[2].clone()));
        assert_eq!(root.leaves().iter().map(|v| v.entity_id()).collect::<Vec<_>>(), ids);
        let root = root.remove(ids[1]).unwrap();
        assert!(matches!(&root, Node::Split(Axis::Row, kids) if kids.len() == 2 && kids.iter().all(|k| matches!(k, Node::Leaf(_)))));
        let root = root.remove(ids[0]).unwrap();
        assert!(matches!(root, Node::Leaf(ref v) if v.entity_id() == ids[2]));
        assert!(root.remove(ids[2]).is_none());
    }
}
