#[test]
fn dividers_follow_the_current_layout() {
    in_own_process("divider_interaction");
}

#[gpui::test]
fn divider_interaction(cx: &mut gpui::TestAppContext) {
    use gpui::{point, px, size, Background, Modifiers, MouseButton, VisualTestContext};
    use serde_json::json;
    if !running_alone("divider_interaction") { return; }

    let layout = |left: f32| json!({
        "id": "split", "type": "row", "titlebar": "none",
        "divider": { "color": "#00000000", "hover": "#2266aa", "active": "#cc3399" },
        "children": [
            { "id": "left", "type": "block", "size": { "px": left }, "content": { "mod": "divider-probe" } },
            { "id": "right", "type": "column", "divider": { "color": "#00000000", "hover": "#22aa66" }, "children": [
                { "id": "top", "type": "block", "size": { "px": 100 }, "content": { "mod": "divider-probe" } },
                { "id": "bottom", "type": "block", "content": { "mod": "divider-probe" } }
            ] }
        ]
    });
    let (view, cx) = open_window(cx, "divider-probe", "export default () => null;", layout(120.0));
    std::fs::write(crate::mods::app_dir().join("layouts/other.json"), layout(160.0).to_string()).unwrap();
    cx.simulate_resize(size(px(400.0), px(240.0)));

    let draw = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();
    };
    let active_line = |cx: &mut VisualTestContext| {
        draw(cx);
        cx.update(|window, _| {
            let color: Background = gpui::rgb(0xcc3399).into();
            window.painted_quads().iter().any(|quad| quad.background == color)
        })
    };
    let hovered = |cx: &mut VisualTestContext| {
        draw(cx);
        view.read_with(cx, |this, _| this.divider_hover.iter().any(|(id, index)| id == "split" && *index == 0))
    };
    let switch = |name, cx: &mut VisualTestContext| {
        view.update_in(cx, |this, window, cx| this.switch_layout(Some(name), window, cx));
    };

    draw(cx);
    let edge = point(px(119.0), px(90.0));
    cx.simulate_mouse_move(edge, None, Modifiers::default());
    assert!(hovered(cx));
    cx.simulate_mouse_move(point(px(122.0), px(100.0)), None, Modifiers::default());
    draw(cx);
    assert_eq!(view.read_with(cx, |this, _| this.divider_hover.len()), 2, "both handles cover the junction");
    cx.simulate_mouse_move(edge, None, Modifiers::default());
    switch("test", cx);
    assert!(hovered(cx), "reselecting the layout must keep hover under the stationary pointer");

    view.update_in(cx, |this, window, cx| this.run("layout.hide", json!({ "id": "right" }), window, cx));
    draw(cx);
    let elsewhere = point(px(200.0), px(90.0));
    cx.simulate_mouse_move(elsewhere, None, Modifiers::default());
    view.update_in(cx, |this, window, cx| this.run("layout.show", json!({ "id": "right" }), window, cx));
    assert!(!hovered(cx), "showing the divider again away from the pointer must clear its highlight");
    cx.simulate_mouse_move(edge, None, Modifiers::default());
    assert!(hovered(cx), "the shown divider still responds to hover");

    cx.simulate_mouse_down(edge, MouseButton::Left, Modifiers::default());
    assert!(active_line(cx), "the active color appears before the first drag motion");
    switch("other", cx);
    assert!(!active_line(cx), "the new layout's divider cannot inherit the old drag");
    cx.simulate_mouse_move(elsewhere, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(elsewhere, MouseButton::Left, Modifiers::default());
    assert_eq!(
        view.read_with(cx, |this, _| this.chrome.children()[0].size),
        Some(super::Span::Px { px: 160.0 }),
        "the remainder of that gesture cannot resize the new layout",
    );
}

#[test]
fn dragging_squeezed_layout_blocks_never_crashes() {
    in_own_process("squeezed_layout_drag");
}

