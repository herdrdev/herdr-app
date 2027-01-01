//! Browser-style per-screen tab visit history.
//!
//! Pure state machine with no GPUI dependency. Persisted inside `mirror::View`
//! (`view.json`), owned by `AppWindow` so remote document replacements never
//! churn the stack and readiness-aware pruning can consult `AppWindow::documents`.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashSet;

pub const MAX_ENTRIES: usize = 100;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub tab: String,
    #[serde(default)]
    pub space: String,
    #[serde(default)]
    pub machine: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TabHistory {
    #[serde(default)]
    stack: Vec<HistoryEntry>,
    #[serde(default = "default_index")]
    index: isize,
}

fn default_index() -> isize {
    -1
}

impl Default for TabHistory {
    fn default() -> Self {
        Self { stack: Vec::new(), index: -1 }
    }
}

impl TabHistory {
    /// Sanitize a deserialized history stack: drop empty tab IDs, clamp the
    /// index, collapse consecutive duplicate tab IDs keeping newest metadata,
    /// and enforce `MAX_ENTRIES`.
    pub fn normalized(self) -> Self {
        if self.stack.is_empty() {
            return Self::default();
        }
        let mut filtered = Vec::with_capacity(self.stack.len());
        let mut kept_before_or_at: isize = 0;

        for (i, entry) in self.stack.into_iter().enumerate() {
            if entry.tab.is_empty() {
                continue;
            }
            filtered.push(entry);
            if (i as isize) <= self.index {
                kept_before_or_at += 1;
            }
        }

        if filtered.is_empty() {
            return Self::default();
        }

        let idx = (kept_before_or_at - 1).clamp(0, filtered.len() as isize - 1) as usize;
        let (mut stack, mut idx) = collapse_consecutive(filtered, idx);

        if stack.len() > MAX_ENTRIES {
            let overflow = stack.len() - MAX_ENTRIES;
            stack.drain(..overflow);
            idx = idx.saturating_sub(overflow);
        }

        Self { stack, index: idx as isize }
    }

    pub fn current(&self) -> Option<&HistoryEntry> {
        usize::try_from(self.index).ok().and_then(|i| self.stack.get(i))
    }

    #[cfg(test)]
    pub fn index(&self) -> isize {
        self.index
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.stack.len()
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.stack.is_empty()
    }

    /// Drop entries whose machine is ready and whose tab is no longer live.
    /// Entries belonging to loading, unavailable, or absent machines are kept.
    /// Collapses newly adjacent duplicate tab IDs while preserving logical index.
    pub fn prune(&mut self, live_ids: &HashSet<&str>, ready_machines: &HashSet<&str>) -> bool {
        if self.stack.is_empty() {
            return false;
        }

        let mut kept = Vec::with_capacity(self.stack.len());
        let mut kept_before_or_at: isize = 0;

        for (i, entry) in self.stack.iter().enumerate() {
            let machine_key = entry.machine.as_deref().unwrap_or("");
            let should_drop = ready_machines.contains(machine_key) && !live_ids.contains(entry.tab.as_str());
            if should_drop {
                continue;
            }
            kept.push(entry.clone());
            if (i as isize) <= self.index {
                kept_before_or_at += 1;
            }
        }

        let (next_stack, next_index) = if kept.is_empty() {
            (Vec::new(), -1)
        } else {
            let idx = (kept_before_or_at - 1).clamp(0, kept.len() as isize - 1) as usize;
            let (collapsed, collapsed_idx) = collapse_consecutive(kept, idx);
            (collapsed, collapsed_idx as isize)
        };

        let changed = next_stack != self.stack || next_index != self.index;
        if changed {
            self.stack = next_stack;
            self.index = next_index;
        }
        changed
    }

    /// Passive synchronization with the active tab. Defers recording new visits
    /// while the current entry's machine is not ready so startup/offline gaps
    /// do not push temporary fallback tabs or truncate forward history.
    pub fn sync(
        &mut self,
        active: Option<(&str, &str, Option<&str>)>,
        live_ids: &HashSet<&str>,
        ready_machines: &HashSet<&str>,
    ) -> bool {
        self.record(active, live_ids, ready_machines, false)
    }

