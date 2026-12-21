//! Presentation of application-owned scroll redraws. Input remains the
//! application's: only coherent row movement after wheel input is animated.

use crate::smooth_scroll::ScrollAnimation;
use std::collections::HashSet;
use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

const RESPONSE_WINDOW: Duration = Duration::from_millis(500);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScrollRegion {
    pub rows: Range<usize>,
    /// New row r contains the former row r + delta.
    pub delta: isize,
}

/// Match a single scrolling region without moving fixed headers or footers.
/// Hashes distinguish nonblank anchors; row equality verifies the motion.
fn detect<R: PartialEq>(
    old: &[R],
    new: &[R],
    direction: isize,
    mut anchor: impl FnMut(&R) -> Option<u64>,
) -> Option<ScrollRegion> {
    if old.len() != new.len() || new.len() < 5 || direction == 0 {
        return None;
    }
    let start = old.iter().zip(new).position(|(a, b)| a != b)?;
    let end = new.len()
        - old
            .iter()
            .zip(new)
            .rev()
            .take_while(|(a, b)| a == b)
            .count();
    // Static rows cannot establish motion. Check that enough changed anchors
    // exist before comparing offsets, and avoid rechecking them in every run.
    let keys: Vec<_> = old.iter().zip(new)
        .map(|(a, b)| (a != b).then(|| anchor(b)).flatten()).collect();
    let mut distinct = [0; 3];
    let mut count = 0;
    for &key in keys.iter().flatten() {
        if !distinct[..count].contains(&key) {
            distinct[count] = key;
            count += 1;
            if count == 3 { break; }
        }
    }
    if count < 3 { return None; }
    let mut best: Option<(usize, ScrollRegion)> = None;
    let mut ambiguous = false;
    // A delayed/coalesced redraw can move more than half a viewport. Three
    // distinct equal text anchors still establish the displacement; requiring
    // half the old screen made otherwise coherent fast scrolling snap.
    for distance in 1..=(end - start).saturating_sub(3) {
        // Even a perfect remaining run cannot beat this match. This bounds
        // full-screen, small wheel steps by their distance instead of height².
        // Keep equal scores in play so ambiguity still falls back immediately.
        if best.as_ref().is_some_and(|(score, _)| *score > 3 * (end - start - distance)) {
            break;
        }
        let delta = distance as isize * direction.signum();
        let mut run = start;
        while run < end {
            let matches = |r: usize| {
                let previous = r as isize + delta;
                previous >= start as isize
                    && previous < end as isize
                    && old[previous as usize] == new[r]
            };
            if !matches(run) {
                run += 1;
                continue;
            }
            let first = run;
            let mut anchors = HashSet::new();
            while run < end {
                if matches(run) {
                    if let Some(key) = keys[run] {
                        anchors.insert(key);
                    }
                } else {
                    // Hover highlights recolor a row without changing its text.
                    // Such a row continues a run but is not evidence for it.
                    let from = run as isize + delta;
                    let recolored = from >= start as isize && from < end as isize
                        && keys[run].is_some() && keys[run] == anchor(&old[from as usize]);
                    if !recolored { break; }
                }
                run += 1;
            }
            if anchors.len() < 3 {
                continue;
            }
            let region = ScrollRegion {
                rows: first.min((first as isize + delta) as usize)
                    ..run.max((run as isize + delta) as usize),
                delta,
            };
            let score = (run - first) + anchors.len() * 2;
            match &best {
                None => {
                    best = Some((score, region));
                    ambiguous = false;
                }
                Some((previous, _)) if score > *previous => {
                    best = Some((score, region));
                    ambiguous = false;
                }
                Some((previous, _)) if score == *previous => ambiguous = true,
                _ => {}
            }
        }
    }
    if ambiguous {
        None
    } else {
        best.map(|(_, region)| region)
    }
}

#[derive(Clone, Debug)]
pub struct Layer<R> {
    pub region: Range<usize>,
    /// Absolute screen row of rows[0], including outgoing guard rows.
    pub first_row: isize,
    pub rows: Rc<[R]>,
    pub offset_rows: f64,
}

struct Motion<R> {
    layer: Layer<R>,
    animation: ScrollAnimation,
}

pub struct ApplicationScroll<R> {
    previous: Vec<R>,
    intent: Option<(isize, Duration)>,
    motion: Option<Motion<R>>,
    /// Edge row known to hold scrolling text under a fixed overlay.
    covered: Option<usize>,
}

