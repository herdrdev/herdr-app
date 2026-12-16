//! Native composition text and its placement on the terminal grid.

use super::{CellMetrics, cell_font, cell_metrics, hsla, paint_cell_text};
use gpui::*;
use smallvec::SmallVec;

pub(super) struct MarkedText {
    // Native input methods address the original composition in UTF-16.
    units: Vec<u16>,
    lines: SmallVec<[Line; 1]>,
}

struct Line {
    text: SharedString,
    start: usize,
}

impl MarkedText {
    pub(super) fn new(mut text: &str) -> Self {
        let mut marked = Self {
            units: Vec::new(),
            lines: SmallVec::new(),
        };
        loop {
            let end = text.find(['\r', '\n']).unwrap_or(text.len());
            let (line, rest) = text.split_at(end);
            marked.lines.push(Line {
                text: SharedString::new(line),
                start: marked.units.len(),
            });
            marked.units.extend(line.encode_utf16());
            if rest.is_empty() {
                return marked;
            }
            // CRLF advances one row but occupies two units in the source text.
            let separator = if rest.starts_with("\r\n") { 2 } else { 1 };
            marked
                .units
                .extend(rest.bytes().take(separator).map(u16::from));
            text = &rest[separator..];
        }
    }

    pub(super) fn units(&self) -> &[u16] {
        &self.units
    }
}

/// Geometry of the last painted grid, including the cursor even when hidden.
#[derive(Clone, Copy)]
pub(super) struct Viewport {
    pub(super) cursor: Bounds<Pixels>,
    pub(super) origin: Point<Pixels>,
    pub(super) cols: usize,
    pub(super) rows: usize,
}

impl Viewport {
    fn preview(self, text: &MarkedText) -> Preview<'_> {
        let lines = text.lines.as_slice();
        let height = self.cursor.size.height;
        // Shift the overlay up before clipping its earliest rows. The terminal
        // itself does not scroll.
        let top = self
            .cursor
            .origin
            .y
            .min(self.origin.y + height * self.rows.saturating_sub(lines.len()) as f32);
        Preview {
            viewport: self,
            lines,
            top,
            first_visible: lines.len().saturating_sub(self.rows),
        }
    }

    pub(super) fn candidate_bounds(
        self,
        text: Option<&MarkedText>,
        offset: usize,
        window: &Window,
    ) -> Bounds<Pixels> {
        if let Some(text) = text.filter(|text| text.lines.len() > 1) {
            return self
                .preview(text)
                .candidate_bounds(offset.min(text.units.len()), window);
        }
        // Leave candidate placement for single-line composition unchanged.
        let cell = self.cursor.size;
        Bounds::new(
            self.cursor.origin + point(cell.width * offset as f32, px(0.0)),
            cell,
        )
    }

    pub(super) fn paint(
        self,
        text: &MarkedText,
        metrics: CellMetrics,
        background: Hsla,
        snap: impl Fn(Bounds<Pixels>) -> Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let preview = self.preview(text);
        let fg = hsla(crate::vt::theme().fg);
        let font_size = px(crate::settings::font_size());
        let height = self.cursor.size.height;
        for (row, line) in preview.lines.iter().enumerate().skip(preview.first_visible) {
            if line.text.is_empty() {
                continue;
            }
            let at = preview.position(row);
            let run = text_run(&line.text, fg);
            let line = window
                .text_system()
                .shape_line(line.text.clone(), font_size, &[run], None);
            window.paint_quad(fill(
                snap(Bounds::new(at, size(line.width, height))),
                background,
            ));
            paint_cell_text(&line, at, metrics, window, cx);
            let underline = Bounds::new(
                at + point(px(0.0), metrics.underline),
                size(line.width, metrics.underline_thickness),
            );
            window.paint_quad(fill(snap(underline), fg));
        }
    }
}

struct Preview<'a> {
    viewport: Viewport,
    lines: &'a [Line],
    top: Pixels,
    first_visible: usize,
}

impl Preview<'_> {
    fn position(&self, row: usize) -> Point<Pixels> {
        let Viewport { cursor, origin, .. } = self.viewport;
        let x = if row == 0 { cursor.origin.x } else { origin.x };
        point(
            x,
            self.top + cursor.size.height * row.saturating_sub(self.first_visible) as f32,
        )
    }

    fn candidate_bounds(&self, offset: usize, window: &Window) -> Bounds<Pixels> {
        let row = self.lines.partition_point(|line| line.start <= offset) - 1;
        let Viewport {
            cursor,
            origin,
            cols,
            ..
        } = self.viewport;
        let mut at = self.position(row);
        if row < self.first_visible {
            at.x = origin.x;
        } else {
            let line = &self.lines[row];
            let mut remaining = offset - line.start;
            let mut byte = 0;
            for ch in line.text.chars() {
                if remaining < ch.len_utf16() {
                    break;
                }
                remaining -= ch.len_utf16();
                byte += ch.len_utf8();
            }
            if byte != 0 {
                let run = text_run(&line.text, Hsla::default());
                let layout = window.text_system().layout_line(
                    &line.text,
                    px(crate::settings::font_size()),
                    &[run],
                    None,
                );
                at.x += layout.x_for_index(byte) + cell_metrics(window).glyph_x;
            }
            let right = origin.x + cursor.size.width * cols.saturating_sub(1) as f32;
            at.x = at.x.min(right);
        }
        Bounds::new(at, cursor.size)
    }
}

fn text_run(text: &str, color: Hsla) -> TextRun {
    TextRun {
        len: text.len(),
        font: cell_font(false, false),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    }
}