    /// Record an explicit user-initiated tab visit immediately, bypassing the
    /// passive not-ready machine deferral.
    pub fn record_explicit(
        &mut self,
        active: Option<(&str, &str, Option<&str>)>,
        live_ids: &HashSet<&str>,
        ready_machines: &HashSet<&str>,
    ) -> bool {
        self.record(active, live_ids, ready_machines, true)
    }

    fn record(
        &mut self,
        active: Option<(&str, &str, Option<&str>)>,
        live_ids: &HashSet<&str>,
        ready_machines: &HashSet<&str>,
        explicit: bool,
    ) -> bool {
        let mut changed = self.prune(live_ids, ready_machines);
        let Some((tab_id, space_id, machine)) = active else {
            return changed;
        };
        if tab_id.is_empty() {
            return changed;
        }

        if let Some(current_idx) = usize::try_from(self.index).ok()
            && let Some(current) = self.stack.get_mut(current_idx)
        {
            if current.tab == tab_id {
                if current.space != space_id {
                    current.space = space_id.to_owned();
                    changed = true;
                }
                if current.machine.as_deref() != machine {
                    current.machine = machine.map(str::to_owned);
                    changed = true;
                }
                return changed;
            }
            if !explicit && !ready_machines.contains(current.machine.as_deref().unwrap_or("")) {
                return changed;
            }
        }

        let keep_len = (self.index + 1).max(0) as usize;
        self.stack.truncate(keep_len);
        self.stack.push(HistoryEntry {
            tab: tab_id.to_owned(),
            space: space_id.to_owned(),
            machine: machine.map(str::to_owned),
        });
        if self.stack.len() > MAX_ENTRIES {
            let overflow = self.stack.len() - MAX_ENTRIES;
            self.stack.drain(..overflow);
        }
        self.index = self.stack.len() as isize - 1;
        true
    }

    pub fn peek_back(&self, live_ids: &HashSet<&str>, active_tab: Option<&str>) -> Option<(usize, &HistoryEntry)> {
        let current_idx = usize::try_from(self.index).ok()?;
        let current_tab = self.stack.get(current_idx).map(|e| e.tab.as_str());
        for i in (0..current_idx).rev() {
            let entry = &self.stack[i];
            if live_ids.contains(entry.tab.as_str())
                && current_tab != Some(entry.tab.as_str())
                && active_tab != Some(entry.tab.as_str())
            {
                return Some((i, entry));
            }
        }
        None
    }

    pub fn peek_forward(&self, live_ids: &HashSet<&str>, active_tab: Option<&str>) -> Option<(usize, &HistoryEntry)> {
        let start = (self.index + 1).max(0) as usize;
        let current_tab = self.current().map(|e| e.tab.as_str());
        for (i, entry) in self.stack.iter().enumerate().skip(start) {
            if live_ids.contains(entry.tab.as_str())
                && current_tab != Some(entry.tab.as_str())
                && active_tab != Some(entry.tab.as_str())
            {
                return Some((i, entry));
            }
        }
        None
    }

    pub fn back(&mut self, live_ids: &HashSet<&str>, active_tab: Option<&str>) -> Option<String> {
        let (idx, entry) = self.peek_back(live_ids, active_tab)?;
        let tab = entry.tab.clone();
        self.index = idx as isize;
        Some(tab)
    }

    pub fn forward(&mut self, live_ids: &HashSet<&str>, active_tab: Option<&str>) -> Option<String> {
        let (idx, entry) = self.peek_forward(live_ids, active_tab)?;
        let tab = entry.tab.clone();
        self.index = idx as isize;
        Some(tab)
    }

