//! Geometry for panes that aren't drawn: programs starting, and tabs that are hidden.
//! Layout metrics are shared with the renderer; normal resize still handles pixel rounding.

use super::*;
use crate::layout::Header;

pub(super) fn node_border(n: &Node, focused: bool) -> Option<&Line> {
    n.focus.as_ref().filter(|_| focused).and_then(|f| f.border.as_ref()).or(n.border.as_ref())
}

pub(super) fn padding(n: &Node) -> (f32, f32) {
    n.padding.map_or((0.0, 0.0), |p| p.axes())
}

#[derive(Clone, Copy)]
pub(super) struct TabFrame<'a> {
    pub(super) style: &'a PaneFrame,
    show_focus: bool,
}

impl<'a> TabFrame<'a> {
    pub(super) fn for_tab(style: &'a PaneFrame, tab: &Tab) -> Option<Self> {
        Self::new(style, tab.root.panes().len(), tab.shown())
    }

    pub(super) fn new(style: &'a PaneFrame, panes: usize, shown: &Node) -> Option<Self> {
        let split = panes > 1;
        (style.lone || split).then_some(Self {
            style,
            show_focus: style.focus_lone.unwrap_or(true) || (split && !shown.is_pane()),
        })
    }

    pub(super) fn border(self, focused: bool) -> Option<&'a Line> {
        if focused && self.show_focus {
            self.style.focus.as_ref().or(self.style.border.as_ref())
        } else {
            self.style.border.as_ref()
        }
    }
}

pub(super) fn header_height(header: &Header) -> f32 {
    header.height.unwrap_or(HEADER_HEIGHT)
}

pub(super) fn gap(n: &Node, frame: Option<&PaneFrame>) -> f32 {
    n.gap.or(frame.and_then(|f| f.gap)).unwrap_or(0.0)
}

pub(super) fn separator_width(n: &Node, gap: f32) -> f32 {
    gap + n.divider.as_ref().map_or(0.0, |line| line.width)
}

pub(super) fn weight(n: &Node) -> f32 {
    match n.size {
        Some(Span::Px { .. }) => 0.0,
        Some(Span::Weight { weight }) => weight,
        None => 1.0,
    }
}

fn inset(size: Size<Pixels>, x: f32, y: f32) -> Size<Pixels> {
    gpui::size((size.width - px(x)).max(px(0.0)), (size.height - px(y)).max(px(0.0)))
}

fn content_size(n: &Node, size: Size<Pixels>, focused: bool, zoom: f32) -> Size<Pixels> {
    let border = node_border(n, focused).map_or(0.0, |line| line.width);
    let (y, x) = padding(n);
    inset(size, 2.0 * (x + border) * zoom, 2.0 * (y + border) * zoom)
}

/// Flex shares after fixed siblings, gaps and min/max constraints.
fn shares(children: &[&Node], available: f32, zoom: f32) -> Vec<f32> {
    let mut sizes = vec![0.0; children.len()];
    let mut pending = Vec::new();
    let mut left = available;
    for (i, n) in children.iter().enumerate() {
        match n.size {
            Some(Span::Px { px }) => {
                sizes[i] = (px * zoom).max(n.min.unwrap_or(0.0) * zoom).min(n.max.unwrap_or(f32::INFINITY) * zoom);
                left -= sizes[i];
            }
            _ => pending.push(i),
        }
    }
    let total_weight = pending.iter().map(|&i| weight(children[i])).sum::<f32>().max(f32::EPSILON);
    let initial_free = left.max(0.0);
    while !pending.is_empty() {
        let total = pending.iter().map(|&i| weight(children[i])).sum::<f32>().max(f32::EPSILON);
        // Grow factors stay normalized to the original siblings after an item freezes.
        let free = left.max(0.0).min(initial_free * (total / total_weight));
        let mut violations = Vec::new();
        for &i in &pending {
            let n = children[i];
            let share = free * weight(n) / total;
            sizes[i] = share.min(n.max.unwrap_or(f32::INFINITY) * zoom).max(n.min.unwrap_or(0.0) * zoom);
            violations.push((i, sizes[i] - share));
        }
        let total_violation = violations.iter().map(|(_, violation)| violation).sum::<f32>();
        if total_violation == 0.0 { break; }
        for (i, violation) in violations {
            if (total_violation > 0.0 && violation <= 0.0) || (total_violation < 0.0 && violation >= 0.0) { continue; }
            left -= sizes[i];
            pending.retain(|&j| j != i);
        }
    }
    sizes
}

