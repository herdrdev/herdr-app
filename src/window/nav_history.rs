//! The places shown so far, to go back and forward through like a browser's history.
//! A place is the focused pane plus the side panel shown beside it, if any.
//!
//! Follows the history model of https://github.com/dawidope/herdr-nav-history (MIT):
//!
//! MIT License
//!
//! Copyright (c) 2026 Dawid Wenderski
//!
//! Permission is hereby granted, free of charge, to any person obtaining a copy
//! of this software and associated documentation files (the "Software"), to deal
//! in the Software without restriction, including without limitation the rights
//! to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
//! copies of the Software, and to permit persons to whom the Software is
//! furnished to do so, subject to the following conditions:
//!
//! The above copyright notice and this permission notice shall be included in all
//! copies or substantial portions of the Software.
//!
//! THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
//! IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
//! FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
//! AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
//! LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
//! OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
//! SOFTWARE.

const CAP: usize = 100;
/// Hops inside one tab closer together than this (ms) count as one visit.
const MERGE: u64 = 1000;
/// After our own back or forward step, changes seen for this long (ms) only correct the place.
const SETTLE: u64 = 1000;

#[derive(Clone, Debug)]
pub(super) struct Place {
    pub(super) pane: String,
    /// Where the pane is now: tells quick hops inside one tab apart. Not part of the identity.
    pub(super) tab: String,
    /// `files`, `changes` or none (closed, or the layout has no panel).
    pub(super) panel: Option<String>,
}

impl Place {
    fn same(&self, other: &Place) -> bool {
        self.pane == other.pane && self.panel == other.panel
    }
}

#[derive(Default)]
pub(super) struct NavHistory {
    back: Vec<Place>,
    forward: Vec<Place>,
    current: Option<(Place, u64)>,
    settling_until: u64,
}

impl NavHistory {
    /// Notes the place shown at `now` (ms). A new one is a visit: the previous one goes onto `back`
    /// and `forward` is cleared, unless it is a hop to another pane of the same tab with the same
    /// panel within `MERGE` (it replaces the previous one; a panel change is always a visit) or `now` is within `SETTLE` of a step (it only corrects the current one).
    /// Places whose pane is gone are skipped when stepping.
    pub(super) fn observe(&mut self, now: u64, shown: Option<Place>, exists: impl Fn(&Place) -> bool) {
        let Some(shown) = shown else { return };
        let Some((cur, at)) = self.current.as_mut() else {
            self.current = Some((shown, now));
            return;
        };
        if cur.same(&shown) {
            cur.tab = shown.tab;
            return;
        }
        if now < self.settling_until || (cur.tab == shown.tab && cur.panel == shown.panel && now.saturating_sub(*at) < MERGE) {
            self.current = Some((shown, now));
            return;
        }
        let (prev, _) = self.current.replace((shown, now)).expect("checked above");
        if exists(&prev) {
            if !self.back.last().is_some_and(|p| p.same(&prev)) {
                self.back.push(prev);
                if self.back.len() > CAP {
                    self.back.remove(0);
                }
            }
            self.forward.clear();
        }
    }

    /// The pane of the place shown now.
    pub(super) fn current_pane(&self) -> Option<&str> {
        self.current.as_ref().map(|(p, _)| p.pane.as_str())
    }

    /// The most recent earlier place that still exists; the shown one becomes the next `forward`.
    pub(super) fn back(&mut self, now: u64, exists: impl Fn(&Place) -> bool) -> Option<Place> {
        Self::step(&mut self.back, &mut self.forward, &mut self.current, &mut self.settling_until, now, exists)
    }

    pub(super) fn forward(&mut self, now: u64, exists: impl Fn(&Place) -> bool) -> Option<Place> {
        Self::step(&mut self.forward, &mut self.back, &mut self.current, &mut self.settling_until, now, exists)
    }

