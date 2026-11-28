//! The tabs shown so far, to go back and forward through like a browser's history.

const CAP: usize = 100;

#[derive(Default)]
pub(super) struct TabHistory {
    back: Vec<String>,
    forward: Vec<String>,
    current: Option<String>,
}

impl TabHistory {
    /// Notes the tab shown now. A new one is a visit: the previous one goes onto `back`
    /// and `forward` is cleared. Ids of tabs that are gone are dropped.
    pub(super) fn observe(&mut self, shown: Option<&str>, exists: impl Fn(&str) -> bool) {
        self.back.retain(|id| exists(id));
        self.forward.retain(|id| exists(id));
        let Some(shown) = shown else { return };
        if self.current.as_deref() == Some(shown) {
            return;
        }
        if let Some(prev) = self.current.replace(shown.to_owned()).filter(|p| exists(p)) {
            if self.back.last() != Some(&prev) {
                self.back.push(prev);
                if self.back.len() > CAP {
                    self.back.remove(0);
                }
            }
            self.forward.clear();
        }
    }

    /// The most recent earlier tab that still exists; the shown one becomes the next `forward`.
    pub(super) fn back(&mut self, exists: impl Fn(&str) -> bool) -> Option<String> {
        Self::step(&mut self.back, &mut self.forward, &mut self.current, exists)
    }

    pub(super) fn forward(&mut self, exists: impl Fn(&str) -> bool) -> Option<String> {
        Self::step(&mut self.forward, &mut self.back, &mut self.current, exists)
    }

    fn step(from: &mut Vec<String>, to: &mut Vec<String>, current: &mut Option<String>, exists: impl Fn(&str) -> bool) -> Option<String> {
        // The shown tab can be in the list when the one before it closed: skip it too.
        let target = std::iter::from_fn(|| from.pop()).find(|id| exists(id) && current.as_deref() != Some(id))?;
        if let Some(cur) = current.replace(target.clone()) {
            to.push(cur);
        }
        Some(target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn visit(h: &mut TabHistory, id: &str) {
        h.observe(Some(id), |_| true);
    }

    fn visited(ids: &[&str]) -> TabHistory {
        let mut h = TabHistory::default();
        for id in ids {
            visit(&mut h, id);
        }
        h
    }

    #[test]
    fn back_and_forward_walk_the_visits() {
        let mut h = visited(&["a", "b", "c"]);
        assert_eq!(h.back(|_| true).as_deref(), Some("b"));
        assert_eq!(h.back(|_| true).as_deref(), Some("a"));
        assert_eq!(h.back(|_| true), None);
        assert_eq!(h.forward(|_| true).as_deref(), Some("b"));
        assert_eq!(h.forward(|_| true).as_deref(), Some("c"));
        assert_eq!(h.forward(|_| true), None);
    }

    #[test]
    fn going_back_is_not_a_new_visit() {
        let mut h = visited(&["a", "b", "c"]);
        let b = h.back(|_| true);
        h.observe(b.as_deref(), |_| true);
        assert_eq!(h.forward(|_| true).as_deref(), Some("c"));
    }

    #[test]
    fn a_new_visit_clears_forward() {
        let mut h = visited(&["a", "b", "c"]);
        h.back(|_| true);
        visit(&mut h, "d");
        assert_eq!(h.forward(|_| true), None);
        assert_eq!(h.back(|_| true).as_deref(), Some("b"));
    }

    #[test]
    fn closed_tabs_are_skipped() {
        let mut h = visited(&["a", "b", "c"]);
        assert_eq!(h.back(|id| id != "b").as_deref(), Some("a"));
        assert_eq!(h.forward(|id| id != "b").as_deref(), Some("c"));
    }

    #[test]
    fn closing_the_shown_tab_does_not_waste_a_step() {
        // a, b, c; c closes and the app falls back to b: back goes to a, not b again.
        let mut h = visited(&["a", "b", "c"]);
        h.observe(Some("b"), |id| id != "c");
        assert_eq!(h.back(|id| id != "c").as_deref(), Some("a"));
        assert_eq!(h.forward(|id| id != "c").as_deref(), Some("b"));
        assert_eq!(h.forward(|id| id != "c"), None);
    }

    #[test]
    fn repeats_are_not_recorded() {
        let mut h = visited(&["a", "a", "b", "a", "b", "b"]);
        let mut seen = Vec::new();
        while let Some(id) = h.back(|_| true) {
            seen.push(id);
        }
        assert_eq!(seen, ["a", "b", "a"]);
    }

    #[test]
    fn history_is_capped() {
        let mut h = TabHistory::default();
        for i in 0..CAP + 50 {
            visit(&mut h, &i.to_string());
        }
        assert_eq!(h.back.len(), CAP);
    }
}
