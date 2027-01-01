#[test]
fn floating_text_drags_select_and_headers_move() {
    in_own_process("floating_selection");
}

#[gpui::test]
fn floating_selection(cx: &mut gpui::TestAppContext) {
    use gpui::{point, px, size, Modifiers, MouseButton, VisualTestContext};
    use serde_json::json;
    if !running_alone("floating_selection") { return; }

    let script = r#"
import { View, div } from "gpui-kit";
import { TextView, v_flex, InputState, Input } from "gpui-base";
import { props } from "herdr";
export default class Probe extends View {
  init() { this.input = InputState.new({ value: "Editable sample" }); }
  render() {
    if (props()?.behind) return div().pt(220).child(TextView.markdown("behind", "Text under the floating header").selectable(true));
    return v_flex().w(240).h(160)
      .child(div().h(36).child("Drag header"))
      .child(div().h(80).child(TextView.markdown("doc", "Alpha first line\n\nBeta second line").selectable(true)))
      .child(Input.new(this.input).h(36));
  }
}
"#;
    let layout = json!({
        "id":"root", "type":"row", "titlebar":"none",
        "children":[{"id":"behind","type":"block","content":{"mod":"probe","props":{"behind":true}}},
                    {"id":"pane","type":"block","content":{"terminal":"t1"}}],
        "floating":[{"id":"card","edge":"left","align":"center","peek":170,"content":{"mod":"probe"}}]
    });
    let (view, cx) = open_window(cx, "probe", script, layout);
    cx.simulate_resize(size(px(1000.), px(600.)));
    view.update_in(cx, |this, window, cx| {
        this.focused_pane = Some("pane".into());
        this.terms["pane"].focus.focus(window, cx);
        this.open_overlay("card".into(), json!({"kind":"window","mod":"probe","width":250,"height":170}), window, cx);
    });
    let draw = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
    };
    draw(cx);
    draw(cx);
    for slot in ["overlay:card", "float:card"] {
        let origin = view.read_with(cx, |this, _| this.bounds.borrow()[slot].origin);
        if slot == "float:card" {
            let focused = |cx: &mut VisualTestContext| cx.update(|window, cx| view.read(cx).terms["pane"].focus.is_focused(window));
            cx.simulate_click(origin + point(px(30.), px(50.)), Modifiers::default());
            draw(cx);
            assert!(focused(cx), "a plain text click should return focus to the terminal");
            cx.simulate_click(origin + point(px(30.), px(132.)), Modifiers::default());
            draw(cx);
            cx.simulate_keystrokes(if cfg!(target_os = "macos") { "cmd-a cmd-c" } else { "ctrl-a ctrl-c" });
            cx.run_until_parked();
            let copied = cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
            assert_eq!(copied.as_deref(), Some("Editable sample"));
        }
        let drag = |cx: &mut VisualTestContext, from, to| {
            cx.simulate_mouse_down(origin + from, MouseButton::Left, Modifiers::default());
            draw(cx);
            cx.simulate_mouse_move(origin + to, MouseButton::Left, Modifiers::default());
            draw(cx);
            if slot == "float:card" {
                view.update(cx, |this, _| {
                    this.float_hover.remove("card");
                    assert_eq!(this.float_placements()["card"]["hovered"], true);
                });
            }
            cx.simulate_mouse_up(origin + to, MouseButton::Left, Modifiers::default());
            draw(cx);
        };
        if slot == "float:card" {
            drag(cx, point(px(30.), px(50.)), point(px(30.), px(51.)));
            cx.update(|window, cx| {
                assert!(gpui_base::TextSelection::selected_text(window, cx).is_empty());
                assert!(view.read(cx).terms["pane"].focus.is_focused(window), "a 1px movement without selected text should return focus to the terminal");
            });
        }
        for (y, end, expected) in [(50., 98., "first line Beta"), (132., 132., "sample")] {
            cx.update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(String::new())));
            drag(cx, point(px(12.), px(y)), point(px(200.), px(end)));
            assert_eq!(view.read_with(cx, |this, _| this.bounds.borrow()[slot].origin), origin, "{slot}");
            cx.simulate_keystrokes(if cfg!(target_os = "macos") { "cmd-c" } else { "ctrl-c" });
            let copied = cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text())).unwrap_or_default();
            assert!(copied.split_whitespace().collect::<Vec<_>>().join(" ").contains(expected), "{slot}: {copied:?}");
        }
        cx.simulate_mouse_down(origin + point(px(20.), px(16.)), MouseButton::Left, Modifiers::default());
        draw(cx);
        for y in [50., 190.] {
            cx.simulate_mouse_move(origin + point(px(90.), px(y)), MouseButton::Left, Modifiers::default());
            draw(cx);
            let selected = cx.update(|window, cx| gpui_base::TextSelection::selected_text(window, cx));
            assert!(selected.is_empty(), "{slot}: {selected:?}");
        }
        cx.simulate_mouse_up(origin + point(px(90.), px(190.)), MouseButton::Left, Modifiers::default());
        draw(cx);
        assert_ne!(view.read_with(cx, |this, _| this.bounds.borrow()[slot].origin), origin, "{slot}");
    }
}

