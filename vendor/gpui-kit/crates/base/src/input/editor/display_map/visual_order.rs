//! Caret geometry for rows whose glyphs aren't in byte order.
//!
//! Right-to-left text is drawn from its last letter to its first, so the first glyph at or past
//! an index, which is what `LineLayout::x_for_index` looks for, is the row's last letter
//! wherever the caret is. Here each letter keeps its edges and its direction: a caret before a
//! right-to-left letter is on that letter's right.
use gpui::{LineLayout, Pixels};
use std::ops::Range;

/// The glyphs drawn for one stretch of text: a letter with its marks, or a ligature.
struct Cluster {
    range: Range<usize>,
    left: Pixels,
    right: Pixels,
    rtl: bool,
}

impl Cluster {
    fn start_x(&self) -> Pixels {
        if self.rtl { self.right } else { self.left }
    }

    fn end_x(&self) -> Pixels {
        if self.rtl { self.left } else { self.right }
    }
}

/// A row's clusters, from left to right.
pub(super) struct VisualOrder(Vec<Cluster>);

impl VisualOrder {
    /// `None` for a row without right-to-left text, which `LineLayout` places by itself.
    pub(super) fn new(text: &str, layout: &LineLayout) -> Option<Self> {
        if text.is_ascii() || !text.chars().any(is_rtl) {
            return None;
        }
        let mut clusters: Vec<Cluster> = Vec::new();
        for glyph in layout.runs.iter().flat_map(|run| &run.glyphs) {
            match clusters.last_mut() {
                Some(last) if last.range.start == glyph.index => {
                    last.left = last.left.min(glyph.position.x);
                }
                _ => clusters.push(Cluster {
                    range: glyph.index..text.len(),
                    left: glyph.position.x,
                    right: layout.width,
                    rtl: false,
                }),
            }
        }

        // A cluster's text runs to the next one's in the text; its box, to the next one's on screen.
        let mut starts: Vec<usize> = clusters.iter().map(|c| c.range.start).collect();
        starts.sort_unstable();
        for ix in 0..clusters.len() {
            let start = clusters[ix].range.start;
            if let Some(&end) = starts.get(starts.partition_point(|&s| s <= start)) {
                clusters[ix].range.end = end;
            }
            if let Some(next) = clusters.get(ix + 1) {
                clusters[ix].right = next.left;
            }
        }

        // A letter has its own direction. A space or punctuation goes by the text drawn beside it,
        // else (a mark on its own at the row's end) by the row's, which is its first letter's.
        let row_rtl = text.chars().find(|c| c.is_alphabetic()).is_some_and(is_rtl);
        for ix in 0..clusters.len() {
            let range = clusters[ix].range.clone();
            clusters[ix].rtl = match text.get(range.clone()).and_then(|text| text.chars().next()) {
                Some(c) if is_rtl(c) => true,
                Some(c) if c.is_alphanumeric() => false,
                _ => {
                    let left = ix.checked_sub(1).map(|ix| &clusters[ix].range);
                    let right = clusters.get(ix + 1).map(|c| &c.range);
                    if left.is_some_and(|left| left.start == range.end)
                        || right.is_some_and(|right| right.end == range.start)
                    {
                        true
                    } else if left.is_some_and(|left| left.end == range.start)
                        || right.is_some_and(|right| right.start == range.end)
                    {
                        false
                    } else {
                        row_rtl
                    }
                }
            };
        }
        (!clusters.is_empty()).then_some(Self(clusters))
    }

    /// The cluster holding `index`, or the text's last one for its end.
    fn cluster_at(&self, index: usize) -> &Cluster {
        self.0
            .iter()
            .find(|c| c.range.contains(&index))
            .or_else(|| self.0.iter().max_by_key(|c| c.range.end))
            .expect("a visual order has clusters")
    }

    pub(super) fn x_for_index(&self, index: usize) -> Pixels {
        let cluster = self.cluster_at(index);
        if index <= cluster.range.start {
            cluster.start_x()
        } else {
            cluster.end_x()
        }
    }

    pub(super) fn closest_index_for_x(&self, x: Pixels) -> usize {
        let cluster = self
            .0
            .iter()
            .find(|c| x < c.right)
            .or(self.0.last())
            .expect("a visual order has clusters");
        let on_left = x < cluster.left + (cluster.right - cluster.left) / 2.;
        if on_left == cluster.rtl {
            cluster.range.end
        } else {
            cluster.range.start
        }
    }

    /// The left and right edges of the text in `range`, which can take in other text between them
    /// where the row mixes directions.
    pub(super) fn extent(&self, range: &Range<usize>) -> Option<(Pixels, Pixels)> {
        let mut inside = self
            .0
            .iter()
            .filter(|c| c.range.start < range.end && c.range.end > range.start);
        let first = inside.next()?;
        Some((first.left, inside.last().unwrap_or(first).right))
    }
}