impl<R> Default for ApplicationScroll<R> {
    fn default() -> Self {
        Self {
            previous: Vec::new(),
            intent: None,
            motion: None,
            covered: None,
        }
    }
}

impl<R: Clone + PartialEq> ApplicationScroll<R> {
    /// Wheel direction, not a fabricated terminal scroll command. Programs
    /// still receive the exact same encoded events as before.
    pub fn wheel(&mut self, rows: i32, now: Duration) {
        if rows != 0 {
            self.intent = Some((-(rows.signum() as isize), now + RESPONSE_WINDOW));
        }
    }

    pub fn finish(&mut self) -> bool {
        self.intent = None;
        self.motion.take().is_some()
    }

    pub fn reset(&mut self) {
        self.finish();
        self.previous.clear();
        self.covered = None;
    }

    fn advance(&mut self, now: Duration) {
        if let Some(motion) = &mut self.motion {
            let (offset, _, active) = motion.animation.sample(now);
            if !active {
                self.motion = None;
                return;
            }
            motion.layer.offset_rows = offset;
        }
    }

    #[cfg(test)]
    pub fn update(
        &mut self,
        rows: &[R],
        now: Duration,
        anchor: impl FnMut(&R) -> Option<u64>,
    ) -> Option<ScrollRegion> {
        self.update_with_overlays(rows, now, anchor, |_, _| false)
    }

    #[cfg(test)]
    pub fn update_with_overlays(
        &mut self,
        rows: &[R],
        now: Duration,
        anchor: impl FnMut(&R) -> Option<u64>,
        overlay: impl FnMut(&R, &R) -> bool,
    ) -> Option<ScrollRegion> {
        self.update_covered(rows, now, anchor, overlay, |_, _, _| None::<(R, bool)>)
    }

    /// An overlay beside the moving rows (a jump-to-bottom button) can share
    /// its row with scrolling text. That text belongs to the region; leaving
    /// it out makes the edge jump ahead of the rows next to it.
    /// Returns the row and its uncovered text in the new and previous frames.
    fn covered_edge(
        &mut self,
        scroll: &ScrollRegion,
        rows: &[R],
        mut uncover: impl FnMut(&R, &R, &R) -> Option<(R, bool)>,
    ) -> Option<(usize, R, R)> {
        let below = Some(scroll.rows.end).filter(|y| *y < rows.len());
        let above = scroll.rows.start.checked_sub(1);
        for y in [below, above].into_iter().flatten() {
            let inside = |at: isize| (at >= 0 && scroll.rows.contains(&(at as usize))).then_some(at as usize);
            let found = if let Some(from) = inside(y as isize + scroll.delta) {
                let text = &self.previous[from];
                uncover(&rows[y], text, &self.previous[y])
                    .map(|(old, sure)| (text.clone(), old, sure))
            } else if let Some(to) = inside(y as isize - scroll.delta) {
                let text = &rows[to];
                uncover(&self.previous[y], text, &rows[y])
                    .map(|(new, sure)| (new, text.clone(), sure))
            } else {
                None
            };
            let known = self.covered == Some(y)
                || self.motion.as_ref().is_some_and(|m| m.layer.region.contains(&y));
            match found {
                // Blank text alone cannot tell a covered row from fixed chrome.
                Some((new, old, sure)) if sure || known => {
                    self.covered = Some(y);
                    return Some((y, new, old));
                }
                None if self.covered == Some(y) => self.covered = None,
                _ => {}
            }
        }
        None
    }