    fn step(
        from: &mut Vec<Place>,
        to: &mut Vec<Place>,
        current: &mut Option<(Place, u64)>,
        settling_until: &mut u64,
        now: u64,
        exists: impl Fn(&Place) -> bool,
    ) -> Option<Place> {
        // The shown place can be in the list when the one before it closed: skip it too.
        let target = std::iter::from_fn(|| from.pop()).find(|p| exists(p) && !current.as_ref().is_some_and(|(c, _)| c.same(p)))?;
        if let Some((cur, _)) = current.replace((target.clone(), now)) {
            to.push(cur);
        }
        *settling_until = now + SETTLE;
        Some(target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LATER: u64 = MERGE + 1;

    fn place(pane: &str, tab: &str, panel: Option<&str>) -> Place {
        Place { pane: pane.into(), tab: tab.into(), panel: panel.map(str::to_owned) }
    }

    /// Visits `pane` (in a tab of the same name) at `now`.
    fn go(h: &mut NavHistory, now: u64, pane: &str) {
        h.observe(now, Some(place(pane, pane, None)), |_| true);
    }

    /// One visit per pane, far enough apart.
    fn visited(panes: &[&str]) -> NavHistory {
        let mut h = NavHistory::default();
        for (i, pane) in panes.iter().enumerate() {
            go(&mut h, i as u64 * LATER, pane);
        }
        h
    }

    fn panes(h: &mut NavHistory, now: u64) -> Vec<String> {
        std::iter::from_fn(|| h.back(now, |_| true)).map(|p| p.pane).collect()
    }

    #[test]
    fn back_and_forward_walk_the_visits() {
        let mut h = visited(&["a", "b", "c"]);
        assert_eq!(h.back(9999, |_| true).unwrap().pane, "b");
        assert_eq!(h.back(9999, |_| true).unwrap().pane, "a");
        assert!(h.back(9999, |_| true).is_none());
        assert_eq!(h.forward(9999, |_| true).unwrap().pane, "b");
        assert_eq!(h.forward(9999, |_| true).unwrap().pane, "c");
        assert!(h.forward(9999, |_| true).is_none());
    }

    #[test]
    fn panes_in_one_tab_are_separate_visits_after_merge() {
        let mut h = NavHistory::default();
        h.observe(0, Some(place("p1", "t", None)), |_| true);
        h.observe(LATER, Some(place("p2", "t", None)), |_| true);
        assert_eq!(h.back(5000, |_| true).unwrap().pane, "p1");
    }

    #[test]
    fn quick_hops_in_one_tab_are_one_visit() {
        let mut h = NavHistory::default();
        h.observe(0, Some(place("p1", "t", None)), |_| true);
        h.observe(LATER, Some(place("p2", "t", None)), |_| true);
        h.observe(LATER + 100, Some(place("p3", "t", None)), |_| true);
        h.observe(LATER + 200, Some(place("p4", "t", None)), |_| true);
        assert_eq!(panes(&mut h, 9999), ["p1"]);
    }

    #[test]
    fn opening_the_panel_soon_after_focus_is_still_a_step() {
        let mut h = NavHistory::default();
        h.observe(0, Some(place("x", "t", None)), |_| true);
        h.observe(400, Some(place("x", "t", Some("files"))), |_| true);
        let back = h.back(5000, |_| true).unwrap();
        assert_eq!((back.pane.as_str(), back.panel), ("x", None));
    }

    #[test]
    fn a_quick_hop_to_another_tab_is_a_visit() {
        let mut h = NavHistory::default();
        h.observe(0, Some(place("p1", "t1", None)), |_| true);
        h.observe(10, Some(place("p2", "t2", None)), |_| true);
        assert_eq!(h.back(5000, |_| true).unwrap().pane, "p1");
    }

    #[test]
    fn a_panel_change_is_a_place_change() {
        let mut h = NavHistory::default();
        h.observe(0, Some(place("p", "t", None)), |_| true);
        h.observe(LATER, Some(place("p", "t", Some("files"))), |_| true);
        h.observe(LATER * 2, Some(place("p", "t", Some("changes"))), |_| true);
        let back = h.back(LATER * 3, |_| true).unwrap();
        assert_eq!((back.pane.as_str(), back.panel.as_deref()), ("p", Some("files")));
        let back = h.back(LATER * 3, |_| true).unwrap();
        assert_eq!(back.panel, None);
        assert_eq!(h.forward(LATER * 3, |_| true).unwrap().panel.as_deref(), Some("files"));
    }

    #[test]
    fn going_back_is_not_a_new_visit() {
        let mut h = visited(&["a", "b", "c"]);
        let b = h.back(9999, |_| true);
        h.observe(9999, b, |_| true);
        assert_eq!(h.forward(9999, |_| true).unwrap().pane, "c");
    }

    #[test]
    fn settling_after_a_step_only_corrects_current() {
        let mut h = visited(&["a", "b", "c"]);
        let now = 10_000;
        assert_eq!(h.back(now, |_| true).unwrap().pane, "b");
        // The tabs mod restores the space's own panel: not a visit, forward stays.
        h.observe(now + 10, Some(place("b", "b", Some("files"))), |_| true);
        h.observe(now + SETTLE - 1, Some(place("b", "b", Some("changes"))), |_| true);
        assert_eq!(h.forward(now + SETTLE, |_| true).unwrap().pane, "c");
        let now = now + SETTLE;
        assert_eq!(h.back(now, |_| true).unwrap().pane, "b");
        // Past the settle time it is a visit again.
        h.observe(now + SETTLE, Some(place("d", "d", None)), |_| true);
        assert!(h.forward(now + SETTLE, |_| true).is_none());
    }

    #[test]
    fn a_new_visit_clears_forward() {
        let mut h = visited(&["a", "b", "c"]);
        h.back(10_000, |_| true);
        go(&mut h, 20_000, "d");
        assert!(h.forward(30_000, |_| true).is_none());
        assert_eq!(h.back(30_000, |_| true).unwrap().pane, "b");
    }

    #[test]
    fn closed_panes_are_skipped() {
        let mut h = visited(&["a", "b", "c"]);
        assert_eq!(h.back(9999, |p| p.pane != "b").unwrap().pane, "a");
        assert_eq!(h.forward(9999, |p| p.pane != "b").unwrap().pane, "c");
    }

    #[test]
    fn closing_the_shown_pane_does_not_waste_a_step() {
        // a, b, c; c closes and the app falls back to b: back goes to a, not b again.
        let mut h = visited(&["a", "b", "c"]);
        let open = |p: &Place| p.pane != "c";
        h.observe(10 * LATER, Some(place("b", "b", None)), open);
        assert_eq!(h.back(20 * LATER, open).unwrap().pane, "a");
        assert_eq!(h.forward(20 * LATER, open).unwrap().pane, "b");
        assert!(h.forward(20 * LATER, open).is_none());
    }

    #[test]
    fn repeats_are_not_recorded() {
        let mut h = visited(&["a", "a", "b", "a", "b", "b"]);
        assert_eq!(panes(&mut h, 99_999), ["a", "b", "a"]);
    }

    #[test]
    fn history_is_capped() {
        let mut h = NavHistory::default();
        for i in 0..CAP + 50 {
            go(&mut h, i as u64 * LATER, &i.to_string());
        }
        assert_eq!(h.back.len(), CAP);
    }
}