/// Letters of the right-to-left scripts (Hebrew, Arabic, Syriac, Thaana, N'Ko and the historic ones).
fn is_rtl(c: char) -> bool {
    matches!(c,
        '\u{0590}'..='\u{065F}' | '\u{066D}'..='\u{06EF}' | '\u{06FA}'..='\u{08FF}'
        | '\u{FB1D}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFC}'
        | '\u{10800}'..='\u{10FFF}' | '\u{1E800}'..='\u{1EFFF}')
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{FontId, GlyphId, ShapedGlyph, ShapedRun, point, px};

    /// A row drawn from `indices`, left to right, each glyph 10px wide.
    fn row(text: &str, indices: &[usize]) -> Option<VisualOrder> {
        let glyphs = indices.iter().enumerate().map(|(ix, &index)| ShapedGlyph {
            id: GlyphId(0),
            position: point(px(ix as f32 * 10.), px(0.)),
            index,
            is_emoji: false,
        });
        let layout = LineLayout {
            width: px(indices.len() as f32 * 10.),
            runs: vec![ShapedRun {
                font_id: FontId(0),
                glyphs: glyphs.collect(),
            }],
            len: text.len(),
            ..Default::default()
        };
        VisualOrder::new(text, &layout)
    }

    fn carets(row: &VisualOrder, text: &str) -> Vec<f32> {
        text.char_indices()
            .map(|(ix, _)| ix)
            .chain([text.len()])
            .map(|ix| row.x_for_index(ix).into())
            .collect()
    }

    #[test]
    fn left_to_right_text_is_left_to_the_line_layout() {
        assert!(row("abc", &[0, 1, 2]).is_none());
        assert!(row("né", &[0, 1]).is_none());
    }

    #[test]
    fn the_caret_goes_from_right_to_left_through_hebrew() {
        let text = "אב גד";
        let row = row(text, &[7, 5, 4, 2, 0]).unwrap();
        assert_eq!(carets(&row, text), [50., 40., 30., 20., 10., 0.]);
    }

    #[test]
    fn a_single_letter_has_its_end_on_its_left() {
        let row = row("א", &[0]).unwrap();
        assert_eq!(carets(&row, "א"), [10., 0.]);
    }

    #[test]
    fn each_direction_keeps_its_own_order_in_a_mixed_row() {
        let text = "ab אבג";
        let order = row(text, &[0, 1, 2, 7, 5, 3]).unwrap();
        assert_eq!(carets(&order, text), [0., 10., 20., 60., 50., 40., 30.]);

        // Hebrew first: the English word is on its left, and still reads left to right.
        let text = "אב cd";
        let order = row(text, &[5, 6, 4, 2, 0]).unwrap();
        assert_eq!(carets(&order, text), [50., 40., 30., 0., 10., 20.]);
    }

    #[test]
    fn a_mark_after_a_number_follows_the_row() {
        let text = "אב 12!";
        let order = row(text, &[7, 5, 6, 4, 2, 0]).unwrap();
        assert_eq!(order.x_for_index(7), px(10.));
        assert_eq!(order.x_for_index(8), px(0.));

        let text = "ab אב!";
        let order = row(text, &[0, 1, 2, 5, 3, 7]).unwrap();
        assert_eq!(order.x_for_index(8), px(60.));
    }

    #[test]
    fn marks_share_their_letters_caret() {
        // Shin with a dot, then lamed: the dot is drawn as a second glyph of the shin's cluster.
        let row = row("שׁל", &[4, 0, 0]).unwrap();
        assert_eq!(row.x_for_index(0), px(30.));
        assert_eq!(row.x_for_index(4), px(10.));
        assert_eq!(row.x_for_index(6), px(0.));
    }

    #[test]
    fn a_click_lands_on_the_nearest_caret() {
        let text = "ab אבג";
        let row = row(text, &[0, 1, 2, 7, 5, 3]).unwrap();
        for (x, index) in [
            (-5., 0),
            (4., 0),
            (6., 1),
            (34., 9),
            (36., 7),
            (54., 5),
            (56., 3),
            (99., 3),
        ] {
            assert_eq!(row.closest_index_for_x(px(x)), index, "x = {x}");
        }
    }

    #[test]
    fn a_selection_covers_its_letters() {
        let row = row("אבגד", &[6, 4, 2, 0]).unwrap();
        assert_eq!(row.extent(&(0..4)), Some((px(20.), px(40.))));
        assert_eq!(row.extent(&(2..6)), Some((px(10.), px(30.))));
        assert_eq!(row.extent(&(4..4)), None);
    }
}
