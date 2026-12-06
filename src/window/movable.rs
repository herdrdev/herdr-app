//! Windows: overlays a mod opens with `kind: "window"`. They stay until
//! closed, move where they're dropped (a press anywhere the mod doesn't keep
//! for itself drags), and the one pressed last is on top. With a `key` a
//! window remembers its spot, and opening that key again replaces it; with
//! `keep` it also reopens on the next start, in the layout that opened it.
//! A layout switch closes them (they belong to their layout, like its mods).

use super::*;

/// How far the pointer moves before a press becomes a drag.
const DRAG_START: f32 = 4.0;
/// How much of a window stays on screen however far it's dragged, px.
const KEEP_SHOWN: f32 = 48.0;
pub(super) const MIN_SIZE: f32 = 120.0;

pub struct WinDrag {
    pub id: String,
    /// The pointer's offset from the window's top left.
    grab: Point<Pixels>,
    down: Point<Pixels>,
    pointer: Point<Pixels>,
    moving: bool,
    resize: Option<(ResizeEdge, Bounds<Pixels>)>,
}

fn resize_bounds(edge: ResizeEdge, bounds: Bounds<Pixels>, down: Point<Pixels>, pointer: Point<Pixels>, zoom: f32) -> (Point<Pixels>, Size<f32>) {
    let zoom = zoom.max(f32::EPSILON);
    let dx = f32::from(pointer.x - down.x) / zoom;
    let dy = f32::from(pointer.y - down.y) / zoom;
    let mut place = bounds.origin;
    let initial = size(f32::from(bounds.size.width) / zoom, f32::from(bounds.size.height) / zoom);
    let mut resized = initial;
    if matches!(edge, ResizeEdge::Left | ResizeEdge::TopLeft | ResizeEdge::BottomLeft) {
        resized.width = (initial.width - dx).max(MIN_SIZE);
        place.x += px((initial.width - resized.width) * zoom);
    }
    if matches!(edge, ResizeEdge::Right | ResizeEdge::TopRight | ResizeEdge::BottomRight) {
        resized.width = (initial.width + dx).max(MIN_SIZE);
    }
    if matches!(edge, ResizeEdge::Top | ResizeEdge::TopLeft | ResizeEdge::TopRight) {
        resized.height = (initial.height - dy).max(MIN_SIZE);
        place.y += px((initial.height - resized.height) * zoom);
    }
    if matches!(edge, ResizeEdge::Bottom | ResizeEdge::BottomLeft | ResizeEdge::BottomRight) {
        resized.height = (initial.height + dy).max(MIN_SIZE);
    }
    (place, resized)
}

// ---- windows.json: spots by key, and the kept windows of each layout

fn path() -> PathBuf {
    file("windows.json")
}

fn read() -> Value {
    std::fs::read_to_string(path()).ok().and_then(|s| serde_json::from_str(&s).ok()).filter(Value::is_object).unwrap_or_else(|| json!({}))
}

fn edit(f: impl FnOnce(&mut Value)) {
    let mut v = read();
    f(&mut v);
    if let Ok(s) = serde_json::to_string_pretty(&v) {
        let _ = crate::persist::write_atomic(&path(), s + "\n");
    }
}

pub fn place_of(key: &str) -> Option<Point<Pixels>> {
    let p = read().get("places")?.get(key)?.as_array()?.clone();
    Some(point(px(p.first()?.as_f64()? as f32), px(p.get(1)?.as_f64()? as f32)))
}

fn remember(key: &str, at: Point<Pixels>) {
    edit(|v| v["places"][key] = json!([f32::from(at.x).round(), f32::from(at.y).round()]));
}

pub fn keep(layout: &str, key: &str, spec: &Value) {
    edit(|v| v["kept"][layout][key] = spec.clone());
}

pub fn forget(layout: &str, key: &str) {
    if read().get("kept").and_then(|k| k.get(layout)).and_then(|l| l.get(key)).is_none() {
        return;
    }
    edit(|v| {
        if let Some(l) = v["kept"].get_mut(layout).and_then(Value::as_object_mut) {
            l.remove(key);
        }
    });
}

fn kept(layout: &str) -> Vec<Value> {
    read().get("kept").and_then(|k| k.get(layout)).and_then(Value::as_object).map(|l| l.values().cloned().collect()).unwrap_or_default()
}

impl AppWindow {
    /// The windows a layout keeps, reopened (at start, or on switching to it).
    pub(super) fn open_kept_windows(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for spec in kept(&self.layout_name) {
            self.open_overlay(mods::new_overlay_id(), spec, window, cx);
        }
    }