#[gpui::test]
fn squeezed_layout_drag(cx: &mut gpui::TestAppContext) {
    use gpui::{point, px, size};
    use serde_json::json;
    if !running_alone("squeezed_layout_drag") { return; }
    let block = |id: &str, height: f32| json!({
        "id": id, "type": "block", "size": {"px": height}, "content": {"mod": "drag-probe"}
    });
    let layout = json!({"id": "root", "type": "row", "children": [
        {"id": "sidebar", "type": "column", "size": {"px": 268}, "resizable": false, "children": [
            block("brand", 46.0), block("button", 52.0),
            {"id": "lists", "type": "column", "divider": {"width": 1, "color": "border"}, "children": [
                block("heading", 34.0),
                {"id": "stack", "type": "stack", "children": [
                    {"id": "list", "type": "block", "content": {"mod": "drag-probe"}}
                ]},
                block("zero1", 0.0), block("zero2", 0.0), block("zero3", 0.0), block("zero4", 0.0), block("zero5", 0.0)
            ]},
            block("pendientes", 200.0), block("vistas", 46.0)
        ]}
    ]});
    let (view, cx) = open_window(cx, "drag-probe", "export default () => null;", layout.clone());
    for height in [800.0, 380.0, 344.0, 300.0] {
        cx.simulate_resize(size(px(900.0), px(height)));
        cx.update(|window, cx| window.draw(cx).clear(cx));
        view.update(cx, |this, _| {
            for (container, count) in [("sidebar", 4), ("lists", 6)] {
                for index in 0..count {
                    for y in [-2000.0, 0.0, 2000.0] {
                        this.chrome = serde_json::from_value(layout.clone()).unwrap();
                        let parent = this.chrome.find(container).unwrap();
                        let a = &parent.children()[index];
                        let b = &parent.children()[index + 1];
                        let bounds = this.bounds.borrow();
                        let total = f32::from(bounds[&a.id].size.height + bounds[&b.id].size.height) / super::settings::zoom();
                        drop(bounds);
                        let before = serde_json::to_value(parent).unwrap();
                        this.drag = Some(super::Drag { container: container.into(), index, axis: super::Axis::Column });
                        this.drag_to(point(px(100.0), px(y)));
                        let after = this.chrome.find(container).unwrap();
                        if container == "sidebar" || total <= 48.0 {
                            assert_eq!(serde_json::to_value(after).unwrap(), before, "{container}[{index}], height {height}");
                        } else {
                            for child in &after.children()[index..=index + 1] {
                                if let Some(super::Span::Px { px }) = child.size {
                                    assert!(px >= 0.0 && px <= total, "{}: {px} out of {total}", child.id);
                                }
                            }
                        }
                    }
                }
            }
            this.drag = None;
        });
    }
}

#[test]
fn divider_drags_respect_only_the_sizes_they_write() {
    in_own_process("divider_option_sizes");
}

