//! The visible screen as assistive apps read it: one text run per row.

use crate::vt;
use gpui::A11ySubtreeBuilder;
use gpui::accesskit::{Node, Role};

/// The visible rows, from one `vt::Frame`.
pub(super) struct ScreenText {
    rows: Vec<Row>,
}

#[derive(Default)]
struct Row {
    text: String,
    lengths: Vec<u8>,
}

impl ScreenText {
    pub(super) fn new(frame: &vt::Frame, wraps: &[vt::RowWrap]) -> Self {
        let rows = frame.rows.iter().enumerate()
            .map(|(y, cells)| {
                let caret_col = frame.cursor_cell.filter(|&(_, row)| row as usize == y).map(|(col, _)| col as usize);
                let wrap = wraps.get(y).copied().unwrap_or_default();
                Row::new(cells, caret_col, wrap.wrapped, wrap.wide_pad, !wrap.wrapped && y + 1 < frame.rows.len())
            })
            .collect();
        Self { rows }
    }

    pub(super) fn write(&self, builder: &mut A11ySubtreeBuilder) {
        let ids: Vec<_> = (0..self.rows.len()).map(|y| builder.synthetic_node_id(y)).collect();
        for (y, id) in ids.iter().enumerate() {
            builder.push_child(*id, self.run(y));
        }
    }

    /// Row `y` as a text run.
    fn run(&self, y: usize) -> Node {
        let row = &self.rows[y];
        let mut node = Node::new(Role::TextRun);
        node.set_value(row.text.as_str());
        node.set_character_lengths(row.lengths.as_slice());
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
        for (col, cell) in cells.iter().enumerate().take(end) {
            // The tail half of a wide character.
            if cell.text.is_empty() && col > 0 && cells[col - 1].wide {
                continue;
            }
            let text = if cell.text.is_empty() { " " } else { &cell.text };
            row.text.push_str(text);
            // Lengths are bytes in a u8: a longer grapheme goes as its characters.
            if text.len() > 255 {
                row.lengths.extend(text.chars().map(|c| c.len_utf8() as u8));
            } else {
                row.lengths.push(text.len() as u8);
            }
        }
        if line_break {
            row.text.push('\n');
            row.lengths.push(1);
        }
        row
    }
}

#[cfg(test)]
mod tests {
    use super::ScreenText;

    fn screen(cols: u16, rows: u16, bytes: &[u8]) -> ScreenText {
        let mut vt = crate::vt::Vt::new(cols, rows);
        vt.write(bytes);
        let frame = vt.frame();
        ScreenText::new(&frame, &vt.frame_wraps())
    }

    fn build(vt: &mut crate::vt::Vt) -> ScreenText {
        let frame = vt.frame();
        ScreenText::new(&frame, &vt.frame_wraps())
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
}
