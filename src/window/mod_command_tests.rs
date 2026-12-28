#[test]
fn a_mod_command_can_target_one_pane_without_moving_focus() {
    in_own_process("mod_command_pane");
}

#[gpui::test]
fn mod_command_pane(cx: &mut gpui::TestAppContext) {
    use super::{Axis, Content, Node, Tab};
    use serde_json::{Value, json};
    if !running_alone("mod_command_pane") { return; }

    let reader = r#"
import { View, div } from "gpui-kit";
import { Input, InputState } from "gpui-base";
import { nextCommand, props, run, setShared } from "herdr";

export default class Reader extends View {
  init(_, cx) {
    const side = props().side;
    const received = [];
    this.field = InputState.new({ value: "" });
    this.field.on("change", () => setShared(side + ".query", this.field.value()));
    cx.spawn(async () => {
      for (;;) {
        const command = await nextCommand();
        received.push(command);
        setShared(side, received);
        if (command === "search") this.field.focus();
        if (command === "forward") run("reader.back", { pane: "left" });
      }
    });
  }
  render() { return div().size_full().child(Input.new(this.field)); }
}
"#;
    let (view, cx) = open_window(cx, "reader", reader, json!({
        "id": "main", "type": "block", "content": { "tab": "active" }
    }));
    let pane = |id| Node::block(id, Content::Mod { name: "reader".into(), props: json!({"side": id}) });
    view.update_in(cx, |this, window, cx| {
        window.activate_window();
        let mut tab = Tab::with_pane("tab", "", pane("left"));
        tab.root.split("left", Axis::Row, pane("right"), "row".into());
        this.model.add_space("space", "", "", tab);
        this.sync(window, cx);
    });
    let send = |cx: &mut gpui::VisualTestContext, name: &str, args: Value| {
        let (reply, result) = std::sync::mpsc::channel();
        let cmd = json!({"do": name, "args": args});
        view.update_in(cx, |this, window, cx| this.handle(super::Request::Control { cmd, reply }, window, cx));
        cx.run_until_parked();
        result.try_recv().unwrap()
    };
    let received = |side| crate::mods::shared(side).expect("reader received a command");
    let ok = json!({"ok": true});

    cx.run_until_parked();
    assert_eq!(send(cx, "reader.search", json!({"pane": "left"})), ok);
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.simulate_keystrokes("s e");
    assert_eq!(crate::mods::shared("left.query"), Some(json!("se")));
    assert_eq!(send(cx, "reader.toggle-source", json!({"pane": "right"})), ok);
    cx.simulate_keystrokes("a r");
    assert_eq!(crate::mods::shared("left.query"), Some(json!("sear")));
    assert_eq!(received("left"), json!(["search"]));
    assert_eq!(received("right"), json!(["toggle-source"]));
    assert_eq!(view.read_with(cx, |this, _| this.model.focused_pane()).as_deref(), Some("left"));

    for args in [json!({"pane": "missing"}), json!({"pane": 7}), json!({"pane": ""}), json!({"paen": "right"})] {
        let reply = send(cx, "reader.refresh", args.clone());
        assert!(reply["error"].is_string(), "{args} returned {reply}");
    }
    assert!(send(cx, "toast.refresh", json!({"pane": "right"}))["error"].is_string());
    assert_eq!(send(cx, "reader.refresh", Value::Null), ok);
    assert_eq!(received("left"), json!(["search", "refresh"]));
    assert_eq!(received("right"), json!(["toggle-source", "refresh"]));

    view.update_in(cx, |this, window, cx| {
        assert!(this.model.focus_pane("right"));
        this.sync(window, cx);
    });
    assert_eq!(send(cx, "reader.forward", json!({"pane": "right"})), ok);
    assert_eq!(received("left"), json!(["search", "refresh", "back"]));
    assert_eq!(received("right"), json!(["toggle-source", "refresh", "forward"]));
    assert_eq!(view.read_with(cx, |this, _| this.model.focused_pane()).as_deref(), Some("right"));

    assert_eq!(send(cx, "pane.zoom", json!({"pane": "right"})), ok);
    assert!(send(cx, "reader.hidden", json!({"pane": "left"}))["error"].is_string());
    assert_eq!(send(cx, "reader.visible", json!({"pane": null})), ok);
    assert_eq!(received("left"), json!(["search", "refresh", "back"]));
    assert_eq!(received("right"), json!(["toggle-source", "refresh", "forward", "visible"]));
}

#[test]
fn a_mod_command_needs_a_loaded_view() {
    in_own_process("mod_command_failed_load");
}

#[gpui::test]
fn mod_command_failed_load(cx: &mut gpui::TestAppContext) {
    use super::{Content, Node, Tab};
    use serde_json::json;
    if !running_alone("mod_command_failed_load") { return; }

    let (view, cx) = open_window(cx, "broken", "export default !!!", json!({
        "id": "main", "type": "block", "content": { "tab": "active" }
    }));
    view.update_in(cx, |this, window, cx| {
        let pane = Node::block("p1", Content::Mod { name: "broken".into(), props: json!({}) });
        this.model.add_space("space", "", "", Tab::with_pane("tab", "", pane));
        this.sync(window, cx);
        let copy = &this.copies["p1"];
        assert!(copy.root.is_none() && copy.error.is_some());
        for args in [json!({"pane": "p1"}), json!(null)] {
            let reply = this.run_as("broken.refresh", args, false, window, cx);
            assert!(reply["error"].is_string(), "{reply}");
        }
    });
}

#[test]
fn a_misspelled_command_keeps_its_name_in_the_error() {
    in_own_process("mod_command_unknown");
}

#[gpui::test]
fn mod_command_unknown(cx: &mut gpui::TestAppContext) {
    use serde_json::json;
    if !running_alone("mod_command_unknown") { return; }

    let (view, cx) = open_window(cx, "unused", "export default () => null;", json!({
        "id": "main", "type": "block", "content": { "tab": "active" }
    }));
    view.update_in(cx, |this, window, cx| {
        let reply = this.run_as("pnae.split", json!({"direction": "right"}), false, window, cx);
        assert!(reply["error"].as_str().unwrap().contains("unknown command \"pnae.split\""), "{reply}");
    });
}