fn block_bounds(n: &Node, bounds: Bounds<Pixels>, target: &str, frame: Option<&PaneFrame>, focused: &HashSet<String>, zoom: f32) -> Option<Bounds<Pixels>> {
    if n.hidden { return None; }
    let border = node_border(n, focused.contains(&n.id)).map_or(0.0, |line| line.width) * zoom;
    let mut origin = bounds.origin + point(px(border), px(border));
    let size = inset(bounds.size, 2.0 * border, 2.0 * border);
    if n.content().is_some() {
        return (n.id == target).then_some(Bounds::new(origin, size));
    }
    let (y, x) = padding(n);
    origin += point(px(x * zoom), px(y * zoom));
    let size = content_size(n, bounds.size, focused.contains(&n.id), zoom);
    match &n.kind {
        Kind::Row { children } | Kind::Column { children } => {
            let row = n.axis() == Some(Axis::Row);
            let children: Vec<_> = children.iter().filter(|n| !n.hidden).collect();
            let separator = separator_width(n, gap(n, frame)) * zoom;
            let available = f32::from(if row { size.width } else { size.height }) - separator * children.len().saturating_sub(1) as f32;
            for (child, span) in children.iter().zip(shares(&children, available, zoom)) {
                let size = if row { gpui::size(px(span), size.height) } else { gpui::size(size.width, px(span)) };
                if let Some(bounds) = block_bounds(child, Bounds::new(origin, size), target, frame, focused, zoom) { return Some(bounds); }
                if row { origin.x += px(span + separator); } else { origin.y += px(span + separator); }
            }
            None
        }
        Kind::Stack { header, .. } => {
            let height = header.as_ref().map_or(0.0, header_height) * zoom;
            if header.as_ref().is_some_and(|h| !h.bottom()) { origin.y += px(height); }
            block_bounds(n.active_child()?, Bounds::new(origin, inset(size, 0.0, height)), target, frame, focused, zoom)
        }
        _ => None,
    }
}

fn pane_size(n: &Node, size: Size<Pixels>, target: &str, frame: Option<TabFrame<'_>>, focused: &HashSet<String>, zoom: f32) -> Option<Size<Pixels>> {
    let bounds = block_bounds(n, Bounds::new(Point::default(), size), target, frame.map(|f| f.style), focused, zoom)?;
    let n = n.find(target)?;
    let (y, x) = padding(n);
    let mut size = inset(bounds.size, 2.0 * x * zoom, 2.0 * y * zoom);
    if let Some(frame) = frame.filter(|_| n.is_pane()) {
        let border = frame.border(focused.contains(&n.id)).map_or(0.0, |line| line.width) * zoom;
        let header = frame.style.header.as_ref().filter(|h| !h.hover()).map_or(0.0, header_height) * zoom;
        size = inset(size, 2.0 * border, 2.0 * border + header);
    }
    Some(size)
}

/// First non-hidden context block covered by another child of a stack, with the path
/// from the outermost covering stack down to that context block.
pub(super) fn covered_context_path(root: &Node) -> Option<Vec<&Node>> {
    fn walk<'a>(node: &'a Node, path: &mut Vec<&'a Node>, covered_from: Option<usize>) -> Option<(usize, Vec<&'a Node>)> {
        if node.hidden {
            return None;
        }
        let idx = path.len();
        path.push(node);
        let found = match &node.kind {
            Kind::Block { content: Content::Context { .. } } => covered_from.map(|start| (start, path.clone())),
            Kind::Block { .. } => None,
            Kind::Row { children } | Kind::Column { children } => {
                children.iter().find_map(|c| walk(c, path, covered_from))
            }
            Kind::Stack { .. } => {
                let active = node.active_child();
                node.children().iter().find_map(|c| {
                    let is_active = active.is_some_and(|a| a.id == c.id);
                    let next_covered = covered_from.or_else(|| (!is_active).then_some(idx));
                    walk(c, path, next_covered)
                })
            }
        };
        path.pop();
        found
    }
    let (start, path) = walk(root, &mut Vec::new(), None)?;
    Some(path[start..].to_vec())
}