#[test]
fn floating_layout_drags_after_closing_the_last_input() {
    in_own_process("floating_without_mods");
}

#[gpui::test]
fn floating_without_mods(cx: &mut gpui::TestAppContext) {
    use gpui::{point, px, Modifiers, MouseButton, VisualTestContext};
    use serde_json::json;
    if !running_alone("floating_without_mods") { return; }

    let script = r#"
import { View } from "gpui-kit";
import { InputState, Input } from "gpui-base";
export default class Probe extends View {
  init() { this.input = InputState.new(); }
  render() { return Input.new(this.input).w(180).h(40); }
}
"#;
    let layout = json!({"id":"root", "type":"row", "titlebar":"none", "children":[]});
    let (view, cx) = open_window(cx, "probe", script, layout.clone());
    let draw = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
    };
    view.update_in(cx, |this, window, cx| {
        this.open_overlay("input".into(), json!({"kind":"window","mod":"probe","width":200,"height":80}), window, cx);
    });
    draw(cx);
    draw(cx);
    let origin = |cx: &mut VisualTestContext, slot: &str| view.read_with(cx, |this, _| this.bounds.borrow()[slot].origin);
    let at = origin(cx, "overlay:input") + point(px(20.), px(20.));
    cx.simulate_click(at, Modifiers::default());
    view.update_in(cx, |this, window, cx| {
        assert!(gpui_base::GlobalState::is_text_selection_suppressed(cx));
        this.close_overlay("input", window, cx);
        this.open_overlay("bare".into(), json!({"kind":"window","layout":layout,"width":200,"height":80}), window, cx);
    });
    draw(cx);
    draw(cx);
    let start = origin(cx, "overlay:bare");
    let end = start + point(px(120.), px(60.));
    cx.simulate_mouse_down(start + point(px(20.), px(20.)), MouseButton::Left, Modifiers::default());
    draw(cx);
    cx.simulate_mouse_move(end, MouseButton::Left, Modifiers::default());
    draw(cx);
    cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
    draw(cx);
    assert_ne!(origin(cx, "overlay:bare"), start);
}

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

    // Both sides are fixed widths. The divider writes the earlier one.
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
fn a_pane_dropped_on_a_marked_place_gets_a_tab_of_its_own() {
    in_own_process("pane_drop_places");
}