    /// Leaving a layout: its windows close (the kept ones come back with it).
    pub(super) fn close_windows(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The layout's windows go with it; the app's own (What's new) stay.
        let ids: Vec<String> = self.overlays.iter().filter(|o| o.kind == OverlayKind::Window && !o.frame).map(|o| o.id.clone()).collect();
        for id in ids {
            self.remove_overlay(&id, window, cx);
        }
    }

    /// A window at its spot: where it was dropped, else centered once its size
    /// is known (it stays invisible until then), always partly on screen.
    pub(super) fn render_window(&self, o: &Overlay, body: Stateful<Div>, viewport: Size<Pixels>, cx: &mut Context<Self>) -> AnyElement {
        let measured = self.bounds.borrow().get(&o.slot).map(|b| b.size);
        let size = measured.unwrap_or_default();
        let at = match (&self.win_drag, o.place) {
            (Some(d), _) if d.id == o.id && d.moving && d.resize.is_none() => d.pointer - d.grab,
            (_, Some(p)) => p,
            _ => point((viewport.width - size.width) / 2.0, (viewport.height - size.height) / 2.0),
        };
        let keep = px(KEEP_SHOWN);
        let x = at.x.min(viewport.width - keep).max(keep - size.width);
        let y = at.y.min(viewport.height - keep).max(keep - size.height);
        let measure = {
            let (bounds, slot, known) = (self.bounds.clone(), o.slot.clone(), measured.is_some());
            canvas(
                move |b, window, _| {
                    if !known {
                        window.request_animation_frame();
                    }
                    bounds.borrow_mut().insert(slot, b);
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full()
        };
        let (raise, press) = (o.id.clone(), o.id.clone());
        let mut body = body
            .relative()
            .child(measure)
            // Pressed anywhere, even on the mod's own controls: to the front.
            .capture_any_mouse_down(cx.listener(move |this, _, _, cx| this.raise_window(&raise, cx)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.window_press(&press, ev.position, cx);
                }),
            );
        if o.resizable {
            let hit = settings::z(6.0);
            let grip = |part: &'static str, edge: ResizeEdge, cursor: CursorStyle| {
                let id = o.id.clone();
                div()
                    .id(SharedString::from(format!("ov-rz-{id}-{part}")))
                    .absolute()
                    .occlude()
                    .cursor(cursor)
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.window_resize_press(&id, edge, ev.position, cx);
                    }))
            };
            body = body
                .child(grip("top", ResizeEdge::Top, CursorStyle::ResizeUpDown).top_0().left(hit).right(hit).h(hit))
                .child(grip("bottom", ResizeEdge::Bottom, CursorStyle::ResizeUpDown).bottom_0().left(hit).right(hit).h(hit))
                .child(grip("left", ResizeEdge::Left, CursorStyle::ResizeLeftRight).left_0().top(hit).bottom(hit).w(hit))
                .child(grip("right", ResizeEdge::Right, CursorStyle::ResizeLeftRight).right_0().top(hit).bottom(hit).w(hit))
                .child(grip("top-left", ResizeEdge::TopLeft, CursorStyle::ResizeUpLeftDownRight).top_0().left_0().size(hit * 2.0))
                .child(grip("top-right", ResizeEdge::TopRight, CursorStyle::ResizeUpRightDownLeft).top_0().right_0().size(hit * 2.0))
                .child(grip("bottom-left", ResizeEdge::BottomLeft, CursorStyle::ResizeUpRightDownLeft).bottom_0().left_0().size(hit * 2.0))
                .child(grip("bottom-right", ResizeEdge::BottomRight, CursorStyle::ResizeUpLeftDownRight).bottom_0().right_0().size(hit * 2.0));
        }
        div().absolute().left(x).top(y).when(measured.is_none(), |d| d.opacity(0.0)).child(body).into_any_element()
    }

    fn raise_window(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(i) = self.overlays.iter().position(|o| o.id == id) else { return };
        if i + 1 < self.overlays.len() {
            let o = self.overlays.remove(i);
            self.overlays.push(o);
            cx.notify();
        }
    }

    fn window_press(&mut self, id: &str, at: Point<Pixels>, cx: &mut Context<Self>) {
        // A terminal in the window keeps its presses (selecting text).
        let on_terminal = self.overlays.iter().find(|o| o.id == id).and_then(|o| o.layout.as_ref()).is_some_and(|l| {
            let bounds = self.bounds.borrow();
            l.visible_blocks().iter().any(|n| matches!(n.content(), Some(Content::Terminal { .. })) && bounds.get(&n.id).is_some_and(|b| b.contains(&at)))
        });
        if on_terminal {
            return;
        }
        let Some(b) = self.bounds.borrow().get(&format!("overlay:{id}")).copied() else { return };
        self.win_drag = Some(WinDrag { id: id.to_owned(), grab: at - b.origin, down: at, pointer: at, moving: false, resize: None });
        cx.notify();
    }

    pub(super) fn window_resize_press(&mut self, id: &str, edge: ResizeEdge, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(bounds) = self.bounds.borrow().get(&format!("overlay:{id}")).copied() else { return };
        // The measured canvas is inside the window's 1px border; bare frames have none.
        let border = if self.overlays.iter().find(|o| o.id == id).is_some_and(|o| o.bare) { px(0.0) } else { settings::z(1.0) };
        let bounds = Bounds::new(bounds.origin - point(border, border), size(bounds.size.width + border * 2.0, bounds.size.height + border * 2.0));
        self.win_drag = Some(WinDrag { id: id.to_owned(), grab: at - bounds.origin, down: at, pointer: at, moving: false, resize: Some((edge, bounds)) });
        cx.notify();
    }

    fn window_move(&mut self, at: Point<Pixels>, pressed: bool, cx: &mut Context<Self>) {
        let Some(d) = &mut self.win_drag else { return };
        if !pressed {
            self.win_drag = None;
            cx.notify();
            return;
        }
        d.pointer = at;
        if let Some((edge, bounds)) = d.resize {
            if at != d.down {
                d.moving = true;
                let (place, size) = resize_bounds(edge, bounds, d.down, at, settings::zoom());
                if let Some(o) = self.overlays.iter_mut().find(|o| o.id == d.id) {
                    o.place = Some(place);
                    o.size = size;
                }
                cx.notify();
            }
            return;
        }
        let dist = f32::from((at.x - d.down.x).abs()).max(f32::from((at.y - d.down.y).abs()));
        if d.moving || dist >= DRAG_START {
            d.moving = true;
            cx.notify();
        }
    }

    /// Ends a press: a drag leaves the window there (and remembers it under its
    /// key); returns true so the release doesn't also click what's under it.
    fn window_release(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(d) = self.win_drag.take() else { return false };
        cx.notify();
        if !d.moving {
            return false;
        }
        if d.resize.is_some() {
            return true;
        }
        let at = d.pointer - d.grab;
        if let Some(o) = self.overlays.iter_mut().find(|o| o.id == d.id) {
            o.place = Some(at);
            if let Some(k) = &o.key {
                remember(k, at);
            }
        }
        true
    }

    /// While a window is pressed: follows the pointer anywhere in the app.
    pub(super) fn window_tracker(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.win_drag.as_ref()?;
        let this = cx.entity().downgrade();
        Some(
            canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    let t = this.clone();
                    window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                        if phase == DispatchPhase::Capture {
                            let _ = t.update(cx, |this, cx| this.window_move(ev.position, ev.pressed_button == Some(MouseButton::Left), cx));
                        }
                    });
                    let t = this.clone();
                    window.on_mouse_event(move |ev: &MouseUpEvent, phase, _, cx| {
                        if phase == DispatchPhase::Capture && ev.button == MouseButton::Left && t.update(cx, |this, cx| this.window_release(cx)).unwrap_or(false) {
                            cx.stop_propagation();
                        }
                    });
                },
            )
            .absolute()
            .size_full()
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::resize_bounds;
    use gpui::{Bounds, Pixels, ResizeEdge, point, px, size};

    fn bounds() -> Bounds<Pixels> {
        Bounds::new(point(px(100.0), px(80.0)), size(px(300.0), px(220.0)))
    }

    #[test]
    fn resize_right_grows_width_without_moving_origin() {
        let (place, resized) = resize_bounds(
            ResizeEdge::Right,
            bounds(),
            point(px(400.0), px(190.0)),
            point(px(440.0), px(190.0)),
            1.0,
        );

        assert_eq!(place, point(px(100.0), px(80.0)));
        assert_eq!(resized, size(340.0, 220.0));
    }

    #[test]
    fn resize_top_left_keeps_right_and_bottom_fixed() {
        let (place, resized) = resize_bounds(
            ResizeEdge::TopLeft,
            bounds(),
            point(px(100.0), px(80.0)),
            point(px(140.0), px(110.0)),
            1.0,
        );

        assert_eq!(place, point(px(140.0), px(110.0)));
        assert_eq!(resized, size(260.0, 190.0));
    }

    #[test]
    fn resize_clamps_and_converts_physical_delta_at_zoom() {
        let (place, resized) = resize_bounds(
            ResizeEdge::TopLeft,
            bounds(),
            point(px(100.0), px(80.0)),
            point(px(500.0), px(480.0)),
            1.0,
        );

        assert_eq!(place, point(px(280.0), px(180.0)));
        assert_eq!(resized, size(120.0, 120.0));

        let zoomed = Bounds::new(point(px(100.0), px(80.0)), size(px(600.0), px(440.0)));
        let (_, resized) = resize_bounds(
            ResizeEdge::Right,
            zoomed,
            point(px(700.0), px(300.0)),
            point(px(740.0), px(300.0)),
            2.0,
        );
        assert_eq!(resized.width, 320.0);
    }
}
