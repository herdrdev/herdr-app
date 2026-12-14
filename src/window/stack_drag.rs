//! Megamind (FORK.md): a column divider dragged past a block's minimum pushes the blocks beyond it,
//! like a stack, instead of stopping at (or covering) a folded block. Between two blocks that both
//! have room, the divider keeps upstream's pairwise resize.

use super::*;

pub(super) struct Child<'a> {
    pub id: &'a str,
    pub size: Option<Span>,
    /// The least this child keeps: its `min`, else the drag minimum.
    pub floor: f32,
    /// Its current length along the column, unzoomed.
    pub len: f32,
}

/// New sizes when the divider after child `index` moves to `offset` (from the column's top, unzoomed).
/// None when the pair alone can take the move, or nothing can give way.
pub(super) fn stack(children: &[Child], index: usize, offset: f32) -> Option<Vec<(String, Span)>> {
    let n = children.len();
    if n < 3 || index + 1 >= n { return None; }
    let delta = offset - children[..=index].iter().map(|c| c.len).sum::<f32>();
    let (a, b) = (&children[index], &children[index + 1]);
    // Squeezed and zero-size pairs keep upstream's rule: no drag.
    if a.len + b.len <= 48.0 { return None; }
    if a.len + delta >= a.floor && b.len - delta >= b.floor { return None; }
    let mut len: Vec<f32> = children.iter().map(|c| c.len).collect();
    // Up takes from the blocks above (nearest first) and gives to the one below; down the reverse.
    let (givers, taker): (Vec<usize>, usize) = if delta < 0.0 { ((0..=index).rev().collect(), index + 1) } else { ((index + 1..n).collect(), index) };
    let mut need = delta.abs();
    let mut moved = 0.0;
    for i in givers {
        let take = (len[i] - children[i].floor).max(0.0).min(need);
        len[i] -= take;
        need -= take;
        moved += take;
        if need <= 0.0 { break; }
    }
    if moved < 0.5 { return None; }
    len[taker] += moved;
    // Fixed blocks keep px. Flexible ones share what is left by weight, so each gets its new length as weight.
    let changed = |i: usize| (len[i] - children[i].len).abs() >= 0.5;
    let flexible = |c: &Child| !matches!(c.size, Some(Span::Px { .. }));
    let reweigh = (0..n).any(|i| flexible(&children[i]) && changed(i));
    Some(children.iter().enumerate().filter_map(|(i, c)| match c.size {
        Some(Span::Px { .. }) => changed(i).then(|| (c.id.to_string(), Span::Px { px: len[i].round() })),
        _ => reweigh.then(|| (c.id.to_string(), Span::Weight { weight: len[i].max(1.0) })),
    }).collect())
}

// This behavior belongs only to Megamind's three-section sidebar. User layouts
// and other resizable columns keep Herdr's native pairwise drag.
fn sidebar<'a>(container: &str, mut ids: impl Iterator<Item = &'a str>) -> bool {
    container == "sidebar-lists" && ids.by_ref().eq(["spaces", "megamind", "agents"])
}