#[gpui::test]
fn divider_option_sizes(cx: &mut gpui::TestAppContext) {
    use gpui::{Modifiers, MouseButton, VisualTestContext, point, px, size};
    use serde_json::json;
    if !running_alone("divider_option_sizes") { return; }

    let layout = json!({
        "id":"split", "type":"row", "titlebar":"none",
        "options":{"panel":{"kind":"switch","label":"Panel width","default":true,
            "set":{"on":{"panel":{"size":{"px":100}}}}}},
        "children":[
            {"id":"sidebar","type":"block","size":{"px":120},"content":{"mod":"divider-probe"}},
            {"id":"panel","type":"block","size":{"px":80},"content":{"mod":"divider-probe"}},
            {"id":"main","type":"block","content":{"mod":"divider-probe"}}
        ]
    });
    let (view, cx) = open_window(cx, "divider-probe", "export default () => null;", layout);
    cx.simulate_resize(size(px(600.0), px(240.0)));
    let drag = |cx: &mut VisualTestContext, id| {
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let edge = view.read_with(cx, |this, _| this.bounds.borrow()[id].right());
        let start = point(edge - px(1.0), px(90.0));
        let end = point(edge + px(40.0), px(90.0));
        cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(end, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
    };

    // Both sides are fixed widths, and an option holds the later one. The divider writes the earlier one.
    drag(cx, "sidebar");
    let changed = super::read_state("test");
    assert_eq!(changed.nodes["sidebar"].size, Some(super::Span::Px { px: 160.0 }));
    assert!(!changed.nodes.contains_key("panel"));
    view.read_with(cx, |this, _| {
        assert_eq!(this.shown_chrome().find("panel").unwrap().size, Some(super::Span::Px { px: 100.0 }));
        assert_eq!(this.chrome.find("panel").unwrap().size, Some(super::Span::Px { px: 80.0 }));
    });

    // The next divider would write the bound panel's width.
    drag(cx, "panel");
    assert_eq!(super::read_state("test"), changed);
}

#[test]
fn a_divider_beside_a_fixed_pane_resizes_only_its_pair() {
    use super::{Span, divider_spans};
    let px = |px| Some(Span::Px { px });
    let weight = |weight| Some(Span::Weight { weight });
    // A row 1500 wide: weighted panes of 300 and 200 (weights 3 and 2), then
    // the pair, 700 and 300. The pair's first pane grows to 750.
    let others = (5.0, 500.0);

    // Fixed then weighted: the weighted one gives up the 50, at the others' rate of 100 a weight.
    assert_eq!(divider_spans(px(700.0), weight(3.0), 750.0, 1000.0, others), (px(750.0), weight(2.5)));
    assert_eq!(divider_spans(px(700.0), None, 750.0, 1000.0, others), (px(750.0), weight(2.5)));
    // Weighted then fixed.
    assert_eq!(divider_spans(weight(7.0), px(300.0), 750.0, 1000.0, others), (weight(7.5), px(250.0)));
    // Two fixed panes keep their total, so the row has nothing to make up.
    assert_eq!(divider_spans(px(700.0), px(300.0), 750.0, 1000.0, others), (px(750.0), px(250.0)));
    assert_eq!(divider_spans(px(700.0), px(300.0), 749.6, 1000.0, others), (px(750.0), px(250.0)));
    // The only weighted pane of a row takes what is left at any weight.
    assert_eq!(divider_spans(px(700.0), weight(3.0), 750.0, 1000.0, (0.0, 0.0)), (px(750.0), None));
    assert_eq!(divider_spans(None, px(300.0), 750.0, 1000.0, (0.0, 0.0)), (None, px(250.0)));
    // Two weighted panes split the weight they had.
    assert_eq!(divider_spans(weight(3.0), None, 750.0, 1000.0, others), (weight(3.0), weight(1.0)));
    // A later fixed pane collapsed to no size is not opened by the drag.
    assert_eq!(divider_spans(px(200.0), px(0.0), 176.0, 200.0, others), (px(176.0), None));
    assert_eq!(divider_spans(px(200.0), px(1.0), 176.0, 201.0, others), (px(176.0), px(25.0)));
}

#[test]
fn a_divider_stops_at_the_limits_of_both_its_panes() {
    use super::divider_reach;
    let free = (None, None);
    // Each pane keeps 24 px.
    assert_eq!(divider_reach(300.0, 460.0, free, free), 300.0);
    assert_eq!(divider_reach(-50.0, 460.0, free, free), 24.0);
    assert_eq!(divider_reach(900.0, 460.0, free, free), 436.0);
    // The earlier pane's own min and max.
    assert_eq!(divider_reach(100.0, 460.0, (Some(150.0), None), free), 150.0);
    assert_eq!(divider_reach(400.0, 460.0, (None, Some(350.0)), free), 350.0);
    // The later pane's min: 200 and 260 with a min of 200 on the later one,
    // dragged 100 right, stops where the later pane is 200.
    assert_eq!(divider_reach(300.0, 460.0, free, (Some(200.0), None)), 260.0);
    // Its max: dragged 100 left with a max of 300, stops where it is 300.
    assert_eq!(divider_reach(100.0, 460.0, free, (None, Some(300.0))), 160.0);
    // Inside the later pane's limits nothing changes.
    assert_eq!(divider_reach(240.0, 460.0, free, (Some(200.0), Some(300.0))), 240.0);
    // Limits that cannot both hold: the earlier pane's win.
    assert_eq!(divider_reach(300.0, 460.0, (Some(280.0), None), (Some(200.0), None)), 280.0);
    // No limit takes a pane under the 24 px a drag leaves it.
    assert_eq!(divider_reach(300.0, 460.0, free, (None, Some(10.0))), 436.0);
}

#[test]
fn held_and_fixed_panes_are_left_out_of_the_weights_a_drag_measures() {
    use super::free_weights;
    let pane = |weight: f32, shown: f32, min: Option<f32>, max: Option<f32>| (weight, shown, min, max);
    // Panes that follow their weight are summed.
    assert_eq!(free_weights([pane(1.0, 225.0, None, None), pane(2.0, 450.0, None, None)].into_iter(), 1.0), (3.0, 675.0));
    // One at its min or its max is held, so it is left out. One clear of both is kept.
    assert_eq!(free_weights([pane(1.0, 400.0, Some(400.0), None), pane(1.0, 166.0, None, None)].into_iter(), 1.0), (1.0, 166.0));
    assert_eq!(free_weights([pane(1.0, 100.0, None, Some(100.0)), pane(1.0, 225.0, None, None)].into_iter(), 1.0), (1.0, 225.0));
    assert_eq!(free_weights([pane(1.0, 300.0, Some(200.0), Some(400.0))].into_iter(), 1.0), (1.0, 300.0));
    // Fixed panes (weight 0) and panes with no size on screen are left out.
    assert_eq!(free_weights([pane(0.0, 300.0, None, None), pane(1.0, 0.0, None, None)].into_iter(), 1.0), (0.0, 0.0));
    // Every pane held: nothing to measure against.
    assert_eq!(free_weights([pane(1.0, 400.0, Some(400.0), None)].into_iter(), 1.0), (0.0, 0.0));
    // Sizes on screen are divided by the zoom, and limits are compared unzoomed:
    // 800 on screen at zoom 2 is 400, which is at a min of 400 but clear of a min of 300.
    assert_eq!(free_weights([pane(1.0, 800.0, Some(400.0), None), pane(1.0, 450.0, None, None)].into_iter(), 2.0), (1.0, 225.0));
    assert_eq!(free_weights([pane(1.0, 800.0, Some(300.0), None)].into_iter(), 2.0), (1.0, 400.0));
}

#[test]
fn a_fixed_pane_divider_leaves_the_rest_of_the_row() {
    in_own_process("fixed_pane_divider_row");
}

#[gpui::test]
fn fixed_pane_divider_row(cx: &mut gpui::TestAppContext) {
    use gpui::{VisualTestContext, point, px, size};
    use serde_json::json;
    use super::Axis;
    if !running_alone("fixed_pane_divider_row") { return; }

    let block = |id: &str, extra: serde_json::Value| {
        let mut block = json!({"id": id, "type": "block", "content": {"mod": "divider-probe"}});
        if let Some(extra) = extra.as_object() {
            for (key, value) in extra { block[key.as_str()] = value.clone(); }
        }
        block
    };
    // Five panes along `kind` ("row" or "column"). `far`, `middle` and `right` take extra fields.
    let layout = |kind: &str, far: serde_json::Value, middle: serde_json::Value, right: serde_json::Value| json!({
        "id": "split", "type": kind, "titlebar": "none",
        "children": [
            block("far", far), block("left", json!({})),
            block("middle", middle), block("right", right), block("end", json!({}))
        ]
    });
    let fixed = |width: f32| json!({"size": {"px": width}});
    let (view, cx) = open_window(cx, "divider-probe", "export default () => null;", layout("row", json!({}), fixed(300.0), json!({})));
    cx.simulate_resize(size(px(1200.0), px(1200.0)));
    let draw = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();
    };
    // Every pane's two edges along the axis.
    let edges = |cx: &mut VisualTestContext, axis: Axis| {
        draw(cx);
        view.read_with(cx, |this, _| {
            let bounds = this.bounds.borrow();
            ["far", "left", "middle", "right", "end"].map(|id| match axis {
                Axis::Row => (f32::from(bounds[id].left()), f32::from(bounds[id].right())),
                Axis::Column => (f32::from(bounds[id].top()), f32::from(bounds[id].bottom())),
            })
        })
    };
    // Drags the divider after pane `index` by `by`, and returns every pane's edges before and after.
    let drag = |cx: &mut VisualTestContext, axis: Axis, index: usize, by: f32| {
        let before = edges(cx, axis);
        view.update(cx, |this, cx| {
            let to = px(before[index].1 + by);
            this.drag = Some(super::Drag { container: "split".into(), index, axis });
            this.drag_to(if axis == Axis::Row { point(to, px(90.0)) } else { point(px(90.0), to) });
            this.drag = None;
            cx.notify();
        });
        (before, edges(cx, axis))
    };
    let close = |a: (f32, f32), b: (f32, f32)| (a.0 - b.0).abs() <= 2.0 && (a.1 - b.1).abs() <= 2.0;
    // Drags the divider after pane `index` both ways. The divider follows the
    // pointer, and only the pane on each side of it changes.
    let check = |cx: &mut VisualTestContext, axis: Axis, index: usize, moves: [f32; 2], case: &str| {
        for by in moves {
            let (before, after) = drag(cx, axis, index, by);
            assert!((after[index].1 - before[index].1 - by).abs() <= 2.0, "{case}: the divider follows the pointer: {before:?} {after:?}");
            for pane in (0..5).filter(|pane| *pane != index && *pane != index + 1) {
                assert!(close(before[pane], after[pane]), "{case}: pane {pane} moved: {before:?} {after:?}");
            }
            assert!((after[index].0 - before[index].0).abs() <= 2.0, "{case}: the earlier pane's other edge moved: {before:?} {after:?}");
            assert!((after[index + 1].1 - before[index + 1].1).abs() <= 2.0, "{case}: the later pane's other edge moved: {before:?} {after:?}");
        }
    };
    let show = |cx: &mut VisualTestContext, layout: serde_json::Value| {
        view.update(cx, |this, _| this.chrome = serde_json::from_value(layout).unwrap());
    };

    for (kind, axis) in [("row", Axis::Row), ("column", Axis::Column)] {
        // A fixed pane among weighted ones: its far edge, then its near edge.
        show(cx, layout(kind, json!({}), fixed(300.0), json!({})));
        check(cx, axis, 2, [60.0, -90.0], "fixed then weighted");
        check(cx, axis, 1, [-60.0, 90.0], "weighted then fixed");

        // Two fixed panes side by side: the divider between them moves, nothing else does.
        show(cx, layout(kind, json!({}), fixed(300.0), fixed(260.0)));
        check(cx, axis, 2, [60.0, -90.0], "fixed then fixed");

        // Another weighted pane is held at its min, then at its max. It does not
        // follow its weight, so the neighbor's weight is measured without it.
        for (case, far) in [("a pane held at its min", json!({"min": 400})), ("a pane held at its max", json!({"max": 100}))] {
            show(cx, layout(kind, far, fixed(300.0), json!({})));
            let before = edges(cx, axis);
            let held = before[0].1 - before[0].0;
            assert!((held - if case.ends_with("min") { 400.0 } else { 100.0 }).abs() <= 2.0, "{case}: the pane is held: {before:?}");
            check(cx, axis, 2, [60.0, -90.0], case);
            check(cx, axis, 1, [-60.0, 90.0], case);
        }

        // The later fixed pane has a min of 200. Dragged 100 toward it, the
        // divider stops where that pane is 200, and the rest of the row stays.
        show(cx, layout(kind, json!({}), fixed(300.0), json!({"size": {"px": 260}, "min": 200})));
        let (before, after) = drag(cx, axis, 2, 100.0);
        assert!((after[2].1 - before[2].1 - 60.0).abs() <= 2.0, "the divider stops at the later pane's min: {before:?} {after:?}");
        for pane in [0, 1, 4] {
            assert!(close(before[pane], after[pane]), "pane {pane} moved: {before:?} {after:?}");
        }
        view.read_with(cx, |this, _| {
            assert_eq!(this.chrome.find("right").unwrap().size, Some(super::Span::Px { px: 200.0 }));
        });

        // The later fixed pane is collapsed to no size: the drag does not open it.
        show(cx, layout(kind, json!({}), fixed(300.0), fixed(0.0)));
        drag(cx, axis, 2, -40.0);
        view.read_with(cx, |this, _| {
            assert_eq!(this.chrome.find("middle").unwrap().size, Some(super::Span::Px { px: 260.0 }));
            assert_eq!(this.chrome.find("right").unwrap().size, Some(super::Span::Px { px: 0.0 }));
        });
    }
}
