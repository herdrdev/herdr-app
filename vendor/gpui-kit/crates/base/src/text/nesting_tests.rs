use std::sync::Arc;

use super::{
    MarkdownExtensions, TextView, TextViewState, format,
    node::{BlockNode, NodeContext},
};
use gpui::{
    AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _,
    TestApp, Window, div, px,
};

struct Root(Entity<TextViewState>);

impl Render for Root {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(600.))
            .child(TextView::new(&self.0).selectable(true))
    }
}

fn on_a_stack_of(kb: usize, run: impl FnOnce() + Send + 'static) {
    let thread = std::thread::Builder::new().stack_size(kb * 1024);
    thread.spawn(run).unwrap().join().unwrap();
}

fn parse(source: &str) -> String {
    let document = format::markdown::parse(source, &mut Default::default()).unwrap();
    document.text().trim_end().to_string()
}

#[test]
fn deep_nesting_does_not_overflow_the_stack() {
    let n = 3000;
    let html = [
        format!("{}x", "<div>".repeat(n)),
        format!("{}x", "<ul><li>".repeat(n)),
        format!("<div>{}x", "<b>".repeat(n)),
        format!("{}x", "<table><tr><td>".repeat(n)),
        // Foreign rows nest in each other, which HTML ones cannot.
        format!("<svg>{}x", "<tr>".repeat(n)),
    ];
    let markdown = [
        format!("{}x", "> ".repeat(n)),
        format!("{}x", "- ".repeat(n)),
        format!("x\n\n{}", "[^a]: ".repeat(n)),
        format!("{}x{}", "*a **b ".repeat(n), "***".repeat(n)),
        format!("a {}x{}", "<b>".repeat(n), "</b>".repeat(n)),
        format!("{}x{}", "*a <i>".repeat(n), "</i>*".repeat(n)),
        format!(
            "a {}{}x{}{}",
            "<b>".repeat(n),
            "*a **b ".repeat(23),
            "***".repeat(23),
            "</b>".repeat(n)
        ),
        // Which closing tag is whose depends on all the tags.
        format!(
            "a {}{}<u>{}x</u>{}{}",
            "<i>".repeat(46),
            "<b>".repeat(n),
            "<b>".repeat(n),
            "</b>".repeat(n),
            "</i>".repeat(46)
        ),
        format!("{}x{}", "$a <b>*b* $".repeat(n), "</b>".repeat(n)),
        // As deep as both may be.
        format!("{}<div>{}x", "> ".repeat(45), "<b>".repeat(n)),
    ];
    // What macOS gives a background thread, or four times that for the bigger
    // frames of an unoptimized build.
    on_a_stack_of(if cfg!(debug_assertions) { 2048 } else { 512 }, move || {
        for source in markdown.iter().chain(&html) {
            assert!(parse(source).contains('x'), "{}", &source[..20]);
        }
        for source in &html {
            let document = format::html::parse(source, &mut Default::default()).unwrap();
            assert!(document.text().contains('x'), "{}", &source[..20]);
        }
    });
}

#[test]
fn a_deeply_nested_text_view_draws() {
    let source = format!("{}<ul><li>{}x", "- ".repeat(23), "<ul><li>".repeat(3000));
    // What a main thread has.
    on_a_stack_of(8192, move || {
        let mut app = TestApp::new();
        app.update(crate::init);
        let mut window =
            app.open_window(|_, cx| Root(cx.new(|cx| TextViewState::markdown(&source, cx))));
        window.draw();
        app.run_until_parked();
        window.draw();
        let text = window.update(|root, _, cx| {
            root.0.update(cx, |state, cx| {
                state.select_all(cx);
                state.selected_text()
            })
        });
        assert!(text.contains('x'));
    });
}

#[test]
fn only_what_is_nested_too_deep_shows_its_source() {
    fn quotes(source: &str) -> usize {
        let document = format::markdown::parse(source, &mut Default::default()).unwrap();
        let mut block = &document.blocks[0];
        let mut depth = 0;
        while let BlockNode::Blockquote { children, .. } = block {
            block = &children[0];
            depth += 1;
        }
        depth
    }
    let nested = |n: usize| format!("{}one **two**\n{}*three*", "> ".repeat(n), "> ".repeat(n));

    assert_eq!(quotes(&nested(40)), 40);
    assert_eq!(parse(&nested(40)), "one two three");
    assert_eq!(quotes(&nested(50)), 48);
    assert_eq!(
        parse(&nested(50)),
        format!("> > one **two**\n{}*three*", "> ".repeat(50))
    );
    assert_eq!(parse(&format!(r"{}\* **b**", "> ".repeat(47))), r"\* **b**");

    let tags = |n: usize| format!("a {}x{} *y*", "<b>".repeat(n), "</b>".repeat(n));
    assert_eq!(parse(&tags(40)), "a x y");
    assert_eq!(parse(&tags(50)), "a x y");
    assert_eq!(parse(&format!("{}x <i>y</i>", "<div>".repeat(60))), "x y");
    assert_eq!(
        parse(&format!(
            "{}a<br>b<p>c</p>d<details><summary>e</summary>f",
            "<div>".repeat(60)
        )),
        "a b c d e f"
    );
}

#[test]
fn many_html_blocks_side_by_side_are_not_nested() {
    let source = format!("{}tail **bold**", "<b>\nx\n</b>\n\n".repeat(60));
    let text = parse(&source);
    assert_eq!(text.matches('x').count(), 60);
    assert!(text.ends_with("tail bold"));

    // Tags that stay literal do not nest either.
    let mut cx = NodeContext {
        markdown_extensions: Arc::new(MarkdownExtensions::default().raw_html(false)),
        ..Default::default()
    };
    let source = format!("a {}*x*{}", "<b>".repeat(60), "</b>".repeat(60));
    let document = format::markdown::parse(&source, &mut cx).unwrap();
    assert_eq!(document.text().trim_end(), source.replace('*', ""));
}

/// Only its items are drawn of a list.
#[test]
fn a_list_cut_short_still_holds_items() {
    fn check(block: &BlockNode) -> usize {
        match block {
            BlockNode::List { children, .. } => {
                assert!(children.iter().all(BlockNode::is_list_item));
                1 + children.iter().map(check).sum::<usize>()
            }
            BlockNode::Root { children, .. } | BlockNode::ListItem { children, .. } => {
                children.iter().map(check).sum()
            }
            _ => 0,
        }
    }
    for wrapper in ["", "<div>"] {
        let source = format!("{wrapper}{}x", "<ul><li>".repeat(60));
        let document = format::html::parse(&source, &mut Default::default()).unwrap();
        assert!(document.blocks.iter().map(check).sum::<usize>() > 20);
        assert_eq!(document.text().trim(), "x");
    }
}
