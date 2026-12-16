//! The visible screen as assistive apps read it: one text run per row.

use crate::vt;
use gpui::accesskit::{Node, Rect, Role, TextDirection, TextPosition, TextSelection};
use gpui::{A11ySubtreeBuilder, Pixels, Point, Size};

/// The visible rows, from one `vt::Frame`.
pub(super) struct ScreenText {
    rows: Vec<Row>,
    /// Selection as `(anchor, focus)`, each `(row, character index)`: a
    /// mouse selection on screen, or the cursor cell as a zero-length range.
    selection: Option<((usize, usize), (usize, usize))>,
    /// Device pixels, as GPUI writes accessibility bounds.
    origin: (f64, f64),
    cell: (f64, f64),
}

#[derive(Default)]
struct Row {
    text: String,
    lengths: Vec<u8>,
    /// Each character's column and width in cells; the line break covers the rest of the row.
    columns: Vec<(u16, u8)>,
    cols: usize,
}

impl ScreenText {
    pub(super) fn new(frame: &vt::Frame, wraps: &[vt::RowWrap], origin: Point<Pixels>, cell: Size<Pixels>, scale: f32) -> Self {
        let (mut caret, mut first, mut last) = (None, None, None);
        let rows = frame.rows.iter().enumerate()
            .map(|(y, cells)| {
                let wrap = wraps.get(y).copied().unwrap_or_default();
                let caret_col = frame.cursor_cell.filter(|&(_, row)| row as usize == y).map(|(col, _)| col as usize + usize::from(wrap.pending_wrap));
                let row = Row::new(cells, caret_col, wrap.wrapped, wrap.wide_pad, !wrap.wrapped && y + 1 < frame.rows.len());
                caret = caret.or(caret_col.map(|col| (y, row.index_at(col))));
                if let Some(start) = cells.iter().position(|cell| cell.selection_bg.is_some()) {
                    first.get_or_insert((y, row.index_at(start)));
                    let end = cells.iter().rposition(|cell| cell.selection_bg.is_some()).unwrap();
                    last = Some((y, row.index_after(end)));
                }
                row
            })
            .collect();
        let selection = first.zip(last).filter(|(a, f)| a != f).or(caret.map(|c| (c, c)));
        let device = |v: Pixels| f64::from(f32::from(v)) * f64::from(scale);
        Self { rows, selection, origin: (device(origin.x), device(origin.y)), cell: (device(cell.width), device(cell.height)) }
    }

    pub(super) fn write(&self, builder: &mut A11ySubtreeBuilder) {
        let ids: Vec<_> = (0..self.rows.len()).map(|y| builder.synthetic_node_id(y)).collect();
        for (y, id) in ids.iter().enumerate() {
            builder.push_child(*id, self.run(y));
        }
        let parent = builder.parent_node();
        // Runs inherit it; without one, bounds and hit tests on ranges come back empty.
        parent.set_text_direction(TextDirection::LeftToRight);
        if let Some(((ay, ai), (fy, fi))) = self.selection {
            let anchor = TextPosition { node: ids[ay], character_index: ai };
            let focus = TextPosition { node: ids[fy], character_index: fi };
            parent.set_text_selection(TextSelection { anchor, focus });
        }
    }

    /// Row `y` as a text run.
    fn run(&self, y: usize) -> Node {
        let row = &self.rows[y];
        let mut node = Node::new(Role::TextRun);
        node.set_value(row.text.as_str());
        node.set_character_lengths(row.lengths.as_slice());
        // Each character on its cells.
        let (cell_w, cell_h) = self.cell;
        node.set_character_positions(row.columns.iter().map(|&(col, _)| (f64::from(col) * cell_w) as f32).collect::<Vec<_>>());
        node.set_character_widths(row.columns.iter().map(|&(_, width)| (f64::from(width) * cell_w) as f32).collect::<Vec<_>>());
        let top = self.origin.1 + y as f64 * cell_h;
        node.set_bounds(Rect { x0: self.origin.0, y0: top, x1: self.origin.0 + row.cols as f64 * cell_w, y1: top + cell_h });
        node
    }
}