    /// A small background-backed overlay may repaint inside the moving area.
    /// Its caller paints those changed cells at their fixed screen positions.
    /// `uncover(covered, text, row)` returns `row` without the overlay when
    /// `covered` can be `text` plus an overlay, and whether that is certain.
    pub fn update_covered(
        &mut self,
        rows: &[R],
        now: Duration,
        mut anchor: impl FnMut(&R) -> Option<u64>,
        mut overlay: impl FnMut(&R, &R) -> bool,
        mut uncover: impl FnMut(&R, &R, &R) -> Option<(R, bool)>,
    ) -> Option<ScrollRegion> {
        self.advance(now);
        if self.previous == rows {
            return None;
        }
        let detected = self
            .intent
            .filter(|(_, deadline)| now <= *deadline)
            .and_then(|(direction, _)| detect(&self.previous, rows, direction, &mut anchor));
        let observed = detected.clone();
        if let Some(scroll) = detected {
            let edge = self.covered_edge(&scroll, rows, uncover);
            let new = |y: usize| match &edge {
                Some((at, text, _)) if *at == y => text,
                _ => &rows[y],
            };
            let previous = |y: usize| match &edge {
                Some((at, _, text)) if *at == y => text,
                _ => &self.previous[y],
            };
            let mut wide = scroll.rows.clone();
            if let Some((y, _, _)) = &edge {
                wide = wide.start.min(*y)..wide.end.max(y + 1);
            }
            let prior = self.motion.take().filter(|m| {
                let old = &m.layer.region;
                old.start.max(wide.start) < old.end.min(wide.end)
            });
            // A fixed overlay can split a transcript. If the larger region
            // cannot be shown, keep the already moving part instead of
            // restarting its curve at a whole-row position.
            let mut narrow = wide.clone();
            if let Some(m) = &prior {
                let old = &m.layer.region;
                narrow = old.start.max(wide.start)..old.end.min(wide.end);
                // Equal blank rows hide the edges of one step. Keep the rows
                // that moved before while they still agree with this shift;
                // otherwise the region could only shrink during a gesture.
                let both = old.start.min(wide.start)..old.end.max(wide.end);
                let inside = |at: isize| (at >= 0 && both.contains(&(at as usize))).then_some(at as usize);
                let agrees = |y: usize| {
                    let from = inside(y as isize + scroll.delta).map(|from| new(y) == previous(from));
                    let to = inside(y as isize - scroll.delta).map(|to| new(to) == previous(y));
                    (from.is_some() || to.is_some()) && from.unwrap_or(true) && to.unwrap_or(true)
                };
                if both.clone().filter(|y| !wide.contains(y)).all(agrees) {
                    wide = both;
                }
            }
            for region in [wide, narrow] {
                let (first, old, offset, velocity) = match &prior {
                    Some(m) => (m.layer.first_row, m.layer.rows.clone(), m.layer.offset_rows, m.animation.sample(now).1),
                    None => (
                        region.start as isize,
                        region.clone().map(|y| previous(y).clone()).collect(),
                        0.0,
                        0.0,
                    ),
                };
                // Input can outrun the easing. Limit the lag to the rows on
                // screen instead of dropping the motion, which would snap.
                let limit = region.len() as f64 - 1.0;
                let offset = (offset + scroll.delta as f64).clamp(-limit, limit);
                if offset.abs() <= 1e-9 {
                    continue;
                }
                let top = region.start as isize - offset.max(0.0).ceil() as isize;
                let bottom = region.end as isize + (-offset).max(0.0).ceil() as isize;
                let buffer: Option<Vec<R>> = (top..bottom)
                    .map(|at| {
                        if at >= 0 && region.contains(&(at as usize)) {
                            Some(new(at as usize).clone())
                        } else {
                            let old_at = at + scroll.delta - first;
                            (old_at >= 0).then(|| old.get(old_at as usize).cloned()).flatten()
                        }
                    })
                    .collect();
                if let Some(buffer) = buffer {
                    self.motion = Some(Motion {
                        layer: Layer {
                            region,
                            first_row: top,
                            rows: buffer.into(),
                            offset_rows: offset,
                        },
                        animation: ScrollAnimation::new(offset, 0.0, velocity, now),
                    });
                    break;
                }
            }
        } else if let Some(motion) = &mut self.motion {
            let layer = &mut motion.layer;
            let mut changed = 0;
            let mut recolored = Vec::new();
            let keep = rows.len() == self.previous.len() && layer.region.clone().all(|at| {
                let index = (at as isize - layer.first_row) as usize;
                let base = &layer.rows[index];
                // A fixed overlay that did not repaint is not a change.
                if base == &rows[at] || rows[at] == self.previous[at] {
                    return true;
                }
                // Hover can recolor a moving row between two scroll steps.
                let text = anchor(&rows[at]);
                if text.is_some() && text == anchor(base) {
                    recolored.push((index, at));
                    return true;
                }
                changed += 1;
                changed <= 2 && overlay(base, &rows[at])
            });
            if !keep {
                // Very fast input can replace every row between two frames.
                // While the same region is already moving that way, let the
                // new rows follow the old ones instead of snapping.
                let region = layer.region.clone();
                let direction = self.intent.filter(|(_, deadline)| now <= *deadline)
                    .map_or(0, |(direction, _)| direction);
                let follows = rows.len() == self.previous.len()
                    && direction as f64 * layer.offset_rows > 0.0
                    && (0..rows.len()).all(|at| region.contains(&at) || rows[at] == self.previous[at])
                    && region.clone().filter(|&at| rows[at] != self.previous[at] && anchor(&rows[at]).is_some()).take(3).count() == 3;
                let limit = region.len() as isize - 1;
                self.motion = follows.then(|| {
                    let start = (region.start as isize - layer.first_row) as usize;
                    let old = &layer.rows[start..start + region.len()];
                    let new = &rows[region.clone()];
                    let mut buffer: Vec<R> = if direction < 0 {
                        new.iter().chain(&old[1..]).cloned().collect()
                    } else {
                        old[..old.len() - 1].iter().chain(new).cloned().collect()
                    };
                    let first_row = region.start as isize - if direction > 0 { limit } else { 0 };
                    // Without overlapping rows, the prior layer still identifies the fixed overlay.
                    if let Some(y) = self.covered.filter(|y| region.contains(y)) {
                        if let Some((text, _)) = uncover(&self.previous[y], &old[y - region.start], &rows[y]) {
                            buffer[(y as isize - first_row) as usize] = text;
                        }
                    }
                    let offset = (direction * limit) as f64;
                    Motion {
                        layer: Layer {
                            first_row,
                            region,
                            rows: buffer.into(),
                            offset_rows: offset,
                        },
                        animation: ScrollAnimation::new(offset, 0.0, 0.0, now),
                    }
                });
            } else if !recolored.is_empty() {
                let mut buffer = layer.rows.to_vec();
                for (index, at) in recolored {
                    buffer[index] = rows[at].clone();
                }
                layer.rows = buffer.into();
            }
        }
        self.previous.clear();
        self.previous.extend_from_slice(rows);
        observed
    }