/// Padding-box size of a covered context block from its outermost covering stack's
/// padding-box bounds (border already excluded, padding not yet excluded).
fn covered_context_size(path: &[&Node], anchor_size: Size<Pixels>, zoom: f32) -> Option<Size<Pixels>> {
    let mut size = anchor_size;
    for (i, &node) in path.iter().enumerate() {
        if i > 0 {
            // Covered stack children are unfocused, so use their resting border.
            let border = node_border(node, false).map_or(0.0, |line| line.width) * zoom;
            size = inset(size, 2.0 * border, 2.0 * border);
        }
        if i + 1 == path.len() {
            return (size.width > px(0.0) && size.height > px(0.0)).then_some(size);
        }
        let (y, x) = padding(node);
        size = inset(size, 2.0 * x * zoom, 2.0 * y * zoom);
        let next = path[i + 1];
        match &node.kind {
            Kind::Stack { header, .. } => {
                let height = header.as_ref().map_or(0.0, header_height) * zoom;
                size = inset(size, 0.0, height);
            }
            Kind::Row { children } | Kind::Column { children } => {
                let row = node.axis() == Some(Axis::Row);
                let shown: Vec<_> = children.iter().filter(|c| !c.hidden).collect();
                let pos = shown.iter().position(|c| c.id == next.id)?;
                let separator = separator_width(node, gap(node, None)) * zoom;
                let available = f32::from(if row { size.width } else { size.height })
                    - separator * shown.len().saturating_sub(1) as f32;
                let span = shares(&shown, available, zoom)[pos];
                size = if row { gpui::size(px(span), size.height) } else { gpui::size(size.width, px(span)) };
            }
            Kind::Block { .. } => return None,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{TabFrame, pane_size};
    use crate::layout::{Axis, Content, Line, Node, PaneFrame};
    use crate::model::Tab;
    use gpui::px;
    use serde_json::json;
    use std::collections::HashSet;

    #[test]
    fn a_single_pane_uses_the_resting_border_and_keeps_its_header() {
        let mut style: PaneFrame = serde_json::from_value(json!({
            "lone": true,
            "focus_lone": false,
            "focus": { "width": 3, "color": "accent" },
            "header": { "height": 10, "content": { "mod": "pane" } }
        })).unwrap();
        let tab = Tab::new("tab", "", "a", "t1");
        let size = gpui::size(px(100.), px(80.));
        let focused = HashSet::from(["a".into()]);
        let inner = |frame: TabFrame<'_>| pane_size(&tab.root, size, "a", Some(frame), &focused, 1.).unwrap();

        let frame = TabFrame::new(&style, 1, tab.shown()).unwrap();
        assert!(frame.border(true).is_none());
        assert_eq!(inner(frame), gpui::size(px(100.), px(70.)));

        style.border = Some(Line { width: 3., color: "border".into() });
        let frame = TabFrame::new(&style, 1, tab.shown()).unwrap();
        assert_eq!(frame.border(true).unwrap().color, "border");
        assert_eq!(inner(frame), gpui::size(px(94.), px(64.)));

        style.focus_lone = None;
        let frame = TabFrame::new(&style, 1, tab.shown()).unwrap();
        assert_eq!(frame.border(true).unwrap().color, "accent");
        assert_eq!(inner(frame), gpui::size(px(94.), px(64.)));
    }

    #[test]
    fn the_focus_line_can_show_only_in_an_unzoomed_split() {
        let mut style: PaneFrame = serde_json::from_value(json!({
            "focus_lone": false,
            "focus": { "width": 3, "color": "accent" }
        })).unwrap();
        let mut tab = Tab::new("tab", "", "a", "t1");
        let other = Node::block("b", Content::Terminal { terminal: "t2".into() });
        assert!(tab.root.split("a", Axis::Row, other, "row".into()));
        let size = gpui::size(px(100.), px(80.));
        let focused = HashSet::from(["a".into()]);
        let inner = |shown: &Node, frame: TabFrame<'_>| pane_size(shown, size, "a", Some(frame), &focused, 1.).unwrap();

        let frame = TabFrame::new(&style, 2, tab.shown()).unwrap();
        assert_eq!(frame.border(true).unwrap().color, "accent");
        assert!(frame.border(false).is_none());
        assert_eq!(inner(tab.shown(), frame), gpui::size(px(44.), px(74.)));

        tab.zoomed = Some("a".into());
        let frame = TabFrame::new(&style, 2, tab.shown()).unwrap();
        assert!(frame.border(true).is_none());
        assert_eq!(inner(tab.shown(), frame), size);

        style.focus_lone = None;
        let frame = TabFrame::new(&style, 2, tab.shown()).unwrap();
        assert_eq!(frame.border(true).unwrap().color, "accent");
        assert_eq!(inner(tab.shown(), frame), gpui::size(px(94.), px(74.)));
    }

    #[test]
    fn covered_context_area_accounts_for_stack_header_border_and_row_wrapper() {
        let layout: Node = serde_json::from_value(json!({
            "id": "root",
            "type": "stack",
            "active": "page",
            "padding": 6,
            "border": { "width": 5, "color": "border" },
            "header": { "height": 20, "content": "tabs" },
            "children": [
                {
                    "id": "wrap",
                    "type": "row",
                    "gap": 10,
                    "children": [
                        {
                            "id": "main",
                            "type": "block",
                            "border": { "width": 2, "color": "border" },
                            "padding": 4,
                            "content": { "tab": "active" }
                        },
                        { "id": "other", "type": "block", "content": { "mod": "side" } }
                    ]
                },
                { "id": "page", "type": "block", "content": { "mod": "page" } }
            ]
        })).unwrap();
        let path = super::covered_context_path(&layout).unwrap();
        assert_eq!(path.iter().map(|n| n.id.as_str()).collect::<Vec<_>>(), vec!["root", "wrap", "main"]);
        // Anchor is root padding box (root border excluded): 212x132 -> minus pad(6*2)=200x120 -> minus header(20)=200x100
        // -> row gap(10) gives 95x100 for main -> minus main border(2*2)=91x96.
        let size = super::covered_context_size(&path, gpui::size(px(212.), px(132.)), 1.).unwrap();
        assert_eq!(size, gpui::size(px(91.), px(96.)));
    }

    #[test]
    fn hidden_context_inside_stack_is_ignored() {
        let layout: Node = serde_json::from_value(json!({
            "id": "root",
            "type": "stack",
            "active": "page",
            "children": [
                { "id": "main", "type": "block", "hidden": true, "content": { "tab": "active" } },
                { "id": "page", "type": "block", "content": { "mod": "page" } }
            ]
        })).unwrap();
        assert!(super::covered_context_path(&layout).is_none());
    }
}

/// The tab area and the cell size.
type Geometry = (Size<Pixels>, Size<Pixels>);

/// Whether hidden tabs fit the window: the geometry seen at the last tick, and
/// whether they were sized for it.
#[derive(Default)]
pub(super) enum HiddenFit {
    #[default]
    Unknown,
    Seen(Geometry),
    Done(Geometry),
}

impl AppWindow {
    pub(super) fn initial_size(&self, root: &Node, pane: &str, window: &Window) -> Option<(u16, u16)> {
        let focused = root.path_to(pane)?.into_iter().collect();
        self.displayed_size(root, root.panes().len(), pane, &focused, window)
    }

    /// The grid `pane` gets when `tab` is the one shown.
    pub(super) fn shown_size(&self, tab: &Tab, pane: &str, window: &Window) -> Option<(u16, u16)> {
        let focused = tab.focused_pane().and_then(|f| tab.root.path_to(&f)).unwrap_or_default().into_iter().collect();
        self.displayed_size(tab.shown(), tab.root.panes().len(), pane, &focused, window)
    }

    /// `shown`: the tree on screen; `panes`: how many the tab has (its frame needs more than one, or `lone`).
    fn displayed_size(&self, shown: &Node, panes: usize, pane: &str, focused: &HashSet<String>, window: &Window) -> Option<(u16, u16)> {
        let (context, area, _) = self.displayed_context_area()?;
        let frame = match context.content() {
            Some(Content::Context { pane: Some(frame), .. }) => TabFrame::new(frame, panes, shown),
            _ => None,
        };
        let zoom = settings::zoom();
        // The absolute bounds canvas already excludes the context border (padding box).
        let (y, x) = padding(context);
        let size = inset(area, 2.0 * x * zoom, 2.0 * y * zoom);
        let size = pane_size(shown, size, pane, frame, focused, zoom)?;
        Some(crate::terminal::grid_size(size, crate::terminal::cell_size(window)))
    }

    /// Use the full split layout even if it has never been drawn unzoomed.
    pub(super) fn unzoomed_neighbor(&self, tab: &Tab, from: &str, dir: &str) -> Option<String> {
        let (context, area) = self.context_area()?;
        let frame = match context.content() {
            Some(Content::Context { pane: Some(frame), .. }) if frame.lone || tab.root.panes().len() > 1 => Some(frame),
            _ => None,
        };
        let zoom = settings::zoom();
        let (y, x) = padding(context);
        let origin = self.bounds.borrow().get(&context.id)?.origin + point(px(x * zoom), px(y * zoom));
        let bounds = Bounds::new(origin, inset(area, 2.0 * x * zoom, 2.0 * y * zoom));
        let focused = tab.root.path_to(from)?.into_iter().collect();
        let geometry = |id: &str| block_bounds(&tab.root, bounds, id, frame, &focused, zoom);
        let candidates = tab.root.visible_blocks().into_iter().filter(|n| n.is_pane() && n.id != from)
            .filter_map(|n| Some((n.id.clone(), geometry(&n.id)?)));
        nearest(geometry(from)?, dir, candidates, &self.pane_history)
    }

    /// The block tabs show in, and the area it was last drawn with.
    fn context_area(&self) -> Option<(&Node, Size<Pixels>)> {
        let context = self.shown_chrome().visible_blocks().into_iter().find(|n| matches!(n.content(), Some(Content::Context { .. })))?;
        let size = self.bounds.borrow().get(&context.id)?.size;
        (size.width > px(0.0) && size.height > px(0.0)).then_some((context, size))
    }

    /// The tab block, its padding-box area, and whether it is currently drawn.
    /// When another child of a stack covers it, derive its area from that stack's live bounds.
    fn displayed_context_area(&self) -> Option<(&Node, Size<Pixels>, bool)> {
        let root = self.shown_chrome();
        if root.visible_blocks().into_iter().any(|n| matches!(n.content(), Some(Content::Context { .. }))) {
            return self.context_area().map(|(context, size)| (context, size, true));
        }
        let path = covered_context_path(root)?;
        let anchor_size = self.bounds.borrow().get(&path[0].id)?.size;
        let size = covered_context_size(&path, anchor_size, settings::zoom())?;
        Some((*path.last()?, size, false))
    }

    /// Terminals in hidden tabs keep the size they last had on screen, so a tab shown
    /// after the window changed size draws its old screens, then jumps once the programs
    /// redraw. Once the window settles (the same at two ticks), they are sized as their
    /// panes would be, so the programs redraw out of sight.
    pub(super) fn fit_hidden_tabs(&mut self, window: &Window, cx: &App) {
        let Some((_, area, visible)) = self.displayed_context_area() else { return };
        let cell = crate::terminal::cell_size(window);
        let now = (area, cell);
        match self.hidden_fit {
            HiddenFit::Done(g) if g == now => return,
            HiddenFit::Seen(g) if g == now => self.hidden_fit = HiddenFit::Done(now),
            _ => {
                self.hidden_fit = HiddenFit::Seen(now);
                return;
            }
        }
        let scale = window.scale_factor();
        let active = visible.then(|| self.model.active_tab()).flatten().map(|t| t.id.clone());
        for tab in self.model.tabs().filter(|t| Some(&t.id) != active.as_ref()) {
            for pane in tab.shown().panes() {
                if let Some(t) = self.terms.get(&pane.id)
                    && let Some((cols, rows)) = self.shown_size(tab, &pane.id, window)
                {
                    t.view.read(cx).fit(cols, rows, cell, scale);
                }
            }
        }
    }
}