impl Row {
    /// Blanks after the text are left out, up to the caret's column, unless the
    /// row soft-wrapped onto the next (where they belong to the line).
    fn new(cells: &[vt::Cell], caret_col: Option<usize>, wrapped: bool, wide_pad: bool, line_break: bool) -> Self {
        let width = |cell: &vt::Cell| if cell.wide { 2 } else { 1 };
        let end = if wrapped {
            cells.len() - usize::from(wide_pad)
        } else {
            let text_end = cells.iter().rposition(|cell| !cell.text.trim().is_empty()).map_or(0, |col| col + width(&cells[col]) as usize);
            text_end.max(caret_col.unwrap_or(0))
        };
        let mut row = Row::default();
        row.cols = cells.len();
        for (col, cell) in cells.iter().enumerate().take(end) {
            // The tail half of a wide character.
            if cell.text.is_empty() && col > 0 && cells[col - 1].wide {
                continue;
            }
            let text = if cell.text.is_empty() { " " } else { &cell.text };
            row.text.push_str(text);
            // Lengths are bytes in a u8: a longer grapheme goes as its characters.
            if text.len() > 255 {
                for (i, c) in text.chars().enumerate() {
                    row.lengths.push(c.len_utf8() as u8);
                    row.columns.push((col as u16, if i == 0 { width(cell) } else { 0 }));
                }
            } else {
                row.lengths.push(text.len() as u8);
                row.columns.push((col as u16, width(cell)));
            }
        }
        if line_break {
            row.text.push('\n');
            row.lengths.push(1);
            row.columns.push((end as u16, cells.len().saturating_sub(end).min(255) as u8));
        }
        row
    }

    /// The character covering `col`, or the end of the row's text.
    fn index_at(&self, col: usize) -> usize {
        let text_chars = self.columns.len() - usize::from(self.text.ends_with('\n'));
        let covers = |&(start, width): &(u16, u8)| (start as usize..start as usize + width.max(1) as usize).contains(&col);
        self.columns[..text_chars].iter().position(covers).unwrap_or(text_chars)
    }

    /// Just after the character covering `col`, or the end of the row's text.
    fn index_after(&self, col: usize) -> usize {
        let text_chars = self.columns.len() - usize::from(self.text.ends_with('\n'));
        let covers = |&(start, width): &(u16, u8)| (start as usize..start as usize + width.max(1) as usize).contains(&col);
        self.columns[..text_chars].iter().rposition(covers).map_or(text_chars, |i| i + 1)
    }
}

#[cfg(test)]
mod tests {
    use super::ScreenText;
    use gpui::{point, px, size};

    fn screen(cols: u16, rows: u16, bytes: &[u8]) -> ScreenText {
        screen_at(cols, rows, bytes, 1.)
    }

    fn screen_at(cols: u16, rows: u16, bytes: &[u8], scale: f32) -> ScreenText {
        let mut vt = crate::vt::Vt::new(cols, rows);
        vt.write(bytes);
        let frame = vt.frame();
        ScreenText::new(&frame, &vt.frame_wraps(), point(px(10.), px(20.)), size(px(8.), px(16.)), scale)
    }

    fn build(vt: &mut crate::vt::Vt) -> ScreenText {
        let frame = vt.frame();
        ScreenText::new(&frame, &vt.frame_wraps(), point(px(0.), px(0.)), size(px(8.), px(16.)), 1.)
    }

    fn rows(text: &ScreenText) -> Vec<&str> {
        text.rows.iter().map(|row| row.text.as_str()).collect()
    }

    #[test]
    fn rows_are_lines_without_trailing_blanks() {
        assert_eq!(rows(&screen(10, 3, b"hello\r\nworld")), ["hello\n", "world\n", ""]);
        // Blanks before the cursor stay: they're typed.
        assert_eq!(rows(&screen(10, 2, b"$ ")), ["$ \n", ""]);
        // Concealed text (SGR 8) is blank, as it's drawn.
        assert_eq!(rows(&screen(10, 1, b"a\x1b[8mpin\x1b[0mb")), ["a   b"]);
    }