    pub fn layer(&mut self, now: Duration) -> Option<Layer<R>> {
        self.advance(now);
        self.motion.as_ref().map(|motion| motion.layer.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::hash::{Hash, Hasher};

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }
    fn frame(first: usize) -> Vec<String> {
        ["header".to_owned()]
            .into_iter()
            .chain((first..first + 12).map(|n| format!("chat row {n}")))
            .chain(["separator".into(), "composer".into(), "status".into()])
            .collect()
    }
    fn key(row: &String) -> Option<u64> {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        row.hash(&mut h);
        (!row.trim().is_empty()).then(|| h.finish())
    }
    fn started() -> ApplicationScroll<String> {
        let mut s = ApplicationScroll::default();
        s.update(&frame(100), ms(0), key);
        s
    }

    #[test]
    fn fixed_header_and_composer_do_not_join_the_scroll_region() {
        let found = detect(&frame(100), &frame(97), -1, key).unwrap();
        assert_eq!(
            found,
            ScrollRegion {
                rows: 1..13,
                delta: -3
            }
        );
        assert!(detect(&frame(100), &frame(97), 1, key).is_none());
    }

    #[test]
    fn ordinary_output_without_wheel_input_is_never_animated() {
        let mut s = started();
        s.update(&frame(103), ms(1), key);
        assert!(s.layer(ms(1)).is_none());
    }

    #[test]
    fn stale_wheel_input_does_not_animate_later_output() {
        let mut s = started();
        s.wheel(-3, ms(0));
        s.update(&frame(103), ms(501), key);
        assert!(s.layer(ms(501)).is_none());
    }

    #[test]
    fn upward_scroll_keeps_outgoing_bottom_rows_until_settled() {
        let mut s = started();
        s.wheel(3, ms(1));
        s.update(&frame(97), ms(2), key);
        let start = s.layer(ms(2)).unwrap();
        assert_eq!(start.offset_rows, -3.0);
        assert_eq!(start.first_row, 1);
        assert_eq!(start.rows.last().unwrap(), "chat row 111");
        assert_eq!(start.rows[3], "chat row 100");
        assert!(s.layer(ms(62)).unwrap().offset_rows > -3.0);
        assert!(s.layer(ms(162)).is_none());
        assert!(s.layer(ms(1000)).is_none());
    }

    #[test]
    fn downward_scroll_keeps_outgoing_top_rows() {
        let mut s = started();
        s.wheel(-3, ms(1));
        s.update(&frame(103), ms(2), key);
        let start = s.layer(ms(2)).unwrap();
        assert_eq!(start.offset_rows, 3.0);
        assert_eq!(start.first_row, -2);
        assert_eq!(start.rows[0], "chat row 100");
        assert_eq!(start.rows[3], "chat row 103");
    }

    #[test]
    fn repeated_scroll_preserves_the_current_visual_position() {
        let mut s = started();
        s.wheel(3, ms(0));
        s.update(&frame(97), ms(1), key);
        let old = s.layer(ms(31)).unwrap();
        let velocity = s.motion.as_ref().unwrap().animation.sample(ms(31)).1;
        s.wheel(3, ms(31));
        s.update(&frame(94), ms(31), key);
        let new = s.layer(ms(31)).unwrap();
        assert!((s.motion.as_ref().unwrap().animation.sample(ms(31)).1 - velocity).abs() < 1e-9);
        assert!((new.offset_rows - (old.offset_rows - 3.0)).abs() < 1e-9);
        for (i, row) in old.rows.iter().enumerate() {
            let y = old.first_row as f64 + i as f64 + old.offset_rows;
            if y + 1.0 > old.region.start as f64 && y < old.region.end as f64 {
                let at = new.rows.iter().position(|r| r == row).unwrap();
                let new_y = new.first_row as f64 + at as f64 + new.offset_rows;
                assert!((new_y - y).abs() < 1e-9);
            }
        }
    }

    #[test]
    fn reversing_scroll_retains_rows_needed_at_both_edges() {
        let mut s = started();
        s.wheel(3, ms(0));
        s.update(&frame(97), ms(1), key);
        let old = s.layer(ms(31)).unwrap();
        s.wheel(-3, ms(31));
        s.update(&frame(100), ms(31), key);
        let new = s.layer(ms(31)).unwrap();
        assert!((new.offset_rows - (old.offset_rows + 3.0)).abs() < 1e-9);
        assert_eq!(new.region, 1..13);
    }

    #[test]
    fn immediately_reversing_to_the_presented_frame_needs_no_animation() {
        let mut s = started();
        s.wheel(3, ms(1));
        s.update(&frame(97), ms(1), key);
        s.wheel(-3, ms(1));
        s.update(&frame(100), ms(1), key);
        assert!(s.layer(ms(1)).is_none());
    }

    #[test]
    fn footer_updates_do_not_move_or_interrupt_the_chat() {
        let mut s = started();
        s.wheel(3, ms(0));
        s.update(&frame(97), ms(1), key);
        let mut update = frame(97);
        *update.last_mut().unwrap() = "busy".into();
        s.update(&update, ms(10), key);
        assert_eq!(s.layer(ms(10)).unwrap().region, 1..13);
    }

    #[test]
    fn a_small_overlay_keeps_motion_without_overwriting_the_text_under_it() {
        let mut s = started();
        s.wheel(3, ms(0));
        s.update(&frame(97), ms(1), key);
        let mut with_overlay = frame(97);
        with_overlay[11] = "jump-to-bottom overlay".into();
        s.update_with_overlays(&with_overlay, ms(20), key, |_, row| {
            row == "jump-to-bottom overlay"
        });
        let layer = s.layer(ms(20)).unwrap();
        assert_eq!(
            layer.rows[(11isize - layer.first_row) as usize],
            "chat row 107"
        );
        // Removing the overlay reveals the retained underlying text.
        s.update_with_overlays(&frame(97), ms(30), key, |_, _| false);
        assert!(s.layer(ms(30)).is_some());
    }

    fn row_position(layer: &Layer<String>, row: &str) -> f64 {
        layer.first_row as f64
            + layer.rows.iter().position(|r| r == row).unwrap() as f64
            + layer.offset_rows
    }

    #[test]
    fn a_fixed_overlay_does_not_reset_the_next_wheel_animation() {
        let mut s = started();
        s.wheel(3, ms(1));
        s.update(&frame(97), ms(2), key);
        let mut overlay = frame(97);
        overlay[11] = "jump-to-bottom overlay".into();
        s.update_with_overlays(&overlay, ms(20), key, |_, row| row.ends_with("overlay"));
        let before = s.layer(ms(32)).unwrap();
        let velocity = s.motion.as_ref().unwrap().animation.sample(ms(32)).1;

        s.wheel(3, ms(32));
        let mut next = frame(94);
        next[11] = "jump-to-bottom overlay".into();
        s.update_with_overlays(&next, ms(32), key, |_, row| row.ends_with("overlay"));
        let after = s.layer(ms(32)).unwrap();
        assert_eq!(after.region, 1..11);
        assert!((row_position(&before, "chat row 100") - row_position(&after, "chat row 100")).abs() < 1e-9);
        assert!((s.motion.as_ref().unwrap().animation.sample(ms(32)).1 - velocity).abs() < 1e-9);
        assert!(!after.rows.iter().any(|r| r.ends_with("overlay")));

        // When the overlay disappears, newly matched edge rows must not
        // inherit an offset they never had. The already moving text keeps it.
        let before = s.layer(ms(62)).unwrap();
        s.wheel(3, ms(62));
        s.update(&frame(91), ms(62), key);
        let after = s.layer(ms(62)).unwrap();
        assert_eq!(after.region, 1..11);
        assert!((row_position(&before, "chat row 97") - row_position(&after, "chat row 97")).abs() < 1e-9);
        assert!(s.layer(ms(222)).is_none());
    }

    #[test]
    fn coalesced_redraws_can_move_more_than_half_the_viewport() {
        for (first, direction) in [(91, 3), (109, -3)] {
            let mut s = started();
            s.wheel(direction, ms(1));
            let found = s.update(&frame(first), ms(2), key).unwrap();
            assert_eq!(found.rows, 1..13);
            assert_eq!(found.delta, first as isize - 100);
            let layer = s.layer(ms(2)).unwrap();
            assert!((row_position(&layer, "chat row 100") - 1.0).abs() < 1e-9);
            assert!(s.layer(ms(82)).unwrap().offset_rows.abs() < 9.0);
            assert!(s.layer(ms(162)).is_none());
        }
        // With fewer than three remaining anchors, there is no reliable
        // correspondence. Keep the existing immediate fallback.
        let mut s = started();
        s.wheel(3, ms(1));
        assert!(s.update(&frame(89), ms(2), key).is_none());
        assert!(s.layer(ms(2)).is_none());
    }

    #[test]
    fn a_different_scroll_region_does_not_inherit_previous_motion() {
        let panels = |top, bottom| {
            let mut rows = frame(top);
            rows.extend((bottom..bottom + 12).map(|n| format!("other panel {n}")));
            rows.push("fixed footer".into());
            rows
        };
        let mut s = ApplicationScroll::default();
        s.update(&panels(100, 200), ms(0), key);
        s.wheel(3, ms(1));
        s.update(&panels(97, 200), ms(2), key);
        assert_eq!(s.layer(ms(32)).unwrap().region, 1..13);
        s.wheel(3, ms(32));
        s.update(&panels(97, 197), ms(32), key);
        let layer = s.layer(ms(32)).unwrap();
        assert_eq!(layer.region, 16..28);
        assert_eq!(layer.offset_rows, -3.0);
    }

    #[test]
    fn partial_blank_edge_redraws_keep_the_overlapping_text_in_place() {
        let paragraphs = |first| {
            let mut rows = vec!["header".to_owned()];
            rows.extend((first..first + 18).map(|n| {
                if n % 3 == 0 { String::new() } else { format!("paragraph {n}") }
            }));
            rows.extend(["composer".into(), "status".into()]);
            rows
        };
        let mut s = ApplicationScroll::default();
        s.update(&paragraphs(102), ms(0), key);
        s.wheel(3, ms(1));
        s.update(&paragraphs(99), ms(2), key);
        assert_eq!(s.layer(ms(2)).unwrap().region, 2..19);
        // Agent TUIs can split the next wheel batch into unequal row shifts.
        s.wheel(2, ms(32));
        s.update(&paragraphs(97), ms(32), key);
        let before = s.layer(ms(62)).unwrap();
        s.wheel(3, ms(62));
        assert_eq!(s.update(&paragraphs(94), ms(62), key).unwrap().rows, 1..18);
        let after = s.layer(ms(62)).unwrap();
        // Row 1 joins again and row 18 stays, although both were blank edges.
        assert_eq!(after.region, 1..19);
        assert!((row_position(&before, "paragraph 103") - row_position(&after, "paragraph 103")).abs() < 1e-9);
    }

    fn uncover(covered: &String, text: &String, row: &String) -> Option<(String, bool)> {
        (covered.strip_suffix("|button")? == text).then(|| (row.trim_end_matches("|button").to_owned(), !text.is_empty()))
    }
    fn button_frame(first: usize) -> Vec<String> {
        let mut rows = frame(first);
        rows[12].push_str("|button");
        rows
    }
    fn covered_update(s: &mut ApplicationScroll<String>, rows: &[String], at: u64) {
        s.update_covered(rows, ms(at), key, |base, row| row.strip_suffix("|button") == Some(base), uncover);
    }

    #[test]
    fn text_sharing_its_row_with_a_button_moves_with_the_transcript() {
        for (wheel, step) in [(3, -3isize), (-3, 3)] {
            let mut s = ApplicationScroll::default();
            covered_update(&mut s, &button_frame(100), 0);
            let mut first = 100isize;
            for at in [2, 32, 62, 92] {
                let before = s.layer(ms(at));
                s.wheel(wheel, ms(at));
                first += step;
                covered_update(&mut s, &button_frame(first as usize), at);
                let after = s.layer(ms(at)).unwrap();
                assert_eq!(after.region, 1..13);
                assert!(!after.rows.iter().any(|r| r.contains("button")));
                // Visible rows are consecutive and do not jump between updates.
                for pair in after.rows.windows(2) {
                    let n = |r: &String| r.rsplit(' ').next().unwrap().parse::<usize>().unwrap();
                    assert_eq!(n(&pair[0]) + 1, n(&pair[1]));
                }
                if let Some(before) = before {
                    let row = format!("chat row {}", first - step + 6);
                    assert!((row_position(&before, &row) - row_position(&after, &row)).abs() < 1e-9);
                }
            }
            // The button alone changing does not stop the motion.
            covered_update(&mut s, &frame(first as usize), 100);
            assert!(s.layer(ms(100)).is_some());
            assert!(s.layer(ms(260)).is_none());
        }
    }

    #[test]
    fn a_full_screen_jump_keeps_the_button_out_of_the_moving_rows() {
        for (wheel, step) in [(3, -3isize), (-3, 3)] {
            let mut s = ApplicationScroll::default();
            covered_update(&mut s, &button_frame(100), 0);
            s.wheel(wheel, ms(1));
            covered_update(&mut s, &button_frame((100 + step) as usize), 2);
            for (at, multiple) in [(18, 15), (34, 30)] {
                let first = (100 + step * multiple) as usize;
                s.wheel(wheel, ms(at));
                covered_update(&mut s, &button_frame(first), at);
                let layer = s.layer(ms(at)).unwrap();
                assert!(!layer.rows.iter().any(|row| row.contains("button")));
                assert_eq!(layer.rows[(12 - layer.first_row) as usize], frame(first)[12]);
            }
        }
    }

    #[test]
    fn fast_input_limits_the_lag_without_dropping_the_motion() {
        for (wheel, step) in [(6, -6isize), (-6, 6)] {
            let mut s = started();
            let mut first = 100isize;
            for i in 0..8 {
                let at = 2 + i * 16;
                s.wheel(wheel, ms(at));
                first += step;
                s.update(&frame(first as usize), ms(at), key);
                let layer = s.layer(ms(at)).unwrap();
                assert_eq!(layer.region, 1..13);
                assert!(layer.offset_rows.abs() <= 11.0 && layer.offset_rows * step as f64 > 0.0);
                for pair in layer.rows.windows(2) {
                    let n = |r: &String| r.rsplit(' ').next().unwrap().parse::<usize>().unwrap();
                    assert_eq!(n(&pair[0]) + 1, n(&pair[1]));
                }
            }
            assert!(s.layer(ms(2 + 7 * 16 + 160)).is_none());
        }
    }

    #[test]
    fn a_jump_past_the_screen_continues_only_an_active_scroll() {
        for (wheel, step) in [(3, -3isize), (-3, 3)] {
            let mut s = started();
            s.wheel(wheel, ms(1));
            s.update(&frame((100 + step) as usize), ms(2), key);
            let far = frame((100 + step * 15) as usize);
            s.wheel(wheel, ms(18));
            assert!(s.update(&far, ms(18), key).is_none());
            let layer = s.layer(ms(18)).unwrap();
            assert_eq!((layer.region.clone(), layer.offset_rows), (1..13, 11.0 * step.signum() as f64));
            for y in 1..13 {
                assert_eq!(layer.rows[(y as isize - layer.first_row) as usize], far[y]);
            }
            let needed = if step < 0 { 1..24 } else { -10..13 };
            assert_eq!(layer.first_row..layer.first_row + layer.rows.len() as isize, needed);
            assert!(s.layer(ms(178)).is_none());

            // Without an active scroll, or when fixed rows change too, it is another view.
            let mut s = started();
            s.wheel(wheel, ms(1));
            s.update(&far, ms(2), key);
            assert!(s.layer(ms(2)).is_none());
            let mut s = started();
            s.wheel(wheel, ms(1));
            s.update(&frame((100 + step) as usize), ms(2), key);
            let mut other = far.clone();
            other[0] = "another view".into();
            s.update(&other, ms(18), key);
            assert!(s.layer(ms(18)).is_none());
        }
    }

    #[test]
    fn a_recolored_row_does_not_split_the_transcript() {
        let text = |row: &String| key(&row.replace("<hover>", ""));
        let hover = |first| {
            let mut rows = frame(first);
            rows[6].push_str("<hover>");
            rows
        };
        let found = detect(&hover(100), &hover(97), -1, text).unwrap();
        assert_eq!(found, ScrollRegion { rows: 1..13, delta: -3 });

        // Recoloring without a scroll moves with its row and keeps the motion.
        let mut s = started();
        s.wheel(3, ms(1));
        s.update(&frame(97), ms(2), text);
        let before = s.layer(ms(20)).unwrap();
        s.update(&hover(97), ms(20), text);
        let after = s.layer(ms(20)).unwrap();
        assert_eq!(after.offset_rows, before.offset_rows);
        assert_eq!(after.rows[(6 - after.first_row) as usize], hover(97)[6]);
    }

    #[test]
    fn a_fixed_row_beside_the_transcript_stays_fixed() {
        let with_bar = |first, text: &str| {
            let mut rows = frame(first);
            rows[13] = format!("{text}|button");
            rows
        };
        for bar in ["status", ""] {
            let mut s = ApplicationScroll::default();
            covered_update(&mut s, &with_bar(100, bar), 0);
            for (at, first) in [(2, 97), (32, 94)] {
                s.wheel(3, ms(at));
                covered_update(&mut s, &with_bar(first, bar), at);
                assert_eq!(s.layer(ms(at)).unwrap().region, 1..13);
            }
        }
    }

    #[test]
    fn editing_the_chat_or_resizing_cancels_old_motion() {
        let mut s = started();
        s.wheel(3, ms(0));
        s.update(&frame(97), ms(1), key);
        let mut update = frame(97);
        update[5] = "different content".into();
        s.update(&update, ms(10), key);
        assert!(s.layer(ms(10)).is_none());
        s.update(&[], ms(11), key);
        assert!(s.layer(ms(11)).is_none());
    }

    #[test]
    fn finish_cancels_presentation_and_pending_wheel_intent() {
        let mut s = started();
        s.wheel(3, ms(0));
        s.update(&frame(97), ms(1), key);
        assert!(s.finish());
        assert!(s.layer(ms(2)).is_none());
        s.update(&frame(94), ms(3), key);
        assert!(s.layer(ms(3)).is_none());
    }

    #[test]
    fn static_periodic_content_is_not_motion_when_only_chrome_changes() {
        let mut old = vec!["header".to_owned()];
        old.extend(["a", "b", "c"].repeat(5).into_iter().map(String::from));
        old.push("footer".into());
        let mut new = old.clone();
        new[0] = "updated header".into();
        *new.last_mut().unwrap() = "updated footer".into();
        assert!(detect(&old, &new, -1, key).is_none());
    }

    #[test]
    fn repeated_or_blank_rows_are_not_sufficient_evidence() {
        let mut old = vec!["same".to_owned(); 20];
        let mut new = old.clone();
        new[0] = "new title".into();
        assert!(detect(&old, &new, -1, key).is_none());
        old.fill(String::new());
        new = old.clone();
        new[0] = "only one anchor".into();
        assert!(detect(&old, &new, -1, key).is_none());
    }

    #[test]
    fn animation_frames_share_the_retained_rows() {
        let mut s = started();
        s.wheel(3, ms(0));
        s.update(&frame(97), ms(1), key);
        let a = s.layer(ms(10)).unwrap();
        let b = s.layer(ms(20)).unwrap();
        assert!(Rc::ptr_eq(&a.rows, &b.rows));
        assert!(b.offset_rows > a.offset_rows);
    }

    #[test]
    fn colliding_anchor_hashes_still_require_equal_rows() {
        assert!(detect(&frame(100), &frame(97), -1, |_| Some(42)).is_none());
    }
}
