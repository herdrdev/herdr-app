#[test]
fn workspace_launch_passes_the_exact_space_to_local_terminals() {
    in_own_process("workspace_launch");
}

#[gpui::test]
fn workspace_launch(cx: &mut gpui::TestAppContext) {
    use serde_json::json;
    if !running_alone("workspace_launch") { return; }
    let probe = r#"
import { View } from "gpui-kit";
import { setShared, launchWorkspace } from "herdr";
export default class Probe extends View {
  init(_props, cx) {
    setShared("mm.catalog", {account:"a", companies:[{slug:"co", user:"me", role:"member"}]});
    cx.timer.after(5, cx => cx.spawn(async () => {
      const records = {};
      for (const id of ["abcdefghijklmno", "123456789012345"]) {
        const record = {account:"a", company:"co", project:"site", branch:"main", shared:true, hub:{account:"a", id}};
        const local = await launchWorkspace({name:"same",folder:"repo"}, record);
        records[JSON.stringify(["a", local])] = record;
      }
      setShared("mm.spaces", records);
    }));
  }
  render() { return null; }
}
"#;
    let (view, cx) = open_window(cx, "mm-new-space", probe, json!({"id":"test", "type":"block", "content":{"mod":"mm-new-space"}}));
    let (tx, received) = std::sync::mpsc::channel();
    view.update_in(cx, |this, _, _| {
        let mut n = 0;
        this.core = crate::hc::with_test_rpc(move |req| {
            if req["method"] != "terminal.run" { return Some(Ok(json!({}))); }
            n += 1;
            tx.send(req["params"]["env"]["MEGAMIND_SPACE"].clone()).unwrap();
            Some(Ok(json!({"address":format!("t{n}")})))
        });
        this.documents.entry(String::new()).or_default().available = true;
    });
    cx.run_until_parked();
    assert!(crate::mods::shared("mm.catalog").is_some());
    cx.executor().advance_clock(std::time::Duration::from_millis(10));
    cx.run_until_parked();
    let first = "co:abcdefghijklmno";
    let second = "co:123456789012345";
    assert_eq!(received.try_recv().unwrap(), first);
    assert_eq!(received.try_recv().unwrap(), second);
    let a = view.update_in(cx, |this, _, _| this.model.space_of(&this.model.pane_of("t1").unwrap()).unwrap().id.clone());
    for (command, args, expected) in [
        ("tab.new", json!({"space":a,"focus":false}), first),
        ("pane.split", json!({"direction":"right"}), second),
        ("terminal.open", json!({"place":"down"}), second),
        ("space.new", json!({"name":"same","folder":"repo"}), ""),
        ("tab.new", json!({}), ""),
    ] {
        view.update_in(cx, |this, window, cx| this.run(command, args, window, cx));
        cx.run_until_parked();
        assert_eq!(received.try_recv().unwrap(), expected, "{command}");
    }
    crate::mods::set_shared("mm.catalog".into(), json!({"account":"b", "companies":[{"slug":"co","user":"other"}]}));
    view.update_in(cx, |this, window, cx| this.run("tab.new", json!({"space":a}), window, cx));
    cx.run_until_parked();
    assert_eq!(received.try_recv().unwrap(), "");
}