    /// Jump directly to a history index without truncating forward entries.
    /// When `expected_tab` is supplied, matches `target_index` if it holds that
    /// tab, otherwise relocates to the nearest live non-current matching entry
    /// (preferring the same side of `index`). Never falls back to `target_index`
    /// when no entry matches `expected_tab`.
    pub fn jump_to(
        &mut self,
        target_index: usize,
        expected_tab: Option<&str>,
        live_ids: &HashSet<&str>,
    ) -> Result<String, String> {
        let current_idx = usize::try_from(self.index).ok();
        let resolved = match expected_tab {
            None => {
                if target_index >= self.stack.len() {
                    return Err(format!(
                        "tab.history: index {target_index} out of range (len {})",
                        self.stack.len()
                    ));
                }
                target_index
            }
            Some(expected) => {
                if self.stack.get(target_index).is_some_and(|e| e.tab == expected) {
                    target_index
                } else {
                    let mut same_side_best: Option<(usize, usize)> = None;
                    let mut any_side_best: Option<(usize, usize)> = None;
                    let side_ord = current_idx.map(|c| target_index.cmp(&c));
                    for (i, entry) in self.stack.iter().enumerate() {
                        if Some(i) == current_idx
                            || entry.tab != expected
                            || !live_ids.contains(entry.tab.as_str())
                        {
                            continue;
                        }
                        let dist = i.abs_diff(target_index);
                        let is_same_side = match (side_ord, current_idx) {
                            (Some(std::cmp::Ordering::Less), Some(c)) => i < c,
                            (Some(std::cmp::Ordering::Greater), Some(c)) => i > c,
                            _ => false,
                        };
                        if is_same_side
                            && same_side_best.is_none_or(|(best_dist, _)| dist < best_dist)
                        {
                            same_side_best = Some((dist, i));
                        }
                        if any_side_best.is_none_or(|(best_dist, _)| dist < best_dist) {
                            any_side_best = Some((dist, i));
                        }
                    }
                    if let Some((_, i)) = same_side_best.or(any_side_best) {
                        i
                    } else if self.stack.iter().any(|e| e.tab == expected) {
                        if !live_ids.contains(expected) {
                            return Err(format!("tab.history: tab {expected:?} is not live"));
                        }
                        return Err(format!("tab.history: tab {expected:?} is already current"));
                    } else {
                        return Err(format!(
                            "tab.history: tab {expected:?} not found in history"
                        ));
                    }
                }
            }
        };

        if Some(resolved) == current_idx {
            return Err(format!("tab.history: index {resolved} is already current"));
        }
        let tab = &self.stack[resolved].tab;
        if !live_ids.contains(tab.as_str()) {
            return Err(format!("tab.history: tab {tab:?} is not live"));
        }
        self.index = resolved as isize;
        Ok(tab.clone())
    }

    /// Snapshot exposed to commands and the `tabHistory()` mod API.
    /// `back` and `forward` list live entries nearest-first, excluding entries
    /// matching the current stack entry or `active_tab`.
    pub fn snapshot(&self, live_ids: &HashSet<&str>, active_tab: Option<&str>) -> Value {
        let current_idx = usize::try_from(self.index).ok();
        let current_tab = current_idx.and_then(|i| self.stack.get(i)).map(|e| e.tab.as_str());
        let is_visible_target = |entry: &HistoryEntry| {
            live_ids.contains(entry.tab.as_str())
                && current_tab != Some(entry.tab.as_str())
                && active_tab != Some(entry.tab.as_str())
        };
        let entry_json = |i: usize, entry: &HistoryEntry| {
            json!({
                "index": i,
                "tab": entry.tab,
                "space": entry.space,
                "machine": entry.machine,
            })
        };

        let back: Vec<Value> = match current_idx {
            Some(idx) => (0..idx)
                .rev()
                .filter_map(|i| {
                    let entry = &self.stack[i];
                    is_visible_target(entry).then(|| entry_json(i, entry))
                })
                .collect(),
            None => Vec::new(),
        };

        let forward_start = (self.index + 1).max(0) as usize;
        let forward: Vec<Value> = (forward_start..self.stack.len())
            .filter_map(|i| {
                let entry = &self.stack[i];
                is_visible_target(entry).then(|| entry_json(i, entry))
            })
            .collect();

        json!({
            "index": self.index,
            "back": back,
            "forward": forward,
        })
    }
}