#[gpui::test]
fn pane_drop_places(cx: &mut gpui::TestAppContext) {
    use gpui::{point, px, size, Background, Bounds, Modifiers, MouseButton, VisualTestContext};
    use serde_json::json;
    if !running_alone("pane_drop_places") { return; }

    // A bar of three places, 100px each: the pane's own space, sp2, and sp3 on another machine.
    let (view, cx) = open_window(cx, "drop-probe", r#"
import { View, div } from "gpui-kit";
import { h_flex } from "gpui-base";
export default class extends View {
  render() {
    return h_flex().size_full()
      .child(div().id("own").w(100).h_full().flex_none().pane_drop())
      .child(div().id("other").w(100).h_full().flex_none().pane_drop({ space: "sp2" }))
      .child(div().id("far").w(100).h_full().flex_none().pane_drop({ space: "sp3" }));
  }
}"#, json!({ "id": "root", "type": "column", "titlebar": "none", "children": [
        { "id": "bar", "type": "block", "size": { "px": 30 }, "content": { "mod": "drop-probe" } },
        { "id": "context", "type": "block", "content": { "tab": "active" } }
    ] }));
    cx.simulate_resize(size(px(600.0), px(400.0)));
    view.update_in(cx, |this, window, cx| {
        let mut tab = super::Tab::new("tb1", "", "p1", "t1");
        tab.root.split("p1", super::Axis::Row, crate::model::pane("p2", "t2"), "s1".into());
        tab.root.split("p2", super::Axis::Row, crate::model::pane("p3", "t3"), "s2".into());
        this.model.add_space("sp1", "one", "/tmp", tab);
        this.model.add_space_unshown("sp2", "two", "/tmp", super::Tab::new("tb2", "", "p4", "t4"));
        this.model.add_space_unshown("sp3", "far", "/tmp", super::Tab::new("tb3", "", "p5", "t5"));
        this.model.space_mut("sp3").unwrap().machine = Some("vps".into());
        this.documents.entry(String::new()).or_default().available = true;
        this.sync(window, cx);
    });
    let draw = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();
    };
    // Where the drop highlight is drawn, if anywhere.
    let lit = |cx: &mut VisualTestContext| {
        draw(cx);
        cx.update(|window, _| {
            let (scale, fill) = (window.scale_factor(), Background::from(super::c("accent").opacity(0.18)));
            window.painted_quads().iter().find(|quad| quad.background == fill)
                .map(|quad| quad.bounds.map(|v| v.as_f32() / scale))
        })
    };
    let place = |x: f32| Bounds::new(point(x, 0.), size(100., 30.));
    let (own, other, far, nowhere) = (point(px(50.), px(15.)), point(px(150.), px(15.)), point(px(250.), px(15.)), point(px(450.), px(15.)));
    let none = Modifiers::default();
    let grab = |pane: &'static str, cx: &mut VisualTestContext| {
        draw(cx);
        view.update_in(cx, |this, _, cx| this.pane_press(pane, nowhere, cx));
        assert!(view.read_with(cx, |this, _| this.pane_drag.is_some()), "{pane} can be dragged");
    };
    let tabs = |space: &str, cx: &mut VisualTestContext| view.read_with(cx, |this, _| {
        let space = this.model.space(space).unwrap();
        (space.tabs.iter().map(|t| crate::model::addresses(&t.root)).collect::<Vec<_>>(), space.active.clone())
    });

    // Another machine's space is no place for it: nothing lights up and nothing moves.
    grab("p3", cx);
    cx.simulate_mouse_move(far, MouseButton::Left, none);
    assert_eq!(lit(cx), None);
    cx.simulate_mouse_up(far, MouseButton::Left, none);
    // Released away from the place it last was over: nothing moves either.
    grab("p3", cx);
    cx.simulate_mouse_move(own, MouseButton::Left, none);
    assert_eq!(lit(cx), Some(place(0.)));
    cx.simulate_mouse_move(nowhere, MouseButton::Left, none);
    assert_eq!(lit(cx), None, "the highlight leaves with the pointer");
    cx.simulate_mouse_move(own, MouseButton::Left, none);
    cx.simulate_mouse_up(nowhere, MouseButton::Left, none);
    assert_eq!(lit(cx), None);
    assert_eq!(tabs("sp1", cx), (vec![vec!["t1".to_owned(), "t2".into(), "t3".into()]], Some("tb1".into())));

    // Onto another space: a tab of its own there, and the window stays here.
    grab("p3", cx);
    cx.simulate_mouse_move(other, MouseButton::Left, none);
    assert_eq!(lit(cx), Some(place(100.)));
    cx.simulate_mouse_up(other, MouseButton::Left, none);
    assert_eq!(lit(cx), None);
    assert_eq!(tabs("sp1", cx), (vec![vec!["t1".to_owned(), "t2".into()]], Some("tb1".into())));
    assert_eq!(tabs("sp2", cx), (vec![vec!["t4".to_owned()], vec!["t3".into()]], Some("tb2".into())));
    assert_eq!(view.read_with(cx, |this, _| this.model.active.clone()).as_deref(), Some("sp1"));

    // Onto its own space, as a tab bar marks itself: the new tab is shown.
    grab("p2", cx);
    cx.simulate_mouse_move(own, MouseButton::Left, none);
    assert_eq!(lit(cx), Some(place(0.)));
    cx.simulate_mouse_up(own, MouseButton::Left, none);
    let (shown, active) = tabs("sp1", cx);
    assert_eq!(shown, [["t1"], ["t2"]]);
    assert_eq!(active, view.read_with(cx, |this, _| this.model.tab_of("p2").map(|t| t.id.clone())));
    assert!(view.read_with(cx, |this, _| this.overlays.is_empty()), "no failure toast");
}