    #[test]
    fn soft_wrapped_rows_join_without_a_newline() {
        assert_eq!(rows(&screen(10, 4, b"hello world again\r\nnext")), ["hello worl", "d again\n", "next\n", ""]);
        // Blanks at the end of a wrapped row stay so the text joins as typed.
        assert_eq!(rows(&screen(10, 2, b"ab        cd")), ["ab        ", "cd"]);
        // A row that wraps on a later frame picks up the flag too.
        let mut vt = crate::vt::Vt::new(10, 2);
        vt.write(b"hello worl");
        let _ = (vt.frame(), vt.frame_wraps());
        vt.write(b"d");
        assert_eq!(rows(&build(&mut vt)), ["hello worl", "d"]);
        // A wide character that didn't fit at the right edge mustn't add a space,
        // while a typed space before it stays.
        assert_eq!(rows(&screen(10, 2, "123456789中".as_bytes())), ["123456789", "中"]);
        assert_eq!(rows(&screen(10, 2, "123456789 中".as_bytes())), ["123456789 ", "中"]);
        // A concealed cell at the right edge reads as the blank it is: only a
        // real spacer is left out.
        assert_eq!(rows(&screen(10, 2, "123456789\x1b[8mX\x1b[0m中".as_bytes())), ["123456789 ", "中"]);
        // So does an image placeholder, and a blank inserted over the last character.
        assert_eq!(rows(&screen(10, 2, "123456789\u{10eeee}中".as_bytes())), ["123456789 ", "中"]);
        assert_eq!(rows(&screen(10, 2, "123456789X中\x1b[1;10H\x1b[41m\x1b[@".as_bytes())), ["123456789 ", "中"]);
    }

    #[test]
    fn rows_stay_right_across_frames_after_a_wide_character_wraps() {
        let mut vt = crate::vt::Vt::new(10, 4);
        vt.write("123456789中".as_bytes());
        assert_eq!(rows(&build(&mut vt)), ["123456789", "中\n", "\n", ""]);
        // The rows below are read again after the wrapped row's last cell was checked.
        vt.write(b"\r\nmore");
        let text = build(&mut vt);
        assert_eq!(rows(&text), ["123456789", "中\n", "more\n", ""]);
        assert_eq!(text.rows[1].columns, [(0, 2), (2, 8)]);
        vt.write("\r\nabcdefghi中".as_bytes());
        let text = build(&mut vt);
        assert_eq!(rows(&text), ["中\n", "more\n", "abcdefghi", "中"]);
    }

    #[test]
    fn wide_and_combining_cells_are_one_character_each() {
        let row = &screen(12, 1, "A 中e\u{301}😀".as_bytes()).rows[0];
        assert_eq!(row.text, "A 中e\u{301}😀");
        assert_eq!(row.lengths, [1, 1, 3, 3, 4]);
        assert_eq!(screen(4, 1, "👩\u{200d}💻".as_bytes()).rows[0].lengths, [11]);
        // Lengths are bytes in a u8: a longer grapheme goes as its characters.
        let row = &screen(4, 1, format!("🏴{}", "\u{e0067}".repeat(100)).as_bytes()).rows[0];
        assert!(row.text.len() > 255);
        assert_eq!(row.lengths.iter().map(|&len| len as usize).sum::<usize>(), row.text.len());
    }

    #[test]
    fn the_caret_is_the_cursor_cell() {
        // Blanks before the cursor stay, so the caret sits after them.
        assert_eq!(screen(10, 2, b"$ ").selection, Some(((0, 2), (0, 2))));
        assert_eq!(screen(10, 2, b"ab\x1b[2;3H").selection, Some(((1, 2), (1, 2))));
        // A hidden cursor is still the caret.
        assert_eq!(screen(10, 2, b"ab\x1b[?25l").selection, Some(((0, 2), (0, 2))));
        // On a full row the cursor waits on the last cell for the next
        // character; the caret is after the row's text.
        assert_eq!(screen(10, 2, b"0123456789").selection, Some(((0, 10), (0, 10))));
        assert_eq!(screen(10, 2, "12345678中".as_bytes()).selection, Some(((0, 9), (0, 9))));
        assert_eq!(screen(10, 1, b"0123456789").selection, Some(((0, 10), (0, 10))));
        // A frame held for a synchronized update keeps its own caret, whatever
        // the terminal has drawn since.
        let held = screen(10, 2, b"abc\x1b[?2026h\x1b[2;1H0123456789");
        assert_eq!(rows(&held), ["abc\n", ""]);
        assert_eq!(held.selection, Some(((0, 3), (0, 3))));
        let mut vt = crate::vt::Vt::new(10, 2);
        let mut frame = vt.frame();
        frame.cursor_cell = None;
        assert_eq!(ScreenText::new(&frame, &vt.frame_wraps(), point(px(0.), px(0.)), size(px(8.), px(16.)), 1.).selection, None);
        // Wide characters take two columns; the cursor on 中's right half is on 中.
        let text = screen(12, 1, "A 中e\u{301}😀\x1b[1;4H".as_bytes());
        assert_eq!(text.rows[0].columns, [(0, 1), (1, 1), (2, 2), (4, 1), (5, 2)]);
        assert_eq!(text.selection, Some(((0, 2), (0, 2))));
    }