fn collapse_consecutive(entries: Vec<HistoryEntry>, index: usize) -> (Vec<HistoryEntry>, usize) {
    let mut stack: Vec<HistoryEntry> = Vec::with_capacity(entries.len());
    let mut next_index = 0;

    for (i, entry) in entries.into_iter().enumerate() {
        if let Some(last) = stack.last_mut()
            && last.tab == entry.tab
        {
            *last = entry;
            if i == index {
                next_index = stack.len() - 1;
            }
        } else {
            stack.push(entry);
            if i == index {
                next_index = stack.len() - 1;
            }
        }
    }

    let max_idx = stack.len().saturating_sub(1);
    (stack, next_index.min(max_idx))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set<'a>(items: &'a [&'a str]) -> HashSet<&'a str> {
        items.iter().copied().collect()
    }

    fn entry(tab: &str, space: &str, machine: Option<&str>) -> HistoryEntry {
        HistoryEntry { tab: tab.into(), space: space.into(), machine: machine.map(Into::into) }
    }

    fn from_parts(stack: Vec<HistoryEntry>, index: isize) -> TabHistory {
        TabHistory { stack, index }
    }

    #[test]
    fn default_is_empty() {
        let h = TabHistory::default();
        assert!(h.is_empty());
        assert_eq!(h.len(), 0);
        assert_eq!(h.index(), -1);
        assert_eq!(h.current(), None);
    }

    #[test]
    fn sync_records_visits_and_deduplicates_consecutive() {
        let mut h = TabHistory::default();
        let live = set(&["t1", "t2", "t3"]);
        let ready = set(&[""]);

        assert!(h.sync(Some(("t1", "s1", None)), &live, &ready));
        assert!(!h.sync(Some(("t1", "s1", None)), &live, &ready));
        assert!(h.sync(Some(("t2", "s1", None)), &live, &ready));
        assert!(h.sync(Some(("t1", "s1", None)), &live, &ready));

        // Non-consecutive revisit to t1 is kept.
        assert_eq!(h.len(), 3);
        assert_eq!(h.index(), 2);
        assert_eq!(h.current().unwrap().tab, "t1");
    }

    #[test]
    fn sync_updates_metadata_when_same_tab() {
        let mut h = TabHistory::default();
        let live = set(&["t1"]);
        let ready = set(&[""]);

        assert!(h.sync(Some(("t1", "s1", None)), &live, &ready));
        assert!(h.sync(Some(("t1", "s2", None)), &live, &ready));
        assert_eq!(h.len(), 1);
        assert_eq!(h.current().unwrap().space, "s2");

        assert!(h.sync(Some(("t1", "s2", Some("vps"))), &live, &ready));
        assert_eq!(h.current().unwrap().machine.as_deref(), Some("vps"));

        assert!(!h.sync(Some(("t1", "s2", Some("vps"))), &live, &ready));
    }

    #[test]
    fn sync_truncates_forward_history_on_new_visit() {
        let mut h = TabHistory::default();
        let live = set(&["t1", "t2", "t3", "t4"]);
        let ready = set(&[""]);

        for t in ["t1", "t2", "t3"] {
            h.sync(Some((t, "s1", None)), &live, &ready);
        }
        assert_eq!(h.back(&live, Some("t3")).as_deref(), Some("t2"));
        assert_eq!(h.index(), 1);

        assert!(h.sync(Some(("t4", "s1", None)), &live, &ready));
        assert_eq!(h.index(), 2);
        assert_eq!(h.stack.iter().map(|e| e.tab.as_str()).collect::<Vec<_>>(), ["t1", "t2", "t4"]);
        assert_eq!(h.forward(&live, Some("t4")), None);
    }

    #[test]
    fn sync_caps_at_max_entries() {
        let mut h = TabHistory::default();
        let ids: Vec<String> = (0..(MAX_ENTRIES + 25)).map(|i| format!("t{i}")).collect();
        let live: HashSet<&str> = ids.iter().map(String::as_str).collect();
        let ready = set(&[""]);

        for id in &ids {
            assert!(h.sync(Some((id.as_str(), "s1", None)), &live, &ready));
        }

        assert_eq!(h.len(), MAX_ENTRIES);
        assert_eq!(h.index(), MAX_ENTRIES as isize - 1);
        assert_eq!(h.stack.first().unwrap().tab, "t25");
        assert_eq!(h.stack.last().unwrap().tab, format!("t{}", MAX_ENTRIES + 24));
    }

    #[test]
    fn sync_tracks_cross_space_and_remote_machines() {
        let mut h = TabHistory::default();
        let live = set(&["t1", "t2", "vps/t3"]);
        let ready = set(&["", "vps"]);

        h.sync(Some(("t1", "s1", None)), &live, &ready);
        h.sync(Some(("t2", "s2", None)), &live, &ready);
        h.sync(Some(("vps/t3", "vps/s1", Some("vps"))), &live, &ready);

        assert_eq!(h.back(&live, Some("vps/t3")).as_deref(), Some("t2"));
        assert_eq!(h.current().unwrap(), &entry("t2", "s2", None));
        assert_eq!(h.forward(&live, Some("t2")).as_deref(), Some("vps/t3"));
        assert_eq!(h.current().unwrap(), &entry("vps/t3", "vps/s1", Some("vps")));
    }

    #[test]
    fn prune_drops_closed_tabs_on_ready_machines_and_collapses_duplicates() {
        let mut h = from_parts(
            vec![
                entry("t1", "s1", None),
                entry("t2", "s1", None),
                entry("t1", "s2", None),
                entry("t3", "s1", None),
            ],
            2,
        );
        let live = set(&["t1", "t3"]);
        let ready = set(&[""]);

        assert!(h.prune(&live, &ready));
        // Collapsing [t1(s1), t1(s2), t3(s1)] preserves newest metadata (s2) and logical index.
        assert_eq!(h.stack, vec![entry("t1", "s2", None), entry("t3", "s1", None)]);
        assert_eq!(h.index(), 0);
    }

    #[test]
    fn prune_drops_current_entry_and_steps_back() {
        let mut h = from_parts(
            vec![entry("t1", "s1", None), entry("t2", "s1", None), entry("t3", "s1", None)],
            1,
        );
        let live = set(&["t1", "t3"]);
        let ready = set(&[""]);

        assert!(h.prune(&live, &ready));
        assert_eq!(h.stack, vec![entry("t1", "s1", None), entry("t3", "s1", None)]);
        assert_eq!(h.index(), 0);
        assert_eq!(h.current().unwrap().tab, "t1");
    }

    #[test]
    fn prune_empties_stack_when_all_dropped() {
        let mut h = from_parts(vec![entry("t1", "s1", None)], 0);
        assert!(h.prune(&set(&[]), &set(&[""])));
        assert!(h.is_empty());
        assert_eq!(h.index(), -1);
    }

    #[test]
    fn prune_preserves_entries_for_loading_unavailable_and_absent_machines() {
        let mut h = from_parts(
            vec![
                entry("t1", "s1", None),
                entry("vps/t1", "vps/s1", Some("vps")),
                entry("mini/t1", "mini/s1", Some("mini")),
                entry("gone", "s1", None),
            ],
            1,
        );
        let live = set(&["t1"]);
        // Only local "" is ready; "vps" and "mini" are loading/unavailable/absent.
        let ready = set(&[""]);

        assert!(h.prune(&live, &ready));
        assert_eq!(
            h.stack,
            vec![
                entry("t1", "s1", None),
                entry("vps/t1", "vps/s1", Some("vps")),
                entry("mini/t1", "mini/s1", Some("mini")),
            ]
        );
        assert_eq!(h.index(), 1);
    }

    #[test]
    fn sync_defers_recording_while_current_machine_not_ready() {
        let mut h = from_parts(
            vec![
                entry("t1", "s1", None),
                entry("vps/t1", "vps/s1", Some("vps")),
                entry("t2", "s1", None),
            ],
            1,
        );
        let live = set(&["t1", "t2", "t3"]);
        let ready = set(&[""]);

        // Passive sync sees fallback local tab t3 while vps is not ready:
        // must not push t3 or truncate forward entry t2.
        assert!(!h.sync(Some(("t3", "s1", None)), &live, &ready));
        assert_eq!(h.len(), 3);
        assert_eq!(h.index(), 1);
        assert_eq!(h.stack[2].tab, "t2");

        // Still prunes ready machines while deferring push.
        let live_after_close = set(&["t1", "t3"]);
        assert!(h.sync(Some(("t3", "s1", None)), &live_after_close, &ready));
        assert_eq!(h.stack, vec![entry("t1", "s1", None), entry("vps/t1", "vps/s1", Some("vps"))]);
        assert_eq!(h.index(), 1);
    }

    #[test]
    fn record_explicit_overrides_not_ready_deferral() {
        let mut h = from_parts(
            vec![
                entry("t1", "s1", None),
                entry("vps/t1", "vps/s1", Some("vps")),
                entry("t2", "s1", None),
            ],
            1,
        );
        let live = set(&["t1", "t2", "t3"]);
        let ready = set(&[""]);

        assert!(h.record_explicit(Some(("t3", "s1", None)), &live, &ready));
        assert_eq!(
            h.stack,
            vec![
                entry("t1", "s1", None),
                entry("vps/t1", "vps/s1", Some("vps")),
                entry("t3", "s1", None),
            ]
        );
        assert_eq!(h.index(), 2);
    }

    #[test]
    fn sync_does_not_record_empty_tab_id() {
        let mut h = TabHistory::default();
        assert!(!h.sync(Some(("", "s1", None)), &set(&[""]), &set(&[""])));
        assert!(h.is_empty());
    }

    #[test]
    fn back_and_forward_navigate_and_skip_non_live_and_active() {
        let mut h = from_parts(
            vec![
                entry("t1", "s1", None),
                entry("vps/offline", "vps/s1", Some("vps")),
                entry("t2", "s1", None),
                entry("t3", "s1", None),
                entry("vps/offline2", "vps/s1", Some("vps")),
                entry("t4", "s1", None),
            ],
            3,
        );
        let live = set(&["t1", "t2", "t3", "t4"]);

        assert_eq!(h.peek_back(&live, Some("t3")).map(|(i, e)| (i, e.tab.as_str())), Some((2, "t2")));
        // When t2 is already active, peek_back skips it and finds t1.
        assert_eq!(h.peek_back(&live, Some("t2")).map(|(i, e)| (i, e.tab.as_str())), Some((0, "t1")));
        assert_eq!(h.back(&live, Some("t2")).as_deref(), Some("t1"));
        assert_eq!(h.index(), 0);

        // Forward skips non-live vps/offline and matches t2.
        assert_eq!(h.peek_forward(&live, Some("t1")).map(|(i, e)| (i, e.tab.as_str())), Some((2, "t2")));
        assert_eq!(h.forward(&live, Some("t1")).as_deref(), Some("t2"));
        assert_eq!(h.index(), 2);

        // Skipping t3 when active_tab is t3 also skips vps/offline2 and lands on t4.
        assert_eq!(h.forward(&live, Some("t3")).as_deref(), Some("t4"));
        assert_eq!(h.index(), 5);
    }

    #[test]
    fn rapid_back_forward_bursts_do_not_truncate() {
        let mut h = TabHistory::default();
        let live = set(&["t1", "t2", "t3", "t4"]);
        let ready = set(&[""]);
        for t in ["t1", "t2", "t3", "t4"] {
            h.sync(Some((t, "s1", None)), &live, &ready);
        }

        assert_eq!(h.back(&live, Some("t4")).as_deref(), Some("t3"));
        assert_eq!(h.back(&live, Some("t3")).as_deref(), Some("t2"));
        assert_eq!(h.forward(&live, Some("t2")).as_deref(), Some("t3"));
        assert_eq!(h.forward(&live, Some("t3")).as_deref(), Some("t4"));
        assert_eq!(h.len(), 4);
        assert_eq!(h.index(), 3);
    }

    #[test]
    fn back_and_forward_on_empty_or_bounds_return_none() {
        let mut empty = TabHistory::default();
        let live = set(&["t1"]);
        assert_eq!(empty.back(&live, None), None);
        assert_eq!(empty.forward(&live, None), None);

        let mut single = from_parts(vec![entry("t1", "s1", None)], 0);
        assert_eq!(single.back(&live, Some("t1")), None);
        assert_eq!(single.forward(&live, Some("t1")), None);
    }

    #[test]
    fn jump_to_exact_index_and_rejects_errors() {
        let mut h = from_parts(
            vec![
                entry("t1", "s1", None),
                entry("t2", "s1", None),
                entry("t3", "s1", None),
                entry("offline", "vps/s1", Some("vps")),
            ],
            2,
        );
        let live = set(&["t1", "t2", "t3"]);

        assert!(h.jump_to(9, None, &live).is_err());
        assert!(h.jump_to(2, None, &live).is_err());
        assert!(h.jump_to(3, None, &live).is_err());
        assert_eq!(h.index(), 2);

        assert_eq!(h.jump_to(0, None, &live).unwrap(), "t1");
        assert_eq!(h.index(), 0);
        assert_eq!(h.len(), 4);
    }

    #[test]
    fn jump_to_with_expected_tab_relocates_same_side_first() {
        let mut h = from_parts(
            vec![
                entry("x", "s1", None),
                entry("a", "s1", None),
                entry("b", "s1", None),
                entry("c", "s1", None),
                entry("x", "s1", None),
            ],
            3,
        );
        let live = set(&["x", "a", "b", "c"]);

        // Index 2 ("b") is on the back side of index 3 ("c"); both index 0 and 4 are distance 2.
        // Same-side preference chooses back entry index 0 instead of forward entry index 4.
        assert_eq!(h.jump_to(2, Some("x"), &live).unwrap(), "x");
        assert_eq!(h.index(), 0);
    }

    #[test]
    fn jump_to_with_expected_tab_when_prune_shifts_current_onto_target_picks_nearest() {
        let mut h = from_parts(
            vec![
                entry("dead", "s1", None),
                entry("x", "s1", None),
                entry("b", "s1", None),
                entry("c", "s1", None),
                entry("d", "s1", None),
                entry("x", "s1", None),
            ],
            2,
        );
        let live = set(&["x", "b", "c", "d"]);
        let ready = set(&[""]);

        assert!(h.prune(&live, &ready));
        assert_eq!(h.stack.iter().map(|e| e.tab.as_str()).collect::<Vec<_>>(), ["x", "b", "c", "d", "x"]);
        assert_eq!(h.index(), 1);

        // target_index == current_idx (1): must pick nearest match (0, dist 1), not prefer forward (4, dist 3).
        assert_eq!(h.jump_to(1, Some("x"), &live).unwrap(), "x");
        assert_eq!(h.index(), 0);
    }

    #[test]
    fn jump_to_with_expected_tab_nearest_when_only_other_side() {
        let mut h = from_parts(
            vec![
                entry("a", "s1", None),
                entry("b", "s1", None),
                entry("c", "s1", None),
                entry("x", "s1", None),
            ],
            1,
        );
        let live = set(&["a", "b", "c", "x"]);

        assert_eq!(h.jump_to(0, Some("x"), &live).unwrap(), "x");
        assert_eq!(h.index(), 3);
    }

    #[test]
    fn jump_to_with_expected_tab_rejects_missing_without_fallback() {
        let mut h = from_parts(
            vec![entry("t1", "s1", None), entry("t2", "s1", None), entry("t3", "s1", None)],
            2,
        );
        let live = set(&["t1", "t2", "t3", "missing"]);

        assert!(h.jump_to(0, Some("missing"), &live).is_err());
        assert_eq!(h.index(), 2);
    }

    #[test]
    fn jump_to_with_expected_tab_rejects_non_live_or_current() {
        let mut h = from_parts(
            vec![entry("t1", "s1", None), entry("t2", "s1", None), entry("t3", "s1", None)],
            2,
        );
        let live = set(&["t1", "t3"]);

        assert!(h.jump_to(1, Some("t2"), &live).is_err());
        assert!(h.jump_to(0, Some("t2"), &live).is_err());
        assert!(h.jump_to(2, Some("t3"), &live).is_err());
        assert!(h.jump_to(0, Some("t3"), &live).is_err());
        assert_eq!(h.index(), 2);
    }

    #[test]
    fn snapshot_returns_nearest_first_live_entries_excluding_current_and_active() {
        let h = from_parts(
            vec![
                entry("t1", "s1", None),
                entry("offline", "vps/s1", Some("vps")),
                entry("t2", "s1", None),
                entry("t3", "s2", None),
                entry("t4", "s2", Some("vps")),
            ],
            3,
        );
        let live = set(&["t1", "t2", "t3", "t4"]);

        let snap = h.snapshot(&live, Some("t2"));
        assert_eq!(
            snap,
            json!({
                "index": 3,
                "back": [
                    { "index": 0, "tab": "t1", "space": "s1", "machine": null }
                ],
                "forward": [
                    { "index": 4, "tab": "t4", "space": "s2", "machine": "vps" }
                ]
            })
        );

        let snap_normal = h.snapshot(&live, Some("t3"));
        assert_eq!(
            snap_normal["back"],
            json!([
                { "index": 2, "tab": "t2", "space": "s1", "machine": null },
                { "index": 0, "tab": "t1", "space": "s1", "machine": null }
            ])
        );
    }

    #[test]
    fn normalized_drops_empty_clamps_index_collapses_and_caps() {
        let raw = from_parts(
            vec![
                entry("", "s1", None),
                entry("t1", "s1", None),
                entry("t1", "s2", None),
                entry("", "s2", None),
                entry("t2", "s1", None),
            ],
            3, // points at empty entry dropped between t1 and t2
        );
        let norm = raw.normalized();
        assert_eq!(norm.stack, vec![entry("t1", "s2", None), entry("t2", "s1", None)]);
        assert_eq!(norm.index(), 0);

        let too_high = from_parts(vec![entry("t1", "s1", None), entry("t2", "s1", None)], 99).normalized();
        assert_eq!(too_high.index(), 1);

        let too_low = from_parts(vec![entry("t1", "s1", None), entry("t2", "s1", None)], -5).normalized();
        assert_eq!(too_low.index(), 0);

        let all_empty = from_parts(vec![entry("", "s1", None)], 0).normalized();
        assert_eq!(all_empty, TabHistory::default());

        let over_cap: Vec<HistoryEntry> = (0..(MAX_ENTRIES + 10)).map(|i| entry(&format!("t{i}"), "s1", None)).collect();
        let capped = from_parts(over_cap, 105).normalized();
        assert_eq!(capped.len(), MAX_ENTRIES);
        assert_eq!(capped.index(), 95);
        assert_eq!(capped.stack[0].tab, "t10");
    }

    #[test]
    fn serde_round_trip_and_missing_fields_default() {
        let h = from_parts(
            vec![entry("t1", "s1", None), entry("vps/t2", "vps/s1", Some("vps"))],
            1,
        );
        let serialized = serde_json::to_string(&h).unwrap();
        let round_trip: TabHistory = serde_json::from_str(&serialized).unwrap();
        assert_eq!(round_trip, h);

        let empty: TabHistory = serde_json::from_str("{}").unwrap();
        assert_eq!(empty, TabHistory::default());

        let minimal: TabHistory = serde_json::from_str(r#"{"stack":[{"tab":"t1"}],"index":0}"#).unwrap();
        assert_eq!(minimal.stack, vec![entry("t1", "", None)]);
        assert_eq!(minimal.index(), 0);
    }
}