impl AppWindow {
    /// Applies `stack` to a column container; true when it took the drag.
    pub(super) fn stack_drag(&mut self, container: &str, index: usize, pointer: f32) -> bool {
        let Some(node) = self.shown_chrome().find(container) else { return false };
        if !node.resizable() { return false; }
        let zoom = settings::zoom();
        let bounds = self.bounds.borrow();
        let visible: Vec<&Node> = node.children().iter().filter(|c| !c.hidden).collect();
        if !sidebar(container, visible.iter().map(|c| c.id.as_str())) { return false; }
        let Some(top) = visible.first().and_then(|c| bounds.get(&c.id)).map(|b| f32::from(b.top()) / zoom) else { return false };
        let mut children = Vec::new();
        for c in &visible {
            let Some(b) = bounds.get(&c.id) else { return false };
            children.push(Child { id: &c.id, size: c.size, floor: c.min.unwrap_or(24.0), len: f32::from(b.size.height) / zoom });
        }
        let Some(sizes) = stack(&children, index, pointer / zoom - top) else { return false };
        drop(bounds);
        // A size an option controls stays put: leave the drag to the pairwise rules.
        if sizes.iter().any(|(id, _)| self.option_binds(id, "size")) { return false; }
        let apply = |parent: &mut Node| if let Some(children) = parent.children_mut() {
            for (id, size) in &sizes {
                if let Some(child) = children.iter_mut().find(|c| &c.id == id) { child.size = Some(*size); }
            }
        };
        if let Some(parent) = self.chrome.find_mut(container) {
            apply(parent);
            if let Some(parent) = self.option_projection.as_mut().and_then(|p| p.tree.find_mut(container)) { apply(parent); }
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::{stack, Child};
    use crate::layout::Size as Span;

    fn kids(spec: &[(&'static str, Option<Span>, f32, f32)]) -> Vec<Child<'static>> {
        spec.iter().map(|&(id, size, floor, len)| Child { id, size, floor, len }).collect()
    }

    #[test]
    fn custom_columns_are_not_intercepted() {
        let ids = ["spaces", "megamind", "agents"];
        assert!(super::sidebar("sidebar-lists", ids.into_iter()));
        assert!(!super::sidebar("custom", ids.into_iter()));
        assert!(!super::sidebar("sidebar-lists", ["spaces", "custom", "agents"].into_iter()));
    }

    #[test]
    fn pair_with_room_is_left_to_upstream() {
        let c = kids(&[("spaces", Some(Span::Weight { weight: 1.0 }), 24.0, 300.0), ("megamind", Some(Span::Weight { weight: 1.2 }), 38.0, 200.0), ("agents", Some(Span::Weight { weight: 1.0 }), 40.0, 300.0)]);
        assert!(stack(&c, 1, 450.0).is_none());
    }

    #[test]
    fn dragging_agents_up_past_a_folded_block_pushes_spaces() {
        let c = kids(&[("spaces", Some(Span::Weight { weight: 1.0 }), 24.0, 400.0), ("megamind", Some(Span::Px { px: 38.0 }), 38.0, 38.0), ("agents", Some(Span::Weight { weight: 1.0 }), 40.0, 362.0)]);
        // The divider under the folded block goes up by 100: spaces gives 100, agents takes it, megamind keeps 38.
        let out = stack(&c, 1, 338.0).unwrap();
        assert_eq!(out, vec![("spaces".into(), Span::Weight { weight: 300.0 }), ("agents".into(), Span::Weight { weight: 462.0 })]);
    }

    #[test]
    fn dragging_down_past_a_folded_agents_block_stops_at_the_bottom() {
        let c = kids(&[("spaces", Some(Span::Weight { weight: 1.0 }), 24.0, 400.0), ("megamind", Some(Span::Weight { weight: 1.0 }), 38.0, 360.0), ("agents", Some(Span::Px { px: 40.0 }), 40.0, 40.0)]);
        assert!(stack(&c, 1, 900.0).is_none(), "nothing below agents can give way");
    }

    #[test]
    fn fixed_blocks_on_the_way_shrink_to_their_floor() {
        let c = kids(&[("a", Some(Span::Px { px: 100.0 }), 24.0, 100.0), ("b", Some(Span::Px { px: 50.0 }), 38.0, 50.0), ("c", None, 24.0, 300.0)]);
        // Up 70 at the b|c divider: b gives 12 (to 38), a gives 58.
        let out = stack(&c, 1, 80.0).unwrap();
        assert_eq!(out, vec![("a".into(), Span::Px { px: 42.0 }), ("b".into(), Span::Px { px: 38.0 }), ("c".into(), Span::Weight { weight: 370.0 })]);
    }
}
