//! How long a `LiveImage` feed lives, and who may connect one.

use super::reload_tasks::App;
use gpui::TestAppContext;

fn source(build: u32) -> String {
    format!(
        "import * as kit from \"gpui-kit\";\n\
         export default class Feed extends kit.View {{\n\
           init() {{ this.feed = kit.LiveImage.new(); this.build = {build}; }}\n\
           render() {{ return kit.div().child(`build ${{this.build}}`); }}\n\
         }}\n"
    )
}

#[gpui::test]
fn a_feed_lives_with_its_view(cx: &mut TestAppContext) {
    let mut app = App::new(cx, "live-image-lives", &source(1));
    let _views = app.copies(1);
    app.settle();
    assert_eq!(crate::live_image::live_count(), 1);
}

#[gpui::test]
fn release_ends_the_feed(cx: &mut TestAppContext) {
    let mut app = App::new(
        cx,
        "live-image-release",
        "import * as kit from \"gpui-kit\";\n\
         export default class Feed extends kit.View {\n\
           init() { const feed = kit.LiveImage.new(); feed.release(); }\n\
           render() { return kit.div(); }\n\
         }\n",
    );
    let _views = app.copies(1);
    app.settle();
    assert_eq!(crate::live_image::live_count(), 0);
}

#[gpui::test]
fn a_reload_releases_the_old_builds_feed(cx: &mut TestAppContext) {
    let mut app = App::new(cx, "live-image-reload", &source(1));
    let views = app.copies(1);
    app.settle();
    assert_eq!(crate::live_image::live_count(), 1);
    app.save(&views[0], &source(2)).expect("reload");
    app.settle();
    assert_eq!(crate::live_image::live_count(), 1);
}

const CONNECT_PROBE: &str = r#"
import { LiveImage, View } from "gpui-kit";
import { v_flex } from "gpui-base";

export default class Probe extends View {
  init() {
    const feed = LiveImage.new();
    try { feed.connect("/nonexistent/herdr-live-image.sock"); this.state = "connected"; }
    catch (error) { this.state = `rejected:${error.message}`; }
    feed.release();
  }
  render() { return v_flex().child(this.state); }
}
"#;

fn connect_probe(cx: &mut TestAppContext, name: &str, capabilities: crate::Capabilities) -> String {
    use gpui::IntoElement as _;
    use std::ops::Deref as _;
    cx.update(crate::init);
    crate::set_capabilities(capabilities);
    let runtime = crate::ShellRuntime::new_isolated().expect("runtime");
    cx.update(|cx| runtime.set_global(cx));
    let view_type = runtime.load_source(name, CONNECT_PROBE).expect("load");
    let window = cx.add_window(|_, _| Blank);
    let mut context = gpui::VisualTestContext::from_window(*window.deref(), cx);
    let view = context
        .update(|window, cx| runtime.instantiate_view(&view_type, window, cx))
        .expect("view");
    context.run_until_parked();
    let drawn = view.clone();
    context.draw(gpui::Point::default(), gpui::size(gpui::px(400.), gpui::px(300.)), move |_, _| {
        drawn.into_any_element()
    });
    context.update(|_, cx| view.read(cx).snapshot().map(crate::RenderSnapshot::debug_tree).unwrap_or_default())
}

#[gpui::test]
fn connect_needs_network_access(cx: &mut TestAppContext) {
    let rendered = connect_probe(cx, "live-image-denied.js", crate::Capabilities::new());
    assert!(rendered.contains("rejected:") && rendered.contains("capabilities.network.hosts"), "{rendered}");
}

#[gpui::test]
fn connect_is_allowed_with_access_to_localhost(cx: &mut TestAppContext) {
    let granted = crate::Capabilities::new().network_hosts(["localhost".to_owned()]);
    let rendered = connect_probe(cx, "live-image-granted.js", granted);
    assert!(rendered.contains("connected"), "{rendered}");
}

struct Blank;

impl gpui::Render for Blank {
    fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl gpui::IntoElement {
        gpui::div()
    }
}