    #[test]
    fn a_selection_on_screen_sets_the_text_selection() {
        use crate::vt::{CellPosition, Vt};
        let mut vt = Vt::new(20, 3);
        vt.write(b"hello world\r\nnext line");
        // With no selection, the caret stays zero-length.
        assert_eq!(build(&mut vt).selection, Some(((1, 9), (1, 9))));
        // Single-row selection spans anchor to just after the last selected character.
        vt.select_at(Some(CellPosition { row: 0, col: 6 }), Some(CellPosition { row: 0, col: 10 }), "cell").unwrap();
        assert_eq!(build(&mut vt).selection, Some(((0, 6), (0, 11))));
        // Multi-row selection spans across rows.
        vt.select_at(Some(CellPosition { row: 0, col: 6 }), Some(CellPosition { row: 1, col: 3 }), "cell").unwrap();
        assert_eq!(build(&mut vt).selection, Some(((0, 6), (1, 4))));
        // A selection over trailing blanks only keeps the caret rather than a zero-length range elsewhere.
        vt.select_at(Some(CellPosition { row: 0, col: 14 }), Some(CellPosition { row: 0, col: 17 }), "cell").unwrap();
        assert_eq!(build(&mut vt).selection, Some(((1, 9), (1, 9))));
        // Clearing the selection restores the zero-length caret.
        vt.clear_selection();
        assert_eq!(build(&mut vt).selection, Some(((1, 9), (1, 9))));
        // A selection extending into scrollback clamps to the visible screen.
        let mut scrolled = Vt::new(20, 2);
        scrolled.write(b"one\r\ntwo\r\nthree");
        scrolled.select_all();
        assert_eq!(build(&mut scrolled).selection, Some(((0, 0), (1, 5))));
        // Selecting a wide character spans that single character.
        let mut wide = Vt::new(10, 1);
        wide.write("A 中b".as_bytes());
        wide.select_at(Some(CellPosition { row: 0, col: 2 }), Some(CellPosition { row: 0, col: 3 }), "cell").unwrap();
        assert_eq!(build(&mut wide).selection, Some(((0, 2), (0, 3))));
    }

    #[test]
    fn the_alternate_buffer_is_read_while_active() {
        let mut vt = crate::vt::Vt::new(20, 3);
        vt.write(b"main screen\r\n$ ");
        vt.write(b"\x1b[?1049h\x1b[Hvim text\r\nline 2");
        let text = build(&mut vt);
        assert_eq!(rows(&text), ["vim text\n", "line 2\n", ""]);
        assert_eq!(text.selection, Some(((1, 6), (1, 6))));
        vt.write(b"\x1b[?1049l");
        let back = build(&mut vt);
        assert_eq!(rows(&back), ["main screen\n", "$ \n", ""]);
        assert_eq!(back.selection, Some(((1, 2), (1, 2))));
    }

    #[test]
    fn runs_sit_on_the_painted_cells_in_device_pixels() {
        let run = screen_at(10, 2, "ab\r\n中c".as_bytes(), 2.).run(1);
        let bounds = run.bounds().unwrap();
        assert_eq!((bounds.x0, bounds.y0, bounds.x1, bounds.y1), (20., 72., 180., 104.));
        assert_eq!(run.character_positions(), Some(&[0., 32.][..]));
        assert_eq!(run.character_widths(), Some(&[32., 16.][..]));
        // A point past a row's text is that row's end, not the next row's start.
        assert_eq!(screen_at(10, 2, b"ab\r\n", 2.).run(0).character_widths(), Some(&[16., 16., 128.][..]));
    }
}
