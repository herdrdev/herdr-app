//! Herdr's view of a core terminal: libghostty-vt fed with the relayed bytes,
//! read back as frames to draw, and asked to encode keys and mouse input.

use ghostty_sys::*;
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CellPosition {
    pub row: u32,
    pub col: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub struct SelectionPositions {
    pub start: CellPosition,
    pub end: CellPosition,
}

const MAX_TERMINAL_ROWS: u64 = 128;

pub struct TextRows {
    pub total: u64,
    pub rows: Vec<TextRow>,
}

pub struct TextRow {
    pub cells: Vec<TextCell>,
    pub wrapped: bool,
}

pub struct TextCell {
    pub text: String,
    pub wide: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl From<GhosttyColorRgb> for Rgb {
    fn from(c: GhosttyColorRgb) -> Self {
        Rgb(c.r, c.g, c.b)
    }
}

impl Rgb {
    /// WCAG relative luminance.
    fn luminance(self) -> f32 {
        let ch = |v: u8| {
            let v = v as f32 / 255.0;
            if v <= 0.03928 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * ch(self.0) + 0.7152 * ch(self.1) + 0.0722 * ch(self.2)
    }
}

fn contrast(a: Rgb, b: Rgb) -> f32 {
    let (x, y) = (a.luminance(), b.luminance());
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// Ghostty's graphics ranges retain intentional low contrast, as do our sprites.
fn preserves_graphics_color(text: &str) -> bool {
    crate::sprites::is_sprite(text)
        || text.chars().next().is_some_and(|c| {
            matches!(c as u32,
            0x2500..=0x259f | 0xe0b0..=0xe0d7 | 0x1fb00..=0x1fbff | 0x1cc00..=0x1cebf)
        })
}

/// `fg`, or near-white / near-black when it would vanish into `bg`.
fn readable(fg: Rgb, bg: Rgb, minimum: f32) -> Rgb {
    if minimum <= 1.0 || contrast(fg, bg) >= minimum {
        return fg;
    }
    let (light, dark) = (Rgb(0xf2, 0xf2, 0xf4), Rgb(0x1b, 0x1b, 0x1e));
    if contrast(light, bg) >= contrast(dark, bg) {
        light
    } else {
        dark
    }
}

#[derive(Clone, PartialEq)]
pub struct Theme {
    pub fg: Rgb,
    pub bg: Rgb,
    pub cursor: Rgb,
    pub selection_bg: Rgb,
    pub palette16: [Rgb; 16],
    pub minimum_contrast: f32,
}

/// The terminal colors from settings.json's theme.
pub fn theme() -> Theme {
    use crate::settings::rgb;
    let t = crate::settings::theme();
    let get = |k: &str| rgb(t.get(k).map(String::as_str).unwrap_or("#ff00ff"));
    let mut palette16 = [Rgb::default(); 16];
    for (i, c) in palette16.iter_mut().enumerate() {
        *c = get(&format!("ansi{i}"));
    }
    Theme {
        fg: get("terminal_foreground"),
        bg: get("background"),
        cursor: get("cursor"),
        selection_bg: get("selection"),
        palette16,
        minimum_contrast: crate::settings::get().minimum_contrast,
    }
}

#[derive(Clone, Default, PartialEq)]
pub struct Cell {
    /// Empty for blank cells and for the tail half of a wide character.
    pub text: String,
    pub fg: Rgb,
    pub bg: Option<Rgb>,
    pub selection_bg: Option<Rgb>,
    pub bold: bool,
    pub italic: bool,
    pub faint: bool,
    pub underline: Option<Underline>,
    /// The underline's own color (SGR 58); `None` draws it in the text's color.
    pub underline_color: Option<Rgb>,
    pub strike: bool,
    pub wide: bool,
}

impl Cell {
    pub fn painted_bg(&self) -> Option<Rgb> {
        self.selection_bg.or(self.bg)
    }
}

/// How a cell is underlined (SGR 4, 4:1 to 4:5, 21).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Underline {
    Single,
    Double,
    Curly,
    Dotted,
    Dashed,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CursorShape {
    Block,
    Bar,
    Underline,
    Hollow,
}

#[derive(Clone, Copy)]
pub struct Cursor {
    pub x: u16,
    pub y: u16,
    pub shape: CursorShape,
    pub color: Rgb,
}

pub struct Frame {
    /// A row that didn't change since the last frame is the same `Rc`.
    pub rows: Vec<Rc<Vec<Cell>>>,
    /// Every row changed (output scrolled, a resize, new colors): none is kept.
    pub all: bool,
    pub cursor: Option<Cursor>,
    /// The cursor's cell even when the program hides it (agents draw their
    /// own): where input methods put their candidate window.
    pub cursor_cell: Option<(u16, u16)>,
    pub bg: Rgb,
    pub alt_screen: bool,
    /// Search highlights on the current viewport, already converted from
    /// Ghostty's short-lived grid references into cell coordinates.
    pub search_spans: Vec<SearchSpan>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SearchSpan {
    pub row: u16,
    pub start: u16,
    pub end: u16,
    pub selected: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SearchProgress {
    pub total: usize,
    /// Zero-based index in Ghostty's newest-to-oldest ordering.
    pub selected: Option<usize>,
    pub complete: bool,
}

impl Default for SearchProgress {
    fn default() -> Self {
        Self {
            total: 0,
            selected: None,
            complete: true,
        }
    }
}

/// Holds what the terminal's callbacks write into; boxed so its address is stable.
struct Shared {
    state: GhosttyRenderState,
    captured_alt: bool,
    size: GhosttySizeReportSize,
    held_since: Option<Instant>,
    title_changed: bool,
    /// Replies the terminal writes back to the program (e.g. kitty graphics acks).
    replies: Vec<u8>,
    clipboard_write: bool,
    clipboard: [Option<String>; 2],
}

impl Shared {
    fn capture(&mut self, term: GhosttyTerminal) {
        if unsafe { ghostty_render_state_update(self.state, term) } == GHOSTTY_SUCCESS {
            self.captured_alt = active_screen_is_alt(term);
        }
    }
}

/// One kitty graphics image on screen, in cells of the viewport.
#[derive(Clone, Debug, PartialEq)]
pub struct Placement {
    pub image: u32,
    /// Changes whenever the image's pixels do (cache key).
    pub generation: u64,
    pub col: i32,
    pub row: i32,
    pub width: u32,
    pub height: u32,
    pub source: [u32; 4],
    pub offset: [u32; 2],
    /// Placeholder geometry uses integer cells; the view may use fractional cells.
    pub cell_pixels: Option<[u32; 2]>,
    pub z: i32,
}

impl Placement {
    pub fn pixel_geometry(&self, cell_width: f32, cell_height: f32, scale: f32) -> [f32; 4] {
        // Direct placements use device pixels, while placeholders scale with the cell.
        let [sx, sy] = self.cell_pixels.map_or([1.0 / scale; 2], |[w, h]| {
            [cell_width / w as f32, cell_height / h as f32]
        });
        [
            self.col as f32 * cell_width + self.offset[0] as f32 * sx,
            self.row as f32 * cell_height + self.offset[1] as f32 * sy,
            self.width as f32 * sx,
            self.height as f32 * sy,
        ]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct KittyVirtualPlacementSpec {
    image_id: u32,
    placement_id: u32,
    columns: u32,
    rows: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct KittyVirtualCell {
    x: u16,
    y: u16,
    image_id_low: u32,
    image_id_high: Option<u32>,
    placement_id: u32,
    row: Option<u32>,
    col: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct KittyVirtualRun {
    x: u16,
    y: u16,
    image_id_low: u32,
    image_id_high: Option<u32>,
    placement_id: u32,
    row: u32,
    col: u32,
    width: u32,
}

static KITTY_PLACEHOLDER_DIACRITICS: OnceLock<HashMap<u32, u32>> = OnceLock::new();

fn kitty_virtual_cell(x: u16, y: u16, grid_ref: &GhosttyGridRef) -> Option<KittyVirtualCell> {
    let mut graphemes = vec![0u32; 4];
    let mut len = 0;
    let mut style = GhosttyStyle {
        size: std::mem::size_of::<GhosttyStyle>(),
        ..Default::default()
    };
    unsafe {
        let result =
            ghostty_grid_ref_graphemes(grid_ref, graphemes.as_mut_ptr(), graphemes.len(), &mut len);
        if result == GHOSTTY_OUT_OF_SPACE {
            graphemes.resize(len, 0);
            if ghostty_grid_ref_graphemes(
                grid_ref,
                graphemes.as_mut_ptr(),
                graphemes.len(),
                &mut len,
            ) != GHOSTTY_SUCCESS
            {
                return None;
            }
        } else if result != GHOSTTY_SUCCESS {
            return None;
        }
        if len == 0 || graphemes[0] != 0x10eeee {
            return None;
        }
        if ghostty_grid_ref_style(grid_ref, &mut style) != GHOSTTY_SUCCESS {
            return None;
        }
    }
    graphemes.truncate(len);
    Some(KittyVirtualCell {
        x,
        y,
        image_id_low: kitty_placeholder_color_to_id(style.fg_color),
        image_id_high: graphemes
            .get(3)
            .and_then(|c| kitty_placeholder_diacritic_index(*c))
            .filter(|high| *high <= 255),
        placement_id: kitty_placeholder_color_to_id(style.underline_color),
        row: graphemes
            .get(1)
            .and_then(|c| kitty_placeholder_diacritic_index(*c)),
        col: graphemes
            .get(2)
            .and_then(|c| kitty_placeholder_diacritic_index(*c)),
    })
}

fn kitty_placeholder_color_to_id(color: GhosttyStyleColor) -> u32 {
    unsafe {
        match color.tag {
            GHOSTTY_STYLE_COLOR_PALETTE => u32::from(color.value.palette),
            GHOSTTY_STYLE_COLOR_RGB => {
                let rgb = color.value.rgb;
                (u32::from(rgb.r) << 16) | (u32::from(rgb.g) << 8) | u32::from(rgb.b)
            }
            _ => 0,
        }
    }
}

fn kitty_virtual_placement_geometry(
    run: KittyVirtualRun,
    spec: KittyVirtualPlacementSpec,
    image_width: u32,
    image_height: u32,
    cell_width: u32,
    cell_height: u32,
    generation: u64,
) -> Option<Placement> {
    if image_width == 0 || image_height == 0 {
        return None;
    }
    let cols = if spec.columns == 0 {
        image_width.div_ceil(cell_width)
    } else {
        spec.columns
    };
    let rows = if spec.rows == 0 {
        image_height.div_ceil(cell_height)
    } else {
        spec.rows
    };
    if run.col >= cols || run.row >= rows {
        return None;
    }
    let (grid_width, grid_height) = (
        f64::from(cols) * f64::from(cell_width),
        f64::from(rows) * f64::from(cell_height),
    );
    let scale = (grid_width / f64::from(image_width)).min(grid_height / f64::from(image_height));
    let (image_left, image_top) = (
        (grid_width - f64::from(image_width) * scale) / 2.0,
        (grid_height - f64::from(image_height) * scale) / 2.0,
    );
    let (left, top) = (
        f64::from(run.col) * f64::from(cell_width),
        f64::from(run.row) * f64::from(cell_height),
    );
    let (right, bottom) = (
        f64::from((run.col + run.width).min(cols)) * f64::from(cell_width),
        top + f64::from(cell_height),
    );
    let (x0, y0) = (left.max(image_left), top.max(image_top));
    let (x1, y1) = (
        right.min(image_left + f64::from(image_width) * scale),
        bottom.min(image_top + f64::from(image_height) * scale),
    );
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let sx0 = (((x0 - image_left) / scale).round() as u32).min(image_width - 1);
    let sy0 = (((y0 - image_top) / scale).round() as u32).min(image_height - 1);
    let sx1 = (((x1 - image_left) / scale).round() as u32).clamp(sx0 + 1, image_width);
    let sy1 = (((y1 - image_top) / scale).round() as u32).clamp(sy0 + 1, image_height);
    // Round shared edges, not slice lengths, so neighboring runs meet exactly.
    let width = (x1.round() - x0.round()) as u32;
    let height = (y1.round() - y0.round()) as u32;
    if width == 0 || height == 0 {
        return None;
    }
    Some(Placement {
        image: spec.image_id,
        generation,
        col: i32::from(run.x),
        row: i32::from(run.y),
        width,
        height,
        source: [sx0, sy0, sx1 - sx0, sy1 - sy0],
        offset: [(x0.round() - left) as u32, (y0.round() - top) as u32],
        cell_pixels: Some([cell_width, cell_height]),
        // Ghostty gives placeholder images a fixed layer, ignoring the virtual placement's z.
        z: -1,
    })
}

fn kitty_placeholder_diacritic_index(codepoint: u32) -> Option<u32> {
    let map = KITTY_PLACEHOLDER_DIACRITICS.get_or_init(|| {
        // Reuse Ghostty's vendored table so Herdr decodes the same placeholder
        // row/column diacritics that libghostty accepts.
        let source = include_str!("../vendor/ghostty/src/terminal/kitty/graphics_unicode.zig");
        let mut map = HashMap::new();
        let mut in_table = false;
        for line in source.lines() {
            let line = line.trim();
            if line.starts_with("const diacritics:") {
                in_table = true;
                continue;
            }
            if !in_table {
                continue;
            }
            if line == "};" {
                break;
            }
            let Some(hex) = line
                .strip_prefix("0x")
                .and_then(|value| value.strip_suffix(','))
            else {
                continue;
            };
            if let Ok(value) = u32::from_str_radix(hex, 16) {
                map.insert(value, map.len() as u32);
            }
        }
        map
    });
    map.get(&codepoint).copied()
}

impl KittyVirtualRun {
    fn from_cell(cell: KittyVirtualCell) -> Self {
        Self {
            x: cell.x,
            y: cell.y,
            image_id_low: cell.image_id_low,
            image_id_high: cell.image_id_high,
            placement_id: cell.placement_id,
            row: cell.row.unwrap_or(0),
            col: cell.col.unwrap_or(0),
            width: 1,
        }
    }

    fn append(&mut self, cell: KittyVirtualCell) -> bool {
        if self.image_id_low != cell.image_id_low
            || self.placement_id != cell.placement_id
            || cell.row.is_some_and(|row| row != self.row)
            || cell.col.is_some_and(|col| col != self.col + self.width)
            || cell
                .image_id_high
                .is_some_and(|high| Some(high) != self.image_id_high)
        {
            return false;
        }
        self.width += 1;
        true
    }

    fn image_id(self) -> u32 {
        self.image_id_low | (self.image_id_high.unwrap_or(0) << 24)
    }
}

unsafe extern "C" fn on_write_pty(
    _t: GhosttyTerminal,
    userdata: *mut c_void,
    data: *const u8,
    len: usize,
) {
    let shared = unsafe { &mut *(userdata as *mut Shared) };
    if !data.is_null() && len > 0 {
        shared
            .replies
            .extend_from_slice(unsafe { std::slice::from_raw_parts(data, len) });
    }
}

const MAX_CLIPBOARD_BYTES: usize = 1 << 20;

unsafe extern "C" fn on_clipboard_write(
    _t: GhosttyTerminal,
    userdata: *mut c_void,
    request: *const GhosttyClipboardWrite,
) {
    let shared = unsafe { &mut *(userdata as *mut Shared) };
    let request = unsafe { &*request };
    if !shared.clipboard_write || request.size < std::mem::size_of::<GhosttyClipboardWrite>() {
        return;
    }
    let slot = match request.location {
        GHOSTTY_CLIPBOARD_LOCATION_STANDARD => 0,
        GHOSTTY_CLIPBOARD_LOCATION_PRIMARY if cfg!(target_os = "linux") => 1,
        _ => return,
    };
    let text = if request.contents_len == 0 {
        ""
    } else {
        if request.contents_len != 1 || request.contents.is_null() {
            return;
        }
        let content = unsafe { &*request.contents };
        if content.mime.ptr.is_null() || content.data.len > MAX_CLIPBOARD_BYTES {
            return;
        }
        let mime = unsafe { std::slice::from_raw_parts(content.mime.ptr, content.mime.len) };
        if mime != b"text/plain" {
            return;
        }
        let bytes = if content.data.len == 0 {
            &[][..]
        } else if content.data.ptr.is_null() {
            return;
        } else {
            unsafe { std::slice::from_raw_parts(content.data.ptr, content.data.len) }
        };
        let Ok(text) = std::str::from_utf8(bytes) else {
            return;
        };
        text
    };
    // Keep only the last write per destination, bounding a whole output batch.
    shared.clipboard[slot] = Some(text.to_owned());
    if let Some(reply) = request.reply {
        let result = GhosttyClipboardWriteReply {
            size: std::mem::size_of::<GhosttyClipboardWriteReply>(),
            result: GHOSTTY_CLIPBOARD_WRITE_RESULT_SUCCESS,
            remember: false,
        };
        unsafe { reply(request, &result) };
    }
}

/// PNG decoding for kitty graphics (libghostty-vt leaves it to the embedder).
unsafe extern "C" fn decode_png(
    _ud: *mut c_void,
    alloc: *const GhosttyAllocator,
    data: *const u8,
    len: usize,
    out: *mut GhosttySysImage,
) -> bool {
    let bytes = unsafe { std::slice::from_raw_parts(data, len) };
    let mut decoder = png::Decoder::new(bytes);
    decoder.set_transformations(
        png::Transformations::EXPAND | png::Transformations::STRIP_16 | png::Transformations::ALPHA,
    );
    let Ok(mut reader) = decoder.read_info() else {
        return false;
    };
    let mut buf = vec![0; reader.output_buffer_size()];
    let Ok(info) = reader.next_frame(&mut buf) else {
        return false;
    };
    let (w, h) = (info.width, info.height);
    let rgba: Vec<u8> = match info.color_type {
        png::ColorType::Rgba => buf[..info.buffer_size()].to_vec(),
        png::ColorType::GrayscaleAlpha => buf[..info.buffer_size()]
            .chunks(2)
            .flat_map(|p| [p[0], p[0], p[0], p[1]])
            .collect(),
        png::ColorType::Rgb => buf[..info.buffer_size()]
            .chunks(3)
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect(),
        png::ColorType::Grayscale => buf[..info.buffer_size()]
            .iter()
            .flat_map(|g| [*g, *g, *g, 255])
            .collect(),
        _ => return false,
    };
    let ptr = unsafe { ghostty_alloc(alloc, rgba.len()) };
    if ptr.is_null() {
        return false;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(rgba.as_ptr(), ptr, rgba.len());
        *out = GhosttySysImage {
            width: w,
            height: h,
            data: ptr,
            data_len: rgba.len(),
        };
    }
    true
}

fn install_png_decoder() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| unsafe {
        let f: GhosttySysDecodePngFn = Some(decode_png);
        ghostty_sys_set(
            GHOSTTY_SYS_OPT_DECODE_PNG,
            std::mem::transmute::<GhosttySysDecodePngFn, *const c_void>(f),
        );
    });
}

pub struct Vt {
    term: GhosttyTerminal,
    /// Created lazily when a find bar opens; each terminal owns its own search.
    search: Option<GhosttySearch>,
    search_active: bool,
    search_progress: SearchProgress,
    search_spans: Vec<SearchSpan>,
    shared: Box<Shared>,
    rows_it: GhosttyRenderStateRowIterator,
    cells: GhosttyRenderStateRowCells,
    keys: GhosttyKeyEncoder,
    key_event: GhosttyKeyEvent,
    mouse: GhosttyMouseEncoder,
    mouse_event: GhosttyMouseEvent,
    last_mouse_report: Vec<u8>,
    pub cols: u16,
    pub rows: u16,
    theme: Theme,
    /// The built-in 256-color palette, which the theme's 16 colors override.
    base_palette: [GhosttyColorRgb; 256],
    /// Ghostty's own click/double-click/triple-click/drag selection logic.
    gesture: GhosttySelectionGesture,
    press: GhosttySelectionGestureEvent,
    drag: GhosttySelectionGestureEvent,
    release: GhosttySelectionGestureEvent,
    /// The cursor, the kitty images and the colors as last drawn: changes to
    /// them don't mark the render state dirty.
    drawn: (CursorKey, u64, u64),
    rendered_alt: bool,
    /// The rows read last frame by libghostty's row id, with their selection:
    /// one that isn't dirty is the same row and isn't read again.
    seen: HashMap<[u64; 2], (Rc<Vec<Cell>>, Option<(u16, u16)>)>,
    /// The width and colors they were read with: a change reads every row.
    seen_with: (u16, u64),
    placements_cache: RefCell<Option<Vec<Placement>>>,
    /// Whether the program wants win32 key events (Ghostty doesn't track it).
    pub win32: crate::win32_keys::Win32Input,
}

/// What of the cursor a frame shows: (on screen, x, y, visible, style).
type CursorKey = (bool, u16, u16, bool, i32);

/// Where a link shows: (viewport row, first column, last column) per row.
pub type Spans = Vec<(u16, u16, u16)>;

/// A character of link text and the cell it shows in.
#[derive(Clone)]
struct Spot {
    y: u32,
    x: u16,
    width: u16,
    byte: usize,
    uri: Option<String>,
}

/// A screen row's text, where each character shows, and whether the
/// terminal wrapped it onto the next.
struct Row {
    text: String,
    spots: Vec<Spot>,
    wraps: bool,
}

/// The text of `rows` and where each character shows. Where a row doesn't
/// wrap, it loses its trailing blanks and the next row its leading ones, so
/// a path a program broke across them reads whole.
fn link_text(rows: &[Row]) -> (String, Vec<Spot>) {
    let mut text = String::new();
    let mut spots = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        let blank = |s: &Spot| row.text[s.byte..].starts_with(' ');
        let start = if i > 0 && !rows[i - 1].wraps {
            row.spots
                .iter()
                .position(|s| !blank(s))
                .unwrap_or(row.spots.len())
        } else {
            0
        };
        let end = if i + 1 < rows.len() && !row.wraps {
            row.spots
                .iter()
                .rposition(|s| !blank(s))
                .map_or(0, |e| e + 1)
        } else {
            row.spots.len()
        };
        if start >= end {
            continue;
        }
        let from = row.spots[start].byte;
        let to = row.spots.get(end).map_or(row.text.len(), |s| s.byte);
        let base = text.len();
        text.push_str(&row.text[from..to]);
        spots.extend(row.spots[start..end].iter().map(|s| Spot {
            byte: base + s.byte - from,
            ..s.clone()
        }));
    }
    (text, spots)
}

impl Row {
    /// Whether the row runs on into the next: the terminal wrapped it, or it
    /// reaches the right edge, where a program breaks a line too long to fit.
    fn full(&self, cols: u16) -> bool {
        // Cells a program may leave blank at the edge of its own width.
        const EDGE: u16 = 4;
        self.wraps
            || self
                .spots
                .iter()
                .rev()
                .find(|s| !self.text[s.byte..].starts_with(' '))
                .is_some_and(|s| s.x + s.width + EDGE >= cols)
    }
}

/// The run of text without whitespace at byte `at`; empty on whitespace.
fn word_range(text: &str, at: usize) -> std::ops::Range<usize> {
    if text[at..].starts_with(char::is_whitespace) {
        return at..at;
    }
    let start = text[..at].rfind(char::is_whitespace).map_or(0, |i| {
        i + text[i..].chars().next().map_or(1, char::len_utf8)
    });
    let end = text[at..]
        .find(char::is_whitespace)
        .map_or(text.len(), |i| at + i);
    start..end
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkScan {
    Plain,
    Joined,
    Unresolved,
}

/// A link found in the terminal: what it says, and where it shows.
#[derive(Clone, Debug, PartialEq)]
pub struct LinkHit {
    pub target: String,
    pub spans: Spans,
}

fn hyperlink_uri(r: &GhosttyGridRef) -> Option<String> {
    let mut len = 0usize;
    let mut buf = vec![0u8; 512];
    let mut res =
        unsafe { ghostty_grid_ref_hyperlink_uri(r, buf.as_mut_ptr(), buf.len(), &mut len) };
    if res == GHOSTTY_OUT_OF_SPACE {
        buf.resize(len, 0);
        res = unsafe { ghostty_grid_ref_hyperlink_uri(r, buf.as_mut_ptr(), buf.len(), &mut len) };
    }
    (res == GHOSTTY_SUCCESS && len > 0).then(|| String::from_utf8_lossy(&buf[..len]).into_owned())
}

fn is_wide(r: &GhosttyGridRef) -> bool {
    let mut cell: GhosttyCell = Default::default();
    let mut wide: GhosttyCellWide = GHOSTTY_CELL_WIDE_NARROW;
    let read = unsafe {
        ghostty_grid_ref_cell(r, &mut cell) == GHOSTTY_SUCCESS
            && ghostty_cell_get(
                cell,
                GHOSTTY_CELL_DATA_WIDE,
                &mut wide as *mut _ as *mut c_void,
            ) == GHOSTTY_SUCCESS
    };
    read && wide == GHOSTTY_CELL_WIDE_WIDE
}

#[derive(Clone, Copy)]
pub enum Select {
    Press,
    Drag,
    Release,
}

fn ok(r: GhosttyResult, what: &str) {
    assert!(r == GHOSTTY_SUCCESS, "{what} failed: {r}");
}

fn active_screen_is_alt(term: GhosttyTerminal) -> bool {
    let mut screen: GhosttyTerminalScreen = GHOSTTY_TERMINAL_SCREEN_PRIMARY;
    unsafe {
        ghostty_terminal_get(
            term,
            GHOSTTY_TERMINAL_DATA_ACTIVE_SCREEN,
            &mut screen as *mut _ as *mut c_void,
        )
    };
    screen == GHOSTTY_TERMINAL_SCREEN_ALTERNATE
}

unsafe extern "C" fn on_render_hold(term: GhosttyTerminal, userdata: *mut c_void, held: bool) {
    let shared = unsafe { &mut *(userdata as *mut Shared) };
    if held {
        // Capture the finished frame the program wants on screen before it redraws.
        shared.capture(term);
        shared.held_since = Some(Instant::now());
    } else {
        shared.held_since = None;
    }
}

unsafe extern "C" fn on_size(
    _t: GhosttyTerminal,
    userdata: *mut c_void,
    out: *mut GhosttySizeReportSize,
) -> bool {
    let shared = unsafe { &*(userdata as *const Shared) };
    if shared.size.cell_width == 0 || shared.size.cell_height == 0 {
        return false;
    }
    unsafe { *out = shared.size };
    true
}

unsafe extern "C" fn on_title(_t: GhosttyTerminal, userdata: *mut c_void) {
    let shared = unsafe { &mut *(userdata as *mut Shared) };
    shared.title_changed = true;
}

const SYNC_OUTPUT: GhosttyMode = 2026;
/// On from the start, as in Ghostty: VS16 makes ✍️ two cells wide and in color.
const GRAPHEME_CLUSTER: GhosttyMode = 2027;
const BRACKETED_PASTE: GhosttyMode = 2004;
const MAX_HOLD: Duration = Duration::from_millis(1000);
const SCROLLBACK_MAX_LINES: usize = 10_000;
// Bound memory per terminal; wide or heavily styled rows may hit this first.
const SCROLLBACK_MAX_BYTES: usize = 10_000_000;
/// Units per pixel for selection gestures (see `select`).
const SUBPIXEL: f32 = 64.0;

impl Vt {
    pub fn new(cols: u16, rows: u16) -> Vt {
        unsafe {
            let mut term = std::ptr::null_mut();
            ok(
                ghostty_terminal_new(std::ptr::null(), &mut term, cols.max(1), rows.max(1)),
                "terminal_new",
            );
            let cluster = GhosttyTerminalModeConfig {
                mode: GRAPHEME_CLUSTER,
                value: true,
            };
            ghostty_terminal_set(
                term,
                GHOSTTY_TERMINAL_OPT_MODE_DEFAULT,
                &cluster as *const _ as *const c_void,
            );
            let mut state = std::ptr::null_mut();
            ok(
                ghostty_render_state_new(std::ptr::null(), &mut state),
                "render_state_new",
            );
            let mut rows_it = std::ptr::null_mut();
            ok(
                ghostty_render_state_row_iterator_new(std::ptr::null(), &mut rows_it),
                "row_iterator_new",
            );
            let mut cells = std::ptr::null_mut();
            ok(
                ghostty_render_state_row_cells_new(std::ptr::null(), &mut cells),
                "row_cells_new",
            );
            let mut keys = std::ptr::null_mut();
            ok(
                ghostty_key_encoder_new(std::ptr::null(), &mut keys),
                "key_encoder_new",
            );
            let mut key_event = std::ptr::null_mut();
            ok(
                ghostty_key_event_new(std::ptr::null(), &mut key_event),
                "key_event_new",
            );
            let mut mouse = std::ptr::null_mut();
            ok(
                ghostty_mouse_encoder_new(std::ptr::null(), &mut mouse),
                "mouse_encoder_new",
            );
            let mut mouse_event = std::ptr::null_mut();
            ok(
                ghostty_mouse_event_new(std::ptr::null(), &mut mouse_event),
                "mouse_event_new",
            );

            install_png_decoder();
            let mut shared = Box::new(Shared {
                state,
                captured_alt: false,
                size: GhosttySizeReportSize {
                    rows: rows.max(1),
                    columns: cols.max(1),
                    cell_width: 0,
                    cell_height: 0,
                },
                held_since: None,
                title_changed: false,
                replies: Vec::new(),
                clipboard_write: true,
                clipboard: [None, None],
            });
            let ud = &mut *shared as *mut Shared as *const c_void;
            ghostty_terminal_set(term, GHOSTTY_TERMINAL_OPT_USERDATA, ud);
            let hold: GhosttyTerminalRenderHoldFn = Some(on_render_hold);
            ghostty_terminal_set(
                term,
                GHOSTTY_TERMINAL_OPT_RENDER_HOLD,
                std::mem::transmute(hold),
            );
            let title: GhosttyTerminalTitleChangedFn = Some(on_title);
            ghostty_terminal_set(
                term,
                GHOSTTY_TERMINAL_OPT_TITLE_CHANGED,
                std::mem::transmute(title),
            );
            let size: GhosttyTerminalSizeFn = Some(on_size);
            ghostty_terminal_set(term, GHOSTTY_TERMINAL_OPT_SIZE, std::mem::transmute(size));
            let write: GhosttyTerminalWritePtyFn = Some(on_write_pty);
            ghostty_terminal_set(
                term,
                GHOSTTY_TERMINAL_OPT_WRITE_PTY,
                std::mem::transmute(write),
            );
            let clipboard: GhosttyTerminalClipboardWriteFn = Some(on_clipboard_write);
            ghostty_terminal_set(
                term,
                GHOSTTY_TERMINAL_OPT_CLIPBOARD_WRITE,
                std::mem::transmute::<GhosttyTerminalClipboardWriteFn, *const c_void>(clipboard),
            );
            let max_clipboard: usize = MAX_CLIPBOARD_BYTES;
            ghostty_terminal_set(
                term,
                GHOSTTY_TERMINAL_OPT_CLIPBOARD_WRITE_MAX_BYTES,
                &max_clipboard as *const _ as *const c_void,
            );
            // No read callback: programs can never read the local clipboard.
            let images: u64 = 128 << 20;
            ghostty_terminal_set(
                term,
                GHOSTTY_TERMINAL_OPT_KITTY_IMAGE_STORAGE_LIMIT,
                &images as *const _ as *const c_void,
            );

            shared.capture(term);
            let mut colors = GhosttyRenderStateColors {
                size: std::mem::size_of::<GhosttyRenderStateColors>(),
                ..Default::default()
            };
            ghostty_render_state_get(
                state,
                GHOSTTY_RENDER_STATE_DATA_COLORS,
                &mut colors as *mut _ as *mut c_void,
            );

            ok(
                ghostty_terminal_set(
                    term,
                    GHOSTTY_TERMINAL_OPT_SCROLLBACK_MAX_BYTES,
                    &SCROLLBACK_MAX_BYTES as *const _ as *const c_void,
                ),
                "scrollback_max_bytes",
            );
            ok(
                ghostty_terminal_set(
                    term,
                    GHOSTTY_TERMINAL_OPT_SCROLLBACK_MAX_LINES,
                    &SCROLLBACK_MAX_LINES as *const _ as *const c_void,
                ),
                "scrollback_max_lines",
            );

            let mut gesture = std::ptr::null_mut();
            ok(
                ghostty_selection_gesture_new(std::ptr::null(), &mut gesture),
                "selection_gesture_new",
            );
            let ev = |t| {
                let mut e = std::ptr::null_mut();
                ok(
                    ghostty_selection_gesture_event_new(std::ptr::null(), &mut e, t),
                    "gesture_event_new",
                );
                e
            };
            let (press, drag, release) = (
                ev(GHOSTTY_SELECTION_GESTURE_EVENT_TYPE_PRESS),
                ev(GHOSTTY_SELECTION_GESTURE_EVENT_TYPE_DRAG),
                ev(GHOSTTY_SELECTION_GESTURE_EVENT_TYPE_RELEASE),
            );
            let mut vt = Vt {
                term,
                search: None,
                search_active: false,
                search_progress: SearchProgress::default(),
                search_spans: Vec::new(),
                shared,
                rows_it,
                cells,
                keys,
                key_event,
                mouse,
                last_mouse_report: Vec::new(),
                mouse_event,
                cols,
                rows,
                theme: theme(),
                base_palette: colors.palette,
                gesture,
                press,
                drag,
                release,
                drawn: Default::default(),
                rendered_alt: false,
                seen: HashMap::new(),
                seen_with: (0, 0),
                placements_cache: RefCell::new(None),
                win32: Default::default(),
            };
            vt.apply_theme();
            vt
        }
    }

    /// Switches colors live (settings.json changed).
    pub fn set_theme(&mut self, theme: Theme) {
        if self.theme != theme {
            self.theme = theme;
            self.apply_theme();
            // Rows carry the theme's own colors too (the selection's).
            self.seen.clear();
        }
    }

    fn apply_theme(&mut self) {
        let c = |rgb: Rgb| GhosttyColorRgb {
            r: rgb.0,
            g: rgb.1,
            b: rgb.2,
        };
        let t = &self.theme;
        let (fg, bg, cur) = (c(t.fg), c(t.bg), c(t.cursor));
        let mut palette = self.base_palette;
        for (i, rgb) in t.palette16.iter().enumerate() {
            palette[i] = c(*rgb);
        }
        unsafe {
            ghostty_terminal_set(
                self.term,
                GHOSTTY_TERMINAL_OPT_COLOR_FOREGROUND,
                &fg as *const _ as *const c_void,
            );
            ghostty_terminal_set(
                self.term,
                GHOSTTY_TERMINAL_OPT_COLOR_BACKGROUND,
                &bg as *const _ as *const c_void,
            );
            ghostty_terminal_set(
                self.term,
                GHOSTTY_TERMINAL_OPT_COLOR_CURSOR,
                &cur as *const _ as *const c_void,
            );
            ghostty_terminal_set(
                self.term,
                GHOSTTY_TERMINAL_OPT_COLOR_PALETTE,
                &palette as *const _ as *const c_void,
            );
        }
    }

    /// What the terminal wants to say back to the program since the last call.
    pub fn take_replies(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.shared.replies)
    }

    /// Visible kitty graphics placements, bottom layer first.
    pub fn placements(&self) -> Vec<Placement> {
        if let Some(placements) = self.placements_cache.borrow().as_ref() {
            return placements.clone();
        }
        let mut out = Vec::new();
        unsafe {
            let mut g: GhosttyKittyGraphics = std::ptr::null_mut();
            if ghostty_terminal_get(
                self.term,
                GHOSTTY_TERMINAL_DATA_KITTY_GRAPHICS,
                &mut g as *mut _ as *mut c_void,
            ) != GHOSTTY_SUCCESS
                || g.is_null()
            {
                return out;
            }
            let mut it: GhosttyKittyGraphicsPlacementIterator = std::ptr::null_mut();
            if ghostty_kitty_graphics_placement_iterator_new(std::ptr::null(), &mut it)
                != GHOSTTY_SUCCESS
            {
                return out;
            }
            let mut specs = Vec::new();
            if ghostty_kitty_graphics_get(
                g,
                GHOSTTY_KITTY_GRAPHICS_DATA_PLACEMENT_ITERATOR,
                &mut it as *mut _ as *mut c_void,
            ) == GHOSTTY_SUCCESS
            {
                while ghostty_kitty_graphics_placement_next(it) {
                    let (mut id, mut z, mut virt) = (0u32, 0i32, false);
                    ghostty_kitty_graphics_placement_get(
                        it,
                        GHOSTTY_KITTY_GRAPHICS_PLACEMENT_DATA_IMAGE_ID,
                        &mut id as *mut _ as *mut c_void,
                    );
                    ghostty_kitty_graphics_placement_get(
                        it,
                        GHOSTTY_KITTY_GRAPHICS_PLACEMENT_DATA_Z,
                        &mut z as *mut _ as *mut c_void,
                    );
                    ghostty_kitty_graphics_placement_get(
                        it,
                        GHOSTTY_KITTY_GRAPHICS_PLACEMENT_DATA_IS_VIRTUAL,
                        &mut virt as *mut _ as *mut c_void,
                    );
                    let img = ghostty_kitty_graphics_image(g, id);
                    if virt {
                        let (mut placement_id, mut columns, mut rows) = (0u32, 0u32, 0u32);
                        ghostty_kitty_graphics_placement_get(
                            it,
                            GHOSTTY_KITTY_GRAPHICS_PLACEMENT_DATA_PLACEMENT_ID,
                            &mut placement_id as *mut _ as *mut c_void,
                        );
                        ghostty_kitty_graphics_placement_get(
                            it,
                            GHOSTTY_KITTY_GRAPHICS_PLACEMENT_DATA_COLUMNS,
                            &mut columns as *mut _ as *mut c_void,
                        );
                        ghostty_kitty_graphics_placement_get(
                            it,
                            GHOSTTY_KITTY_GRAPHICS_PLACEMENT_DATA_ROWS,
                            &mut rows as *mut _ as *mut c_void,
                        );
                        specs.push(KittyVirtualPlacementSpec {
                            image_id: id,
                            placement_id,
                            columns,
                            rows,
                        });
                        continue;
                    }
                    if img.is_null() {
                        continue;
                    }
                    let mut info = GhosttyKittyGraphicsPlacementRenderInfo {
                        size: std::mem::size_of::<GhosttyKittyGraphicsPlacementRenderInfo>(),
                        ..Default::default()
                    };
                    if ghostty_kitty_graphics_placement_render_info(it, img, self.term, &mut info)
                        != GHOSTTY_SUCCESS
                        || !info.viewport_visible
                    {
                        continue;
                    }
                    let mut generation = 0u64;
                    ghostty_kitty_graphics_image_get(
                        img,
                        GHOSTTY_KITTY_IMAGE_DATA_GENERATION,
                        &mut generation as *mut _ as *mut c_void,
                    );
                    let mut offset = [0u32; 2];
                    ghostty_kitty_graphics_placement_get(
                        it,
                        GHOSTTY_KITTY_GRAPHICS_PLACEMENT_DATA_X_OFFSET,
                        &mut offset[0] as *mut _ as *mut c_void,
                    );
                    ghostty_kitty_graphics_placement_get(
                        it,
                        GHOSTTY_KITTY_GRAPHICS_PLACEMENT_DATA_Y_OFFSET,
                        &mut offset[1] as *mut _ as *mut c_void,
                    );
                    // Ghostty sizes placements using offsets clamped to the first cell.
                    offset[0] = offset[0].min(self.shared.size.cell_width.saturating_sub(1));
                    offset[1] = offset[1].min(self.shared.size.cell_height.saturating_sub(1));
                    out.push(Placement {
                        image: id,
                        generation,
                        col: info.viewport_col,
                        row: info.viewport_row,
                        width: info.pixel_width,
                        height: info.pixel_height,
                        source: [
                            info.source_x,
                            info.source_y,
                            info.source_width,
                            info.source_height,
                        ],
                        offset,
                        cell_pixels: None,
                        z,
                    });
                }
            }
            ghostty_kitty_graphics_placement_iterator_free(it);
            out.extend(self.kitty_virtual_image_placements(g, &specs));
        }
        out.sort_by_key(|p| p.z);
        *self.placements_cache.borrow_mut() = Some(out.clone());
        out
    }

    fn kitty_virtual_image_placements(
        &self,
        graphics: GhosttyKittyGraphics,
        specs: &[KittyVirtualPlacementSpec],
    ) -> Vec<Placement> {
        if specs.is_empty() {
            return Vec::new();
        }
        let (mut width, mut height) = (0u32, 0u32);
        unsafe {
            ghostty_terminal_get(
                self.term,
                GHOSTTY_TERMINAL_DATA_WIDTH_PX,
                &mut width as *mut _ as *mut c_void,
            );
            ghostty_terminal_get(
                self.term,
                GHOSTTY_TERMINAL_DATA_HEIGHT_PX,
                &mut height as *mut _ as *mut c_void,
            );
        }
        let cell_width = (width / u32::from(self.cols.max(1))).max(1);
        let cell_height = (height / u32::from(self.rows.max(1))).max(1);
        let mut runs = Vec::new();
        for y in 0..self.rows {
            let Some(first) = self.grid_ref(GHOSTTY_POINT_TAG_VIEWPORT, 0, u32::from(y)) else {
                continue;
            };
            let mut row = GhosttyRow::default();
            let mut placeholders = false;
            unsafe {
                ghostty_grid_ref_row(&first, &mut row);
                ghostty_row_get(
                    row,
                    GHOSTTY_ROW_DATA_KITTY_VIRTUAL_PLACEHOLDER,
                    &mut placeholders as *mut _ as *mut c_void,
                );
            }
            if !placeholders {
                continue;
            }
            let mut current: Option<KittyVirtualRun> = None;
            for x in 0..self.cols {
                let cell = self
                    .grid_ref(GHOSTTY_POINT_TAG_VIEWPORT, x, u32::from(y))
                    .and_then(|grid_ref| kitty_virtual_cell(x, y, &grid_ref));
                match cell {
                    Some(cell) => {
                        if let Some(run) = current.as_mut() {
                            if run.append(cell) {
                                continue;
                            }
                            runs.push(*run);
                        }
                        current = Some(KittyVirtualRun::from_cell(cell));
                    }
                    None => {
                        if let Some(run) = current.take() {
                            runs.push(run);
                        }
                    }
                }
            }
            if let Some(run) = current {
                runs.push(run);
            }
        }
        let mut placements = Vec::new();
        for run in runs {
            let id = run.image_id();
            let Some(spec) = specs.iter().find(|spec| {
                spec.image_id == id
                    && (run.placement_id == 0 || spec.placement_id == run.placement_id)
            }) else {
                continue;
            };
            let image = unsafe { ghostty_kitty_graphics_image(graphics, id) };
            if image.is_null() {
                continue;
            }
            let (mut image_width, mut image_height, mut generation) = (0u32, 0u32, 0u64);
            unsafe {
                ghostty_kitty_graphics_image_get(
                    image,
                    GHOSTTY_KITTY_IMAGE_DATA_WIDTH,
                    &mut image_width as *mut _ as *mut c_void,
                );
                ghostty_kitty_graphics_image_get(
                    image,
                    GHOSTTY_KITTY_IMAGE_DATA_HEIGHT,
                    &mut image_height as *mut _ as *mut c_void,
                );
                ghostty_kitty_graphics_image_get(
                    image,
                    GHOSTTY_KITTY_IMAGE_DATA_GENERATION,
                    &mut generation as *mut _ as *mut c_void,
                );
            }
            let Some(placement) = kitty_virtual_placement_geometry(
                run,
                *spec,
                image_width,
                image_height,
                cell_width,
                cell_height,
                generation,
            ) else {
                continue;
            };

            // Extend the slice ending right above with the same source columns: one
            // sprite per image, as sprites meeting at a row edge show seams.
            let bottom = |p: &Placement| {
                i64::from(p.row) * i64::from(cell_height)
                    + i64::from(p.offset[1])
                    + i64::from(p.height)
            };
            let top =
                i64::from(placement.row) * i64::from(cell_height) + i64::from(placement.offset[1]);
            let above = placements.iter_mut().find(|p: &&mut Placement| {
                (
                    p.image,
                    p.generation,
                    p.col,
                    p.width,
                    p.offset[0],
                    p.cell_pixels,
                ) == (
                    placement.image,
                    placement.generation,
                    placement.col,
                    placement.width,
                    placement.offset[0],
                    placement.cell_pixels,
                ) && (p.source[0], p.source[2], p.source[1] + p.source[3])
                    == (
                        placement.source[0],
                        placement.source[2],
                        placement.source[1],
                    )
                    && bottom(p) == top
            });
            match above {
                Some(p) => {
                    p.height += placement.height;
                    p.source[3] += placement.source[3];
                }
                None => placements.push(placement),
            }
        }
        placements
    }

    /// An image's pixels as BGRA (what GPUI uploads), cropped to `source`.
    pub fn image_bgra(&self, id: u32, source: [u32; 4]) -> Option<(u32, u32, Vec<u8>)> {
        unsafe {
            let mut g: GhosttyKittyGraphics = std::ptr::null_mut();
            ghostty_terminal_get(
                self.term,
                GHOSTTY_TERMINAL_DATA_KITTY_GRAPHICS,
                &mut g as *mut _ as *mut c_void,
            );
            let img = (!g.is_null())
                .then(|| ghostty_kitty_graphics_image(g, id))
                .filter(|i| !i.is_null())?;
            let (mut w, mut h, mut fmt) = (0u32, 0u32, GHOSTTY_KITTY_IMAGE_FORMAT_RGBA);
            let (mut ptr, mut len): (*const u8, usize) = (std::ptr::null(), 0);
            ghostty_kitty_graphics_image_get(
                img,
                GHOSTTY_KITTY_IMAGE_DATA_WIDTH,
                &mut w as *mut _ as *mut c_void,
            );
            ghostty_kitty_graphics_image_get(
                img,
                GHOSTTY_KITTY_IMAGE_DATA_HEIGHT,
                &mut h as *mut _ as *mut c_void,
            );
            ghostty_kitty_graphics_image_get(
                img,
                GHOSTTY_KITTY_IMAGE_DATA_FORMAT,
                &mut fmt as *mut _ as *mut c_void,
            );
            if ghostty_kitty_graphics_image_get(
                img,
                GHOSTTY_KITTY_IMAGE_DATA_DATA_PTR,
                &mut ptr as *mut _ as *mut c_void,
            ) != GHOSTTY_SUCCESS
                || ptr.is_null()
            {
                return None;
            }
            ghostty_kitty_graphics_image_get(
                img,
                GHOSTTY_KITTY_IMAGE_DATA_DATA_LEN,
                &mut len as *mut _ as *mut c_void,
            );
            let px = std::slice::from_raw_parts(ptr, len);
            let bpp = match fmt {
                GHOSTTY_KITTY_IMAGE_FORMAT_RGB => 3,
                GHOSTTY_KITTY_IMAGE_FORMAT_GRAY_ALPHA => 2,
                GHOSTTY_KITTY_IMAGE_FORMAT_GRAY => 1,
                _ => 4,
            };
            let [sx, sy, sw, sh] = source;
            let (sw, sh) = (sw.min(w.saturating_sub(sx)), sh.min(h.saturating_sub(sy)));
            if sw == 0 || sh == 0 {
                return None;
            }
            let mut out = Vec::with_capacity((sw * sh * 4) as usize);
            for y in sy..sy + sh {
                for x in sx..sx + sw {
                    let i = ((y * w + x) as usize) * bpp;
                    let p = px.get(i..i + bpp)?;
                    let (r, g, b, a) = match bpp {
                        4 => (p[0], p[1], p[2], p[3]),
                        3 => (p[0], p[1], p[2], 255),
                        2 => (p[0], p[0], p[0], p[1]),
                        _ => (p[0], p[0], p[0], 255),
                    };
                    out.extend_from_slice(&[b, g, r, a]);
                }
            }
            Some((sw, sh, out))
        }
    }

    /// Feeds one mouse step of a selection gesture (cell + pixel position in the grid).
    /// Applies the resulting selection; a plain click clears it.
    pub fn select(
        &mut self,
        step: Select,
        col: u16,
        row: u16,
        x: f32,
        y: f32,
        cell_w: f32,
        height: f32,
    ) {
        unsafe {
            let mut r = GhosttyGridRef {
                size: std::mem::size_of::<GhosttyGridRef>(),
                ..Default::default()
            };
            let mut p = GhosttyPoint {
                tag: GHOSTTY_POINT_TAG_VIEWPORT,
                ..Default::default()
            };
            p.value.coordinate = GhosttyPointCoordinate {
                x: col.min(self.cols.saturating_sub(1)),
                y: row.min(self.rows.saturating_sub(1)) as u32,
            };
            if ghostty_terminal_grid_ref(self.term, p, &mut r) != GHOSTTY_SUCCESS {
                return;
            }
            // Ghostty takes the cell width as a whole number: at zoom a cell is
            // 9.75 px, and 9 put "the middle of a cell" in the wrong place, so
            // the highlight jumped between cells while dragging. Positions and
            // geometry go in 1/64 px, where the width stays exact.
            let pos = GhosttySurfacePosition {
                x: (x * SUBPIXEL) as f64,
                y: (y * SUBPIXEL) as f64,
            };
            let e = match step {
                Select::Press => self.press,
                Select::Drag => self.drag,
                Select::Release => self.release,
            };
            ghostty_selection_gesture_event_set(
                e,
                GHOSTTY_SELECTION_GESTURE_EVENT_OPT_REF,
                &r as *const _ as *const c_void,
            );
            ghostty_selection_gesture_event_set(
                e,
                GHOSTTY_SELECTION_GESTURE_EVENT_OPT_POSITION,
                &pos as *const _ as *const c_void,
            );
            match step {
                Select::Press => {
                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_nanos() as u64)
                        .unwrap_or(0);
                    ghostty_selection_gesture_event_set(
                        e,
                        GHOSTTY_SELECTION_GESTURE_EVENT_OPT_TIME_NS,
                        &now as *const _ as *const c_void,
                    );
                    // GPUI doesn't expose the platform's double-click interval.
                    let interval = 500_000_000u64;
                    let distance = f64::from(4.0 * SUBPIXEL);
                    ghostty_selection_gesture_event_set(
                        e,
                        GHOSTTY_SELECTION_GESTURE_EVENT_OPT_REPEAT_INTERVAL_NS,
                        &interval as *const _ as *const c_void,
                    );
                    ghostty_selection_gesture_event_set(
                        e,
                        GHOSTTY_SELECTION_GESTURE_EVENT_OPT_REPEAT_DISTANCE,
                        &distance as *const _ as *const c_void,
                    );
                }
                Select::Drag => {
                    let g = GhosttySelectionGestureGeometry {
                        columns: self.cols as u32,
                        cell_width: (cell_w.max(1.0) * SUBPIXEL).round() as u32,
                        padding_left: 0,
                        screen_height: (height.max(1.0) * SUBPIXEL).round() as u32,
                    };
                    ghostty_selection_gesture_event_set(
                        e,
                        GHOSTTY_SELECTION_GESTURE_EVENT_OPT_GEOMETRY,
                        &g as *const _ as *const c_void,
                    );
                }
                Select::Release => {}
            }
            let mut sel = GhosttySelection {
                size: std::mem::size_of::<GhosttySelection>(),
                ..Default::default()
            };
            match ghostty_selection_gesture_event(self.gesture, self.term, e, &mut sel) {
                GHOSTTY_SUCCESS => {
                    ghostty_terminal_set(
                        self.term,
                        GHOSTTY_TERMINAL_OPT_SELECTION,
                        &sel as *const _ as *const c_void,
                    );
                }
                _ if matches!(step, Select::Press) => {
                    ghostty_terminal_set(
                        self.term,
                        GHOSTTY_TERMINAL_OPT_SELECTION,
                        std::ptr::null(),
                    );
                }
                _ => {}
            }
        }
    }

    fn cursor_position(&self) -> CellPosition {
        let (mut col, mut row) = (0u16, 0u16);
        unsafe {
            ghostty_terminal_get(
                self.term,
                GHOSTTY_TERMINAL_DATA_CURSOR_X,
                &mut col as *mut _ as *mut c_void,
            );
            ghostty_terminal_get(
                self.term,
                GHOSTTY_TERMINAL_DATA_CURSOR_Y,
                &mut row as *mut _ as *mut c_void,
            );
        }
        let reference = self
            .grid_ref(GHOSTTY_POINT_TAG_ACTIVE, col, row as u32)
            .expect("cursor is in the active screen");
        self.cell_position(&reference)
            .expect("cursor is in the screen")
    }

    fn cell_position(&self, reference: &GhosttyGridRef) -> Option<CellPosition> {
        let mut point = GhosttyPointCoordinate::default();
        (unsafe {
            ghostty_terminal_point_from_grid_ref(
                self.term,
                reference,
                GHOSTTY_POINT_TAG_SCREEN,
                &mut point,
            )
        } == GHOSTTY_SUCCESS)
            .then_some(CellPosition {
                row: point.y,
                col: point.x,
            })
    }

    fn selection(&self) -> Option<GhosttySelection> {
        let mut selection = GhosttySelection {
            size: std::mem::size_of::<GhosttySelection>(),
            ..Default::default()
        };
        (unsafe {
            ghostty_terminal_get(
                self.term,
                GHOSTTY_TERMINAL_DATA_SELECTION,
                &mut selection as *mut _ as *mut c_void,
            )
        } == GHOSTTY_SUCCESS)
            .then_some(selection)
    }

    pub fn selection_positions(&self) -> Option<SelectionPositions> {
        let selection = self.selection()?;
        Some(SelectionPositions {
            start: self.cell_position(&selection.start)?,
            end: self.cell_position(&selection.end)?,
        })
    }

    pub fn select_at(
        &mut self,
        at: Option<CellPosition>,
        to: Option<CellPosition>,
        mode: &str,
    ) -> Result<(), String> {
        if !matches!(mode, "cell" | "word" | "line") {
            return Err("terminal.select mode is cell, word or line".into());
        }
        let at = at.unwrap_or_else(|| self.cursor_position());
        let reference = self
            .grid_ref(GHOSTTY_POINT_TAG_SCREEN, at.col, at.row)
            .ok_or("terminal.select at is outside the screen and history")?;
        let mut selection = GhosttySelection {
            size: std::mem::size_of::<GhosttySelection>(),
            start: reference,
            end: reference,
            ..Default::default()
        };
        let result = if let Some(to) = to {
            selection.end = self
                .grid_ref(GHOSTTY_POINT_TAG_SCREEN, to.col, to.row)
                .ok_or("terminal.select to is outside the screen and history")?;
            if mode == "line" {
                let last_col = self.cols.saturating_sub(1);
                (selection.start.x, selection.end.x) = if at.row <= to.row {
                    (0, last_col)
                } else {
                    (last_col, 0)
                };
            }
            GHOSTTY_SUCCESS
        } else {
            match mode {
                "word" => {
                    let options = GhosttyTerminalSelectWordOptions {
                        size: std::mem::size_of::<GhosttyTerminalSelectWordOptions>(),
                        ref_: reference,
                        ..Default::default()
                    };
                    unsafe { ghostty_terminal_select_word(self.term, &options, &mut selection) }
                }
                "line" => {
                    let options = GhosttyTerminalSelectLineOptions {
                        size: std::mem::size_of::<GhosttyTerminalSelectLineOptions>(),
                        ref_: reference,
                        semantic_prompt_boundary: true,
                        ..Default::default()
                    };
                    unsafe { ghostty_terminal_select_line(self.term, &options, &mut selection) }
                }
                _ => GHOSTTY_SUCCESS,
            }
        };
        if result == GHOSTTY_NO_VALUE {
            self.clear_selection();
            return Ok(());
        }
        if result != GHOSTTY_SUCCESS {
            return Err("terminal.select could not select that cell".into());
        }
        unsafe {
            ghostty_terminal_set(
                self.term,
                GHOSTTY_TERMINAL_OPT_SELECTION,
                &selection as *const _ as *const c_void,
            );
        }
        if let Some(to) = to {
            self.follow_selection_row(to.row);
        }
        Ok(())
    }

    pub fn reset_selection_gesture(&mut self) {
        unsafe { ghostty_selection_gesture_reset(self.gesture, self.term) };
    }

    /// Moves the selection's end to a viewport cell, keeping its start (Shift+click).
    /// Returns false when there is no selection to extend.
    pub fn extend_selection(&mut self, col: u16, row: u16) -> bool {
        let Some(mut selection) = self.selection() else {
            return false;
        };
        let mut p = GhosttyPoint {
            tag: GHOSTTY_POINT_TAG_VIEWPORT,
            ..Default::default()
        };
        p.value.coordinate = GhosttyPointCoordinate {
            x: col.min(self.cols.saturating_sub(1)),
            y: row.min(self.rows.saturating_sub(1)) as u32,
        };
        let mut end = GhosttyGridRef {
            size: std::mem::size_of::<GhosttyGridRef>(),
            ..Default::default()
        };
        if unsafe { ghostty_terminal_grid_ref(self.term, p, &mut end) } != GHOSTTY_SUCCESS {
            return false;
        }
        selection.end = end;
        unsafe {
            ghostty_terminal_set(
                self.term,
                GHOSTTY_TERMINAL_OPT_SELECTION,
                &selection as *const _ as *const c_void,
            )
        };
        true
    }

    pub fn adjust_selection(&mut self, direction: &str) -> Result<(), String> {
        let adjustment = match direction {
            "left" => GHOSTTY_SELECTION_ADJUST_LEFT,
            "right" => GHOSTTY_SELECTION_ADJUST_RIGHT,
            "up" => GHOSTTY_SELECTION_ADJUST_UP,
            "down" => GHOSTTY_SELECTION_ADJUST_DOWN,
            "page_up" => GHOSTTY_SELECTION_ADJUST_PAGE_UP,
            "page_down" => GHOSTTY_SELECTION_ADJUST_PAGE_DOWN,
            "home" => GHOSTTY_SELECTION_ADJUST_HOME,
            "end" => GHOSTTY_SELECTION_ADJUST_END,
            "line_start" => GHOSTTY_SELECTION_ADJUST_BEGINNING_OF_LINE,
            "line_end" => GHOSTTY_SELECTION_ADJUST_END_OF_LINE,
            _ => return Err("terminal.adjust_selection direction is left, right, up, down, page_up, page_down, home, end, line_start or line_end".into()),
        };
        let mut selection = self
            .selection()
            .ok_or("terminal.adjust_selection needs a selection")?;
        if unsafe { ghostty_terminal_selection_adjust(self.term, &mut selection, adjustment) }
            != GHOSTTY_SUCCESS
        {
            return Err("terminal.adjust_selection could not move the selection".into());
        }
        // Convert before installing the snapshot: any mutating call invalidates its refs.
        let end = self
            .cell_position(&selection.end)
            .ok_or("selection end is outside the screen")?;
        unsafe {
            ghostty_terminal_set(
                self.term,
                GHOSTTY_TERMINAL_OPT_SELECTION,
                &selection as *const _ as *const c_void,
            );
        }
        self.follow_selection_row(end.row);
        Ok(())
    }

    fn follow_selection_row(&mut self, row: u32) {
        let scrollbar = self.scrollbar();
        let row = u64::from(row);
        if row < scrollbar.offset {
            self.scroll_to_row(row as usize);
        } else if row >= scrollbar.offset.saturating_add(scrollbar.len) {
            self.scroll_to_row(row.saturating_sub(scrollbar.len.saturating_sub(1)) as usize);
        }
    }

    /// Select the active screen and its history without formatting or copying text.
    pub fn select_all(&mut self) {
        let mut selection = GhosttySelection {
            size: std::mem::size_of::<GhosttySelection>(),
            ..Default::default()
        };
        unsafe {
            if ghostty_terminal_select_all(self.term, &mut selection) == GHOSTTY_SUCCESS {
                ghostty_terminal_set(
                    self.term,
                    GHOSTTY_TERMINAL_OPT_SELECTION,
                    &selection as *const _ as *const c_void,
                );
            } else {
                self.clear_selection();
            }
        }
    }

    /// The selected text, if anything is selected.
    pub fn selection_text(&self) -> Option<String> {
        unsafe {
            let opts = GhosttyTerminalSelectionFormatOptions {
                size: std::mem::size_of::<GhosttyTerminalSelectionFormatOptions>(),
                emit: GHOSTTY_FORMATTER_FORMAT_PLAIN,
                unwrap: true,
                trim: true,
                ..Default::default()
            };
            let mut ptr: *mut u8 = std::ptr::null_mut();
            let mut len = 0usize;
            if ghostty_terminal_selection_format_alloc(
                self.term,
                std::ptr::null(),
                opts,
                &mut ptr,
                &mut len,
            ) != GHOSTTY_SUCCESS
            {
                return None;
            }
            if ptr.is_null() {
                return None;
            }
            let text = String::from_utf8_lossy(std::slice::from_raw_parts(ptr, len)).into_owned();
            ghostty_free(std::ptr::null(), ptr, len);
            (!text.is_empty()).then_some(text)
        }
    }

    fn grid_ref(&self, tag: GhosttyPointTag, x: u16, y: u32) -> Option<GhosttyGridRef> {
        let mut r = GhosttyGridRef {
            size: std::mem::size_of::<GhosttyGridRef>(),
            ..Default::default()
        };
        let mut p = GhosttyPoint {
            tag,
            ..Default::default()
        };
        p.value.coordinate = GhosttyPointCoordinate { x, y };
        (unsafe { ghostty_terminal_grid_ref(self.term, p, &mut r) } == GHOSTTY_SUCCESS).then_some(r)
    }

    /// The link at a viewport cell: a link the program marked (OSC 8), or a
    /// URL or path in the text. Follows lines the terminal wrapped, also into
    /// rows scrolled out of view. Then tries the lines around joined, their
    /// indentation dropped: programs like Claude Code break long paths onto
    /// new lines themselves. `find` is told when its text holds lines joined; a
    /// link found there wins when it's longer. A matched unresolved path is
    /// considered only after those normal link and peek decisions.
    pub fn link_at(
        &self,
        col: u16,
        row: u16,
        mut find: impl FnMut(&str, usize, LinkScan) -> Option<std::ops::Range<usize>>,
    ) -> Option<LinkHit> {
        if col >= self.cols || row >= self.rows {
            return None;
        }
        // Screen rows count from the top of the scrollback; the viewport starts at `top`.
        let top = unsafe {
            let r = self.grid_ref(GHOSTTY_POINT_TAG_VIEWPORT, 0, 0)?;
            let mut p = GhosttyPointCoordinate::default();
            if ghostty_terminal_point_from_grid_ref(self.term, &r, GHOSTTY_POINT_TAG_SCREEN, &mut p)
                != GHOSTTY_SUCCESS
            {
                return None;
            }
            p.y
        };
        let hovered = top + row as u32;
        // A URL longer than this many rows isn't one worth finding.
        const REACH: u32 = 32;
        let mut first = hovered;
        while first > 0 && hovered - first < REACH && self.wraps(first - 1) {
            first -= 1;
        }
        let mut last = hovered;
        while last - hovered < REACH
            && self.wraps(last)
            && self
                .grid_ref(GHOSTTY_POINT_TAG_SCREEN, 0, last + 1)
                .is_some()
        {
            last += 1;
        }
        let mut rows: Vec<Row> = (first..=last).map_while(|y| self.link_row(y)).collect();
        let (text, spots) = link_text(&rows);
        let at = spots
            .iter()
            .position(|s| s.y == hovered && s.x <= col && col < s.x + s.width)?;
        let hit = self.link_in(&text, &spots, top, at, &mut find, LinkScan::Plain);
        if spots[at].uri.is_some() {
            return hit;
        }

        // Lines a program broke itself, joined: only across rows that reach
        // the right edge, and only where the hovered word runs into one.
        const BROKEN: u32 = 4;
        let word = word_range(&text, spots[at].byte);
        let mut above = Vec::new();
        if text[..word.start].trim().is_empty() {
            for y in (first.saturating_sub(BROKEN)..first).rev() {
                match self.link_row(y) {
                    Some(row) if row.full(self.cols) => above.push(row),
                    _ => break,
                }
            }
        }
        let mut below = Vec::new();
        if text[word.end..].trim().is_empty() && rows.last().is_some_and(|row| row.full(self.cols))
        {
            for y in last + 1..=last + BROKEN {
                let Some(row) = self.link_row(y) else { break };
                let full = row.full(self.cols);
                below.push(row);
                if !full {
                    break;
                }
            }
        }
        let (group, up_most, down_most) = (rows.len(), above.len(), below.len());
        rows.splice(0..0, above.into_iter().rev());
        rows.extend(below);
        // Fewest rows first; the longest link wins, so a break next to a
        // slash doesn't stop at the folder before it. A join that leaves the
        // hovered word as it was can't find anything new.
        let mut tried = vec![text[word].to_owned()];
        let mut best: Option<(LinkHit, String, Vec<Spot>, usize)> = None;
        // Whether `find` last saw the link we'd return: it may keep what it saw.
        let mut fresh = true;
        for joined in 1..=up_most + down_most {
            for up in joined.saturating_sub(down_most)..=joined.min(up_most) {
                let start = up_most - up;
                let (text, spots) = link_text(&rows[start..start + group + joined]);
                let Some(at) = spots
                    .iter()
                    .position(|s| s.y == hovered && s.x <= col && col < s.x + s.width)
                else {
                    continue;
                };
                let word = &text[word_range(&text, spots[at].byte)];
                if tried.iter().any(|t| t == word) {
                    continue;
                }
                tried.push(word.to_owned());
                let Some(found) = self.link_in(&text, &spots, top, at, &mut find, LinkScan::Joined)
                else {
                    continue;
                };
                let longest = best
                    .as_ref()
                    .map(|b| &b.0)
                    .or(hit.as_ref())
                    .map_or(0, |h| h.target.len());
                fresh = found.target.len() > longest;
                if fresh {
                    best = Some((found, text, spots, at));
                }
            }
        }
        match best {
            Some((found, ..)) if fresh => Some(found),
            Some((_, text, spots, at)) => {
                self.link_in(&text, &spots, top, at, &mut find, LinkScan::Joined)
            }
            None if fresh => hit,
            None => self.link_in(&text, &spots, top, at, &mut find, LinkScan::Plain),
        }
        .or_else(|| self.link_in(&text, &spots, top, at, &mut find, LinkScan::Unresolved))
    }

    /// Whether the terminal wrapped screen row `y` onto the next.
    fn wraps(&self, y: u32) -> bool {
        self.grid_ref(GHOSTTY_POINT_TAG_SCREEN, 0, y)
            .is_some_and(|r| row_wraps(&r))
    }

    pub fn text_rows(&self, from: u64, count: u64) -> TextRows {
        let total = self.scrollbar().total;
        let end = total.min(from.saturating_add(count.min(MAX_TERMINAL_ROWS)));
        let rows = (from..end)
            .map_while(|y| self.text_row(u32::try_from(y).ok()?))
            .collect();
        TextRows { total, rows }
    }

    fn text_row(&self, y: u32) -> Option<TextRow> {
        let mut reference = self.grid_ref(GHOSTTY_POINT_TAG_SCREEN, 0, y)?;
        let wrapped = row_wraps(&reference);
        let mut cells = Vec::with_capacity(self.cols as usize);
        for x in 0..self.cols {
            reference.x = x;
            let mut cell: GhosttyCell = Default::default();
            let mut width = GHOSTTY_CELL_WIDE_NARROW;
            unsafe {
                ghostty_grid_ref_cell(&reference, &mut cell);
                ghostty_cell_get(
                    cell,
                    GHOSTTY_CELL_DATA_WIDE,
                    &mut width as *mut _ as *mut c_void,
                );
            }
            if matches!(
                width,
                GHOSTTY_CELL_WIDE_SPACER_HEAD | GHOSTTY_CELL_WIDE_SPACER_TAIL
            ) {
                continue;
            }
            cells.push(TextCell {
                text: cell_grapheme(&reference),
                wide: width == GHOSTTY_CELL_WIDE_WIDE,
            });
        }
        Some(TextRow { cells, wrapped })
    }

    /// The text of screen row `y` and where each character shows.
    fn link_row(&self, y: u32) -> Option<Row> {
        let mut r = self.grid_ref(GHOSTTY_POINT_TAG_SCREEN, 0, y)?;
        let mut text = String::new();
        let mut spots: Vec<Spot> = Vec::new();
        for x in 0..self.cols {
            r.x = x;
            let (wide, linked) = unsafe {
                let mut cell: GhosttyCell = Default::default();
                ghostty_grid_ref_cell(&r, &mut cell);
                let mut wide: GhosttyCellWide = GHOSTTY_CELL_WIDE_NARROW;
                ghostty_cell_get(
                    cell,
                    GHOSTTY_CELL_DATA_WIDE,
                    &mut wide as *mut _ as *mut c_void,
                );
                let mut linked = false;
                ghostty_cell_get(
                    cell,
                    GHOSTTY_CELL_DATA_HAS_HYPERLINK,
                    &mut linked as *mut _ as *mut c_void,
                );
                (wide, linked)
            };
            if wide == GHOSTTY_CELL_WIDE_SPACER_TAIL || wide == GHOSTTY_CELL_WIDE_SPACER_HEAD {
                continue;
            }
            let byte = text.len();
            let mut cps = [0u32; 16];
            let mut len = 0usize;
            unsafe { ghostty_grid_ref_graphemes(&r, cps.as_mut_ptr(), cps.len(), &mut len) };
            text.extend(
                cps[..len.min(cps.len())]
                    .iter()
                    .filter_map(|c| char::from_u32(*c)),
            );
            if text.len() == byte {
                text.push(' ');
            }
            let uri = linked.then(|| hyperlink_uri(&r)).flatten();
            let width = if wide == GHOSTTY_CELL_WIDE_WIDE { 2 } else { 1 };
            spots.push(Spot {
                y,
                x,
                width,
                byte,
                uri,
            });
        }
        Some(Row {
            text,
            spots,
            wraps: self.wraps(y),
        })
    }

    /// The link `find` sees in `text` at spot `at`.
    fn link_in(
        &self,
        text: &str,
        spots: &[Spot],
        top: u32,
        at: usize,
        find: &mut impl FnMut(&str, usize, LinkScan) -> Option<std::ops::Range<usize>>,
        scan: LinkScan,
    ) -> Option<LinkHit> {
        let (target, chosen): (String, Vec<&Spot>) = match spots[at].uri.clone() {
            Some(uri) => {
                let same = |s: &&Spot| s.uri.as_deref() == Some(uri.as_str());
                let start = spots[..at]
                    .iter()
                    .rposition(|s| !same(&s))
                    .map_or(0, |i| i + 1);
                let end = spots[at..]
                    .iter()
                    .position(|s| !same(&s))
                    .map_or(spots.len(), |i| at + i);
                (uri, spots[start..end].iter().collect())
            }
            None => {
                let range = find(text, spots[at].byte, scan)?;
                (
                    text[range.clone()].to_owned(),
                    spots.iter().filter(|s| range.contains(&s.byte)).collect(),
                )
            }
        };
        let mut spans = Spans::new();
        for s in chosen {
            let Some(vy) = s.y.checked_sub(top).filter(|vy| *vy < self.rows as u32) else {
                continue;
            };
            let end = s.x + s.width - 1;
            match spans.last_mut() {
                Some(last) if last.0 == vy as u16 => last.2 = end,
                _ => spans.push((vy as u16, s.x, end)),
            }
        }
        Some(LinkHit { target, spans })
    }

    pub fn clear_selection(&mut self) {
        unsafe {
            ghostty_terminal_set(self.term, GHOSTTY_TERMINAL_OPT_SELECTION, std::ptr::null())
        };
    }

    pub fn write(&mut self, bytes: &[u8]) {
        self.placements_cache.get_mut().take();
        self.win32.watch(bytes);
        unsafe { ghostty_terminal_vt_write(self.term, bytes.as_ptr(), bytes.len()) };
        self.feed_search();
    }

    pub fn allow_clipboard_write(&mut self, allow: bool) {
        self.shared.clipboard_write = allow;
    }

    pub fn take_clipboard(&mut self) -> [Option<String>; 2] {
        std::mem::take(&mut self.shared.clipboard)
    }

    pub fn resize(&mut self, cols: u16, rows: u16, cell_w: u32, cell_h: u32) {
        if cols == 0 || rows == 0 {
            return;
        }
        self.placements_cache.get_mut().take();
        self.cols = cols;
        self.rows = rows;
        self.shared.size = GhosttySizeReportSize {
            rows,
            columns: cols,
            cell_width: cell_w.max(1),
            cell_height: cell_h.max(1),
        };
        unsafe { ghostty_terminal_resize(self.term, cols, rows, cell_w.max(1), cell_h.max(1)) };
        self.feed_search();
    }

    pub fn take_title(&mut self) -> Option<String> {
        if !std::mem::take(&mut self.shared.title_changed) {
            return None;
        }
        let mut s = GhosttyString::default();
        unsafe {
            ghostty_terminal_get(
                self.term,
                GHOSTTY_TERMINAL_DATA_TITLE,
                &mut s as *mut _ as *mut c_void,
            )
        };
        if s.ptr.is_null() {
            return Some(String::new());
        }
        let bytes = unsafe { std::slice::from_raw_parts(s.ptr, s.len) };
        Some(String::from_utf8_lossy(bytes).into_owned())
    }

    pub fn kitty_keyboard_flags(&self) -> u8 {
        let mut flags = 0u8;
        unsafe {
            ghostty_terminal_get(
                self.term,
                GHOSTTY_TERMINAL_DATA_KITTY_KEYBOARD_FLAGS,
                &mut flags as *mut _ as *mut c_void,
            )
        };
        flags
    }

    fn get_bool(&self, data: GhosttyTerminalData) -> bool {
        let mut v = false;
        unsafe { ghostty_terminal_get(self.term, data, &mut v as *mut _ as *mut c_void) };
        v
    }

    fn mode(&self, mode: GhosttyMode) -> bool {
        let mut cfg = GhosttyTerminalModeConfig { mode, value: false };
        unsafe {
            ghostty_terminal_get(
                self.term,
                GHOSTTY_TERMINAL_DATA_MODE,
                &mut cfg as *mut _ as *mut c_void,
            )
        };
        cfg.value
    }

    pub fn mouse_tracking(&self) -> bool {
        self.get_bool(GHOSTTY_TERMINAL_DATA_MOUSE_TRACKING)
    }

    pub(crate) fn rendered_alt_screen(&self) -> bool {
        self.rendered_alt
    }

    pub(crate) fn might_render_alt(&self) -> bool {
        self.rendered_alt || self.shared.captured_alt || self.alt_screen()
    }

    pub fn alt_screen(&self) -> bool {
        active_screen_is_alt(self.term)
    }

    pub fn scroll_viewport(&mut self, delta: isize) {
        self.placements_cache.get_mut().take();
        let mut s = GhosttyTerminalScrollViewport {
            tag: GHOSTTY_SCROLL_VIEWPORT_DELTA,
            ..Default::default()
        };
        s.value.delta = delta;
        unsafe { ghostty_terminal_scroll_viewport(self.term, s) };
        self.feed_search();
    }

    /// Scrolls so `row` (from the scrollback's top) is the first visible row.
    pub fn scroll_to_row(&mut self, row: usize) {
        self.placements_cache.get_mut().take();
        let mut s = GhosttyTerminalScrollViewport {
            tag: GHOSTTY_SCROLL_VIEWPORT_ROW,
            ..Default::default()
        };
        s.value.row = row;
        unsafe { ghostty_terminal_scroll_viewport(self.term, s) };
        self.feed_search();
    }

    /// What a scrollbar needs: the scrollable area's total rows, the viewport's
    /// offset into it, and the viewport's length.
    pub fn scrollbar(&self) -> GhosttyTerminalScrollbar {
        let mut sb = GhosttyTerminalScrollbar::default();
        unsafe {
            ghostty_terminal_get(
                self.term,
                GHOSTTY_TERMINAL_DATA_SCROLLBAR,
                &mut sb as *mut _ as *mut c_void,
            )
        };
        sb
    }

    pub fn scroll_to_bottom(&mut self) {
        self.placements_cache.get_mut().take();
        let s = GhosttyTerminalScrollViewport {
            tag: GHOSTTY_SCROLL_VIEWPORT_BOTTOM,
            ..Default::default()
        };
        unsafe { ghostty_terminal_scroll_viewport(self.term, s) };
        self.feed_search();
    }

    /// Start (or reuse) this terminal's Ghostty search. The handle belongs to
    /// this Vt, so searches never leak between terminal tabs or panes.
    pub fn start_search(&mut self, needle: &str) {
        if self.search.is_none() {
            let mut search = std::ptr::null_mut();
            let result = unsafe { ghostty_search_new(std::ptr::null(), &mut search, self.term) };
            if result != GHOSTTY_SUCCESS || search.is_null() {
                tracing::warn!("terminal search: ghostty_search_new failed: {result:?}");
                return;
            }
            self.search = Some(search);
        }
        self.set_search_needle(needle);
    }

    pub fn set_search_needle(&mut self, needle: &str) {
        let Some(search) = self.search else { return };
        self.search_active = !needle.is_empty();
        let value = GhosttyString {
            ptr: needle.as_ptr(),
            len: needle.len(),
        };
        let value = if needle.is_empty() {
            std::ptr::null()
        } else {
            &value as *const _ as *const c_void
        };
        let result = unsafe { ghostty_search_set(search, GHOSTTY_SEARCH_OPT_NEEDLE, value) };
        if result != GHOSTTY_SUCCESS {
            return;
        }
        if self.search_active {
            self.feed_search();
            self.progress_search();
        } else {
            self.search_progress = SearchProgress::default();
            self.search_spans.clear();
        }
    }

    pub fn clear_search(&mut self) {
        self.set_search_needle("");
    }

    pub fn search_progress(&self) -> SearchProgress {
        self.search_progress
    }

    /// Make one bounded unit of progress. Interactive searches must not call
    /// Ghostty's blocking `run` on the UI thread.
    pub fn progress_search(&mut self) -> bool {
        let Some(search) = self.search.filter(|_| self.search_active) else {
            return false;
        };
        let before = (self.search_progress, self.search_spans.clone());
        let mut status = GHOSTTY_SEARCH_STATUS_COMPLETE;
        unsafe {
            ghostty_search_get(
                search,
                GHOSTTY_SEARCH_DATA_STATUS,
                &mut status as *mut _ as *mut c_void,
            );
        }
        if status == GHOSTTY_SEARCH_STATUS_FEED_REQUIRED {
            self.feed_search();
        }
        let result = unsafe { ghostty_search_tick(search, &mut status) };
        if result == GHOSTTY_SUCCESS {
            self.read_search_data(search, status);
        }
        before != (self.search_progress, self.search_spans.clone())
    }

    /// Navigate only after incremental indexing is complete; the Ghostty
    /// select API catches up synchronously, so calling it early could stall UI.
    pub fn search_navigate(&mut self, previous: bool) -> bool {
        let Some(search) = self
            .search
            .filter(|_| self.search_active && self.search_progress.complete)
        else {
            return false;
        };
        let option = if previous {
            GHOSTTY_SEARCH_OPT_SELECT_PREV
        } else {
            GHOSTTY_SEARCH_OPT_SELECT_NEXT
        };
        if unsafe { ghostty_search_set(search, option, std::ptr::null()) } != GHOSTTY_SUCCESS {
            return false;
        }
        self.feed_search();
        true
    }

    fn feed_search(&mut self) {
        let Some(search) = self.search.filter(|_| self.search_active) else {
            return;
        };
        if unsafe { ghostty_search_feed(search) } != GHOSTTY_SUCCESS {
            return;
        }
        let mut status = GHOSTTY_SEARCH_STATUS_COMPLETE;
        unsafe {
            ghostty_search_get(
                search,
                GHOSTTY_SEARCH_DATA_STATUS,
                &mut status as *mut _ as *mut c_void,
            );
        }
        self.read_search_data(search, status);
    }

    fn read_search_data(&mut self, search: GhosttySearch, status: GhosttySearchStatus) {
        let mut total = 0usize;
        let _ = unsafe {
            ghostty_search_get(
                search,
                GHOSTTY_SEARCH_DATA_TOTAL_MATCHES,
                &mut total as *mut _ as *mut c_void,
            )
        };
        let mut selected_index = 0usize;
        let selected = unsafe {
            ghostty_search_get(
                search,
                GHOSTTY_SEARCH_DATA_SELECTED_INDEX,
                &mut selected_index as *mut _ as *mut c_void,
            ) == GHOSTTY_SUCCESS
        }
        .then_some(selected_index);
        self.search_progress = SearchProgress {
            total,
            selected,
            complete: status == GHOSTTY_SEARCH_STATUS_COMPLETE,
        };

        // Ghostty returns viewport-only snapshots, not pointers into terminal
        // state. Convert them immediately: any later terminal mutation makes
        // the grid refs stale.
        let mut buffer = GhosttySelectionBuffer {
            ptr: std::ptr::null_mut(),
            cap: 0,
            len: 0,
        };
        let result = unsafe {
            ghostty_search_get(
                search,
                GHOSTTY_SEARCH_DATA_VIEWPORT_MATCHES,
                &mut buffer as *mut _ as *mut c_void,
            )
        };
        let mut matches = Vec::new();
        if result == GHOSTTY_OUT_OF_SPACE && buffer.len > 0 {
            matches = std::iter::repeat_with(|| GhosttySelection {
                size: std::mem::size_of::<GhosttySelection>(),
                ..Default::default()
            })
            .take(buffer.len)
            .collect();
            buffer.ptr = matches.as_mut_ptr();
            buffer.cap = matches.len();
            buffer.len = 0;
            if unsafe {
                ghostty_search_get(
                    search,
                    GHOSTTY_SEARCH_DATA_VIEWPORT_MATCHES,
                    &mut buffer as *mut _ as *mut c_void,
                )
            } != GHOSTTY_SUCCESS
            {
                self.search_spans.clear();
                return;
            }
        } else if result != GHOSTTY_SUCCESS {
            self.search_spans.clear();
            return;
        }

        let mut selected_match = GhosttySelection {
            size: std::mem::size_of::<GhosttySelection>(),
            ..Default::default()
        };
        let has_selected_match = unsafe {
            ghostty_search_get(
                search,
                GHOSTTY_SEARCH_DATA_SELECTED_MATCH,
                &mut selected_match as *mut _ as *mut c_void,
            ) == GHOSTTY_SUCCESS
        };
        let mut spans = Vec::new();
        for matched in matches.iter().take(buffer.len) {
            let selected = if has_selected_match {
                let mut equal = false;
                unsafe {
                    ghostty_terminal_selection_equal(
                        self.term,
                        matched,
                        &selected_match,
                        &mut equal,
                    );
                }
                equal
            } else {
                false
            };
            let mut start = GhosttyPointCoordinate::default();
            let mut end = GhosttyPointCoordinate::default();
            let (start_ok, end_ok) = unsafe {
                (
                    ghostty_terminal_point_from_grid_ref(
                        self.term,
                        &matched.start,
                        GHOSTTY_POINT_TAG_VIEWPORT,
                        &mut start,
                    ),
                    ghostty_terminal_point_from_grid_ref(
                        self.term,
                        &matched.end,
                        GHOSTTY_POINT_TAG_VIEWPORT,
                        &mut end,
                    ),
                )
            };
            if start_ok != GHOSTTY_SUCCESS || end_ok != GHOSTTY_SUCCESS {
                continue;
            }
            let swapped = (start.y, start.x) > (end.y, end.x);
            if swapped {
                std::mem::swap(&mut start, &mut end);
            }
            // A match ends on a wide character's first cell; cover its second too.
            if is_wide(if swapped {
                &matched.start
            } else {
                &matched.end
            }) {
                end.x += 1;
            }
            let last_row = end.y.min(self.rows.saturating_sub(1) as u32);
            if start.y >= self.rows as u32 || start.y > last_row {
                continue;
            }
            for row in start.y..=last_row {
                let first = if row == start.y { start.x } else { 0 };
                let last = if row == end.y {
                    end.x
                } else {
                    self.cols.saturating_sub(1)
                };
                if first <= last && first < self.cols {
                    spans.push(SearchSpan {
                        row: row as u16,
                        start: first,
                        end: last.min(self.cols.saturating_sub(1)),
                        selected,
                    });
                }
            }
        }
        self.search_spans = spans;
    }

    pub fn scroll_to_top(&mut self) {
        self.placements_cache.get_mut().take();
        let s = GhosttyTerminalScrollViewport {
            tag: GHOSTTY_SCROLL_VIEWPORT_TOP,
            ..Default::default()
        };
        unsafe { ghostty_terminal_scroll_viewport(self.term, s) };
        self.feed_search();
    }

    /// Wraps pasted text the way the program asked (bracketed paste or not).
    pub fn paste_bytes(&self, text: &str) -> Vec<u8> {
        if self.mode(BRACKETED_PASTE) {
            let clean = text.replace("\x1b[201~", "");
            [b"\x1b[200~".as_slice(), clean.as_bytes(), b"\x1b[201~"].concat()
        } else {
            text.replace("\r\n", "\r").replace('\n', "\r").into_bytes()
        }
    }

    /// Whether output since the last frame changed what's on screen: a title,
    /// or a cursor parked where it was, needs no frame.
    pub fn shows_change(&mut self) -> bool {
        if self.shared.held_since.is_some() {
            return true;
        }
        unsafe {
            let state = self.shared.state;
            self.shared.capture(self.term);
            let mut dirty: GhosttyRenderStateDirty = GHOSTTY_RENDER_STATE_DIRTY_FULL;
            ghostty_render_state_get(
                state,
                GHOSTTY_RENDER_STATE_DATA_DIRTY,
                &mut dirty as *mut _ as *mut c_void,
            );
            dirty != GHOSTTY_RENDER_STATE_DIRTY_FALSE || self.drawable() != self.drawn
        }
    }

    /// The cursor and the colors (from the updated render state), and the kitty
    /// images' generation.
    unsafe fn drawable(&self) -> (CursorKey, u64, u64) {
        unsafe {
            let mut cur = GhosttyRenderStateCursor {
                size: std::mem::size_of::<GhosttyRenderStateCursor>(),
                ..Default::default()
            };
            ghostty_render_state_get(
                self.shared.state,
                GHOSTTY_RENDER_STATE_DATA_CURSOR,
                &mut cur as *mut _ as *mut c_void,
            );
            let cursor = (
                cur.viewport_has_value,
                cur.viewport_x,
                cur.viewport_y,
                cur.visible,
                cur.visual_style as i32,
            );
            let mut c = GhosttyRenderStateColors {
                size: std::mem::size_of::<GhosttyRenderStateColors>(),
                ..Default::default()
            };
            ghostty_render_state_get(
                self.shared.state,
                GHOSTTY_RENDER_STATE_DATA_COLORS,
                &mut c as *mut _ as *mut c_void,
            );
            let mut h = std::hash::DefaultHasher::new();
            let rgb = |h: &mut std::hash::DefaultHasher, x: GhosttyColorRgb| {
                std::hash::Hash::hash(&(x.r, x.g, x.b), h)
            };
            for x in [c.background, c.foreground]
                .into_iter()
                .chain(c.palette)
                .chain(c.cursor_has_value.then_some(c.cursor))
            {
                rgb(&mut h, x);
            }
            let colors = std::hash::Hasher::finish(&h);
            let mut generation = 0u64;
            let mut g: GhosttyKittyGraphics = std::ptr::null_mut();
            if ghostty_terminal_get(
                self.term,
                GHOSTTY_TERMINAL_DATA_KITTY_GRAPHICS,
                &mut g as *mut _ as *mut c_void,
            ) == GHOSTTY_SUCCESS
                && !g.is_null()
            {
                ghostty_kitty_graphics_get(
                    g,
                    GHOSTTY_KITTY_GRAPHICS_DATA_GENERATION,
                    &mut generation as *mut _ as *mut c_void,
                );
            }
            (cursor, generation, colors)
        }
    }

    pub fn render_hold_deadline(&self) -> Option<Instant> {
        self.shared.held_since.map(|since| since + MAX_HOLD)
    }

    /// Updates the render state (respecting synchronized output) and reads one frame.
    pub fn frame(&mut self) -> Frame {
        unsafe {
            if let Some(since) = self.shared.held_since
                && since.elapsed() >= MAX_HOLD
            {
                let cfg = GhosttyTerminalModeConfig {
                    mode: SYNC_OUTPUT,
                    value: false,
                };
                ghostty_terminal_set(
                    self.term,
                    GHOSTTY_TERMINAL_OPT_MODE,
                    &cfg as *const _ as *const c_void,
                );
                self.shared.held_since = None;
            }
            let state = self.shared.state;
            if self.shared.held_since.is_none() {
                self.shared.capture(self.term);
            }

            let mut colors = GhosttyRenderStateColors {
                size: std::mem::size_of::<GhosttyRenderStateColors>(),
                ..Default::default()
            };
            ghostty_render_state_get(
                state,
                GHOSTTY_RENDER_STATE_DATA_COLORS,
                &mut colors as *mut _ as *mut c_void,
            );
            let fg_default = Rgb::from(colors.foreground);
            let bg_default = Rgb::from(colors.background);

            // Rows libghostty keeps clean are taken as read last frame (see
            // "Row Identity" in its render.h); a resize or new colors (which
            // don't mark rows dirty) read them all.
            let with = (self.cols, self.drawable().2);
            let mut dirty: GhosttyRenderStateDirty = GHOSTTY_RENDER_STATE_DIRTY_FULL;
            ghostty_render_state_get(
                state,
                GHOSTTY_RENDER_STATE_DATA_DIRTY,
                &mut dirty as *mut _ as *mut c_void,
            );
            let all = dirty == GHOSTTY_RENDER_STATE_DIRTY_FULL || with != self.seen_with;
            let mut seen = HashMap::with_capacity(self.rows as usize);
            let mut rows = Vec::with_capacity(self.rows as usize);
            ghostty_render_state_get(
                state,
                GHOSTTY_RENDER_STATE_DATA_ROW_ITERATOR,
                &mut self.rows_it as *mut _ as *mut c_void,
            );
            while ghostty_render_state_row_iterator_next(self.rows_it) {
                let mut sel = GhosttyRenderStateRowSelection {
                    size: std::mem::size_of::<GhosttyRenderStateRowSelection>(),
                    ..Default::default()
                };
                let selected = ghostty_render_state_row_get(
                    self.rows_it,
                    GHOSTTY_RENDER_STATE_ROW_DATA_SELECTION,
                    &mut sel as *mut _ as *mut c_void,
                ) == GHOSTTY_SUCCESS;
                let selection = selected.then_some((sel.start_x, sel.end_x));
                let mut id = GhosttyRenderStateRowId::default();
                let known = ghostty_render_state_row_get(
                    self.rows_it,
                    GHOSTTY_RENDER_STATE_ROW_DATA_ID,
                    &mut id as *mut _ as *mut c_void,
                ) == GHOSTTY_SUCCESS;
                // Everything changed: no row is kept (but each is remembered).
                let mut row_dirty = true;
                if !all {
                    ghostty_render_state_row_get(
                        self.rows_it,
                        GHOSTTY_RENDER_STATE_ROW_DATA_DIRTY,
                        &mut row_dirty as *mut _ as *mut c_void,
                    );
                }
                let same = (known && !row_dirty)
                    .then(|| self.seen.get(&id.bits))
                    .flatten()
                    .filter(|(_, s)| *s == selection);
                let row = match same {
                    Some((row, _)) => row.clone(),
                    None => {
                        ghostty_render_state_row_get(
                            self.rows_it,
                            GHOSTTY_RENDER_STATE_ROW_DATA_CELLS,
                            &mut self.cells as *mut _ as *mut c_void,
                        );
                        let mut row = Vec::with_capacity(self.cols as usize);
                        let mut x: u16 = 0;
                        while ghostty_render_state_row_cells_next(self.cells) {
                            row.push(self.read_cell(
                                fg_default,
                                &colors.palette,
                                selected && x >= sel.start_x && x <= sel.end_x,
                            ));
                            x += 1;
                        }
                        Rc::new(row)
                    }
                };
                if known {
                    seen.insert(id.bits, (row.clone(), selection));
                }
                rows.push(row);
            }
            (self.seen, self.seen_with) = (seen, with);

            let mut cur = GhosttyRenderStateCursor {
                size: std::mem::size_of::<GhosttyRenderStateCursor>(),
                ..Default::default()
            };
            ghostty_render_state_get(
                state,
                GHOSTTY_RENDER_STATE_DATA_CURSOR,
                &mut cur as *mut _ as *mut c_void,
            );
            let cursor = (cur.visible && cur.viewport_has_value).then(|| Cursor {
                x: if cur.wide_tail {
                    cur.viewport_x.saturating_sub(1)
                } else {
                    cur.viewport_x
                },
                y: cur.viewport_y,
                shape: match cur.visual_style {
                    GHOSTTY_RENDER_STATE_CURSOR_VISUAL_STYLE_BAR => CursorShape::Bar,
                    GHOSTTY_RENDER_STATE_CURSOR_VISUAL_STYLE_UNDERLINE => CursorShape::Underline,
                    GHOSTTY_RENDER_STATE_CURSOR_VISUAL_STYLE_BLOCK_HOLLOW => CursorShape::Hollow,
                    _ => CursorShape::Block,
                },
                color: if colors.cursor_has_value {
                    colors.cursor.into()
                } else {
                    fg_default
                },
            });

            self.drawn = self.drawable();
            self.rendered_alt = self.shared.captured_alt;
            ghostty_render_state_clean(state);
            let cursor_cell = cur
                .viewport_has_value
                .then_some((cur.viewport_x, cur.viewport_y));
            Frame {
                rows,
                all,
                cursor,
                cursor_cell,
                bg: bg_default,
                alt_screen: self.shared.captured_alt,
                search_spans: self.search_spans.clone(),
            }
        }
    }

    unsafe fn read_cell(
        &mut self,
        fg_default: Rgb,
        palette: &[GhosttyColorRgb; 256],
        selected: bool,
    ) -> Cell {
        unsafe {
            let c = self.cells;
            let mut raw: GhosttyCell = Default::default();
            ghostty_render_state_row_cells_get(
                c,
                GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_RAW,
                &mut raw as *mut _ as *mut c_void,
            );
            let mut wide: GhosttyCellWide = GHOSTTY_CELL_WIDE_NARROW;
            ghostty_cell_get(
                raw,
                GHOSTTY_CELL_DATA_WIDE,
                &mut wide as *mut _ as *mut c_void,
            );

            let mut style = GhosttyStyle {
                size: std::mem::size_of::<GhosttyStyle>(),
                ..Default::default()
            };
            ghostty_render_state_row_cells_get(
                c,
                GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_STYLE,
                &mut style as *mut _ as *mut c_void,
            );

            let mut fg = GhosttyColorRgb::default();
            let fg = if ghostty_render_state_row_cells_get(
                c,
                GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_FG_COLOR,
                &mut fg as *mut _ as *mut c_void,
            ) == GHOSTTY_SUCCESS
            {
                Rgb::from(fg)
            } else {
                fg_default
            };
            let mut bg = GhosttyColorRgb::default();
            let bg = (ghostty_render_state_row_cells_get(
                c,
                GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_BG_COLOR,
                &mut bg as *mut _ as *mut c_void,
            ) == GHOSTTY_SUCCESS)
                .then(|| Rgb::from(bg));

            let (mut fg, mut bg) = (fg, bg);
            if style.inverse {
                let new_fg = bg.unwrap_or(self.theme.bg);
                bg = Some(fg);
                fg = new_fg;
            }
            let selection_bg = selected.then_some(self.theme.selection_bg);
            let mut text = String::new();
            if wide != GHOSTTY_CELL_WIDE_SPACER_TAIL
                && wide != GHOSTTY_CELL_WIDE_SPACER_HEAD
                && !style.invisible
            {
                let mut len: u32 = 0;
                ghostty_render_state_row_cells_get(
                    c,
                    GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_GRAPHEMES_LEN,
                    &mut len as *mut _ as *mut c_void,
                );
                if len > 0 {
                    let mut cps = vec![0u32; len as usize];
                    ghostty_render_state_row_cells_get(
                        c,
                        GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_GRAPHEMES_BUF,
                        cps.as_mut_ptr() as *mut c_void,
                    );
                    text = cps.into_iter().filter_map(char::from_u32).collect();
                }
            }

            if text.starts_with('\u{10eeee}') {
                text.clear();
                style.underline = 0;
                style.strikethrough = false;
            }

            // Contrast adjustment is opt-in; graphics always keep their colors.
            if self.theme.minimum_contrast > 1.0 && !preserves_graphics_color(&text) {
                fg = readable(
                    fg,
                    selection_bg.or(bg).unwrap_or(self.theme.bg),
                    self.theme.minimum_contrast,
                );
            }

            let underline = match style.underline as GhosttySgrUnderline {
                GHOSTTY_SGR_UNDERLINE_NONE => None,
                GHOSTTY_SGR_UNDERLINE_DOUBLE => Some(Underline::Double),
                GHOSTTY_SGR_UNDERLINE_CURLY => Some(Underline::Curly),
                GHOSTTY_SGR_UNDERLINE_DOTTED => Some(Underline::Dotted),
                GHOSTTY_SGR_UNDERLINE_DASHED => Some(Underline::Dashed),
                _ => Some(Underline::Single),
            };
            // Reverse video swaps the text's colors, not the underline's own.
            // Lazy, so cells without an underline skip the decode.
            let underline_color = underline.and_then(|_| match style.underline_color.tag {
                GHOSTTY_STYLE_COLOR_PALETTE => Some(Rgb::from(
                    palette[style.underline_color.value.palette as usize],
                )),
                GHOSTTY_STYLE_COLOR_RGB => Some(Rgb::from(style.underline_color.value.rgb)),
                _ => None,
            });

            Cell {
                text,
                fg,
                bg,
                selection_bg,
                bold: style.bold,
                italic: style.italic,
                faint: style.faint,
                underline,
                underline_color,
                strike: style.strikethrough,
                wide: wide == GHOSTTY_CELL_WIDE_WIDE,
            }
        }
    }

    /// Encodes one key press with the program's current keyboard modes.
    /// `consumed`: the modifiers that went into making `text` (Shift for ":",
    /// Option for "\u{df}" on a Mac), as Ghostty reports them. Without it the
    /// kitty keyboard protocol reports shift+; and Neovim never sees ":".
    pub fn encode_key(
        &mut self,
        key: GhosttyKey,
        mods: GhosttyMods,
        consumed: GhosttyMods,
        text: Option<&str>,
        unshifted: Option<char>,
    ) -> Vec<u8> {
        self.encode_key_with_alt_override(key, mods, consumed, text, unshifted, false)
    }

    pub fn encode_key_with_alt_override(
        &mut self,
        key: GhosttyKey,
        mods: GhosttyMods,
        consumed: GhosttyMods,
        text: Option<&str>,
        unshifted: Option<char>,
        _force_alt: bool,
    ) -> Vec<u8> {
        unsafe {
            ghostty_key_encoder_setopt_from_terminal(self.keys, self.term);
            #[cfg(target_os = "macos")]
            {
                let option_as_alt = if _force_alt {
                    gpui_macos::OptionAsAlt::Both
                } else {
                    gpui_macos::option_as_alt()
                };
                let option = match option_as_alt {
                    gpui_macos::OptionAsAlt::None => GHOSTTY_OPTION_AS_ALT_FALSE,
                    gpui_macos::OptionAsAlt::Both => GHOSTTY_OPTION_AS_ALT_TRUE,
                    gpui_macos::OptionAsAlt::Left => GHOSTTY_OPTION_AS_ALT_LEFT,
                    gpui_macos::OptionAsAlt::Right => GHOSTTY_OPTION_AS_ALT_RIGHT,
                };
                ghostty_key_encoder_setopt(
                    self.keys,
                    GHOSTTY_KEY_ENCODER_OPT_MACOS_OPTION_AS_ALT,
                    &option as *const _ as *const c_void,
                );
            }
            let e = self.key_event;
            ghostty_key_event_set_action(e, GHOSTTY_KEY_ACTION_PRESS);
            ghostty_key_event_set_key(e, key);
            ghostty_key_event_set_mods(e, mods);
            let printable =
                text.is_some_and(|t| !t.is_empty() && !t.chars().any(|c| c.is_control()));
            ghostty_key_event_set_consumed_mods(e, if printable { consumed } else { 0 });
            match text {
                Some(t) if printable => {
                    ghostty_key_event_set_utf8(e, t.as_ptr() as *const _, t.len())
                }
                _ => ghostty_key_event_set_utf8(e, std::ptr::null(), 0),
            }
            ghostty_key_event_set_unshifted_codepoint(e, unshifted.map_or(0, |c| c as u32));
            let mut buf = [0u8; 128];
            let mut len = 0usize;
            let r = ghostty_key_encoder_encode(
                self.keys,
                e,
                buf.as_mut_ptr() as *mut _,
                buf.len(),
                &mut len,
            );
            if r != GHOSTTY_SUCCESS {
                return Vec::new();
            }
            buf[..len].to_vec()
        }
    }

    /// Encodes a mouse event for a program that tracks the mouse. Positions are in pixels.
    #[allow(clippy::too_many_arguments)]
    pub fn encode_mouse(
        &mut self,
        action: GhosttyMouseAction,
        button: Option<GhosttyMouseButton>,
        mods: GhosttyMods,
        x: f32,
        y: f32,
        // (columns, rows, cell width, cell height), cells in px.
        size: (u32, u32, f32, f32),
        any_pressed: bool,
    ) -> Vec<u8> {
        // Ghostty takes whole-pixel cells; at zoom a cell is 11.7 px, and
        // rounding it alone made the reported column run ahead of the pointer
        // (2 cells by mid-line). So the position moves into a grid of whole
        // cells: same column and row exactly, pixels (SGR-pixels mode) within
        // a few percent.
        let (cols, rows, cw, ch) = size;
        let (cwi, chi) = (cw.round().max(1.0), ch.round().max(1.0));
        let (x, y) = (x / cw.max(1.0) * cwi, y / ch.max(1.0) * chi);
        unsafe {
            ghostty_mouse_encoder_setopt_from_terminal(self.mouse, self.term);
            let s = GhosttyMouseEncoderSize {
                size: std::mem::size_of::<GhosttyMouseEncoderSize>(),
                screen_width: cols * cwi as u32,
                screen_height: rows * chi as u32,
                cell_width: cwi as u32,
                cell_height: chi as u32,
                ..Default::default()
            };
            ghostty_mouse_encoder_setopt(
                self.mouse,
                GHOSTTY_MOUSE_ENCODER_OPT_SIZE,
                &s as *const _ as *const c_void,
            );
            ghostty_mouse_encoder_setopt(
                self.mouse,
                GHOSTTY_MOUSE_ENCODER_OPT_ANY_BUTTON_PRESSED,
                &any_pressed as *const _ as *const c_void,
            );
            let e = self.mouse_event;
            ghostty_mouse_event_set_action(e, action);
            match button {
                Some(b) => ghostty_mouse_event_set_button(e, b),
                None => ghostty_mouse_event_clear_button(e),
            }
            ghostty_mouse_event_set_mods(e, mods);
            ghostty_mouse_event_set_position(e, GhosttyMousePosition { x, y });
            let mut buf = [0u8; 64];
            let mut len = 0usize;
            let r = ghostty_mouse_encoder_encode(
                self.mouse,
                e,
                buf.as_mut_ptr() as *mut _,
                buf.len(),
                &mut len,
            );
            if r != GHOSTTY_SUCCESS || len == 0 {
                return Vec::new();
            }
            // Refreshing the encoder's terminal/size options resets its cell tracking.
            if action == GHOSTTY_MOUSE_ACTION_MOTION && self.last_mouse_report == buf[..len] {
                return Vec::new();
            }
            let report = buf[..len].to_vec();
            // Remember the motion equivalent of a press/release, so a focus click
            // cannot start a drag at the same cell. Let the encoder handle each
            // format's coordinates, including the finer SGR-pixel positions.
            if action != GHOSTTY_MOUSE_ACTION_MOTION {
                ghostty_mouse_event_set_action(e, GHOSTTY_MOUSE_ACTION_MOTION);
                if action == GHOSTTY_MOUSE_ACTION_RELEASE {
                    ghostty_mouse_event_clear_button(e);
                }
                len = 0;
                if ghostty_mouse_encoder_encode(
                    self.mouse,
                    e,
                    buf.as_mut_ptr() as *mut _,
                    buf.len(),
                    &mut len,
                ) != GHOSTTY_SUCCESS
                {
                    len = 0;
                }
            }
            self.last_mouse_report.clear();
            self.last_mouse_report.extend_from_slice(&buf[..len]);
            report
        }
    }
}

impl Drop for Vt {
    fn drop(&mut self) {
        unsafe {
            if let Some(search) = self.search {
                ghostty_search_free(search);
            }
            ghostty_selection_gesture_event_free(self.press);
            ghostty_selection_gesture_event_free(self.drag);
            ghostty_selection_gesture_event_free(self.release);
            ghostty_selection_gesture_free(self.gesture, self.term);
            ghostty_mouse_event_free(self.mouse_event);
            ghostty_mouse_encoder_free(self.mouse);
            ghostty_key_event_free(self.key_event);
            ghostty_key_encoder_free(self.keys);
            ghostty_render_state_row_cells_free(self.cells);
            ghostty_render_state_row_iterator_free(self.rows_it);
            ghostty_terminal_free(self.term);
            ghostty_render_state_free(self.shared.state);
        }
    }
}

fn row_wraps(reference: &GhosttyGridRef) -> bool {
    let mut row: GhosttyRow = Default::default();
    let mut wrapped = false;
    unsafe {
        ghostty_grid_ref_row(reference, &mut row) == GHOSTTY_SUCCESS
            && ghostty_row_get(
                row,
                GHOSTTY_ROW_DATA_WRAP,
                &mut wrapped as *mut _ as *mut c_void,
            ) == GHOSTTY_SUCCESS
            && wrapped
    }
}

fn cell_grapheme(reference: &GhosttyGridRef) -> String {
    let mut stack = [0; 16];
    let mut len = 0;
    let result =
        unsafe { ghostty_grid_ref_graphemes(reference, stack.as_mut_ptr(), stack.len(), &mut len) };
    match result {
        GHOSTTY_SUCCESS => stack[..len]
            .iter()
            .filter_map(|&cp| char::from_u32(cp))
            .collect(),
        GHOSTTY_OUT_OF_SPACE => {
            let mut buffer = vec![0; len];
            let result = unsafe {
                ghostty_grid_ref_graphemes(reference, buffer.as_mut_ptr(), buffer.len(), &mut len)
            };
            if result != GHOSTTY_SUCCESS {
                return String::new();
            }
            buffer
                .into_iter()
                .take(len)
                .filter_map(char::from_u32)
                .collect()
        }
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_rows_read_history_graphemes_and_wrap_without_spacer_cells() {
        let mut vt = Vt::new(5, 2);
        vt.write("a\u{301}xyz界!\r\nlast".as_bytes());
        let text = vt.text_rows(0, 2);
        assert_eq!(text.total, 3);
        let [head, tail] = text.rows.as_slice() else {
            panic!("expected two rows")
        };
        assert!(head.wrapped);
        assert!(!tail.wrapped);
        let cells = |row: &TextRow| {
            row.cells
                .iter()
                .map(|c| (c.text.clone(), c.wide))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            cells(head),
            [
                ("a\u{301}".into(), false),
                ("x".into(), false),
                ("y".into(), false),
                ("z".into(), false)
            ]
        );
        assert_eq!(
            cells(tail),
            [
                ("界".into(), true),
                ("!".into(), false),
                ("".into(), false),
                ("".into(), false)
            ]
        );
        assert!(vt.text_rows(3, 1).rows.is_empty());
        assert!(vt.text_rows(0, 0).rows.is_empty());

        vt.write(b"\x1b[?1049h\x1b[Halt");
        let alt = vt.text_rows(0, 1);
        assert_eq!(alt.total, 2);
        assert_eq!(alt.rows[0].cells[0].text, "a");
    }

    #[test]
    fn terminal_rows_cap_large_reads() {
        let mut vt = Vt::new(10, 4);
        for line in 0..200 {
            vt.write(format!("{line:03}\r\n").as_bytes());
        }
        let result = vt.text_rows(20, u64::MAX);
        assert_eq!(result.total, 201);
        assert_eq!(result.rows.len(), MAX_TERMINAL_ROWS as usize);
        assert_eq!(result.rows[0].cells[1].text, "2");
    }

    #[test]
    fn keyboard_selection_tracks_history_while_output_arrives() {
        let mut vt = Vt::new(20, 4);
        for line in 0..12 {
            vt.write(format!("line {line:02}\r\n").as_bytes());
        }
        assert_eq!(vt.cursor_position(), CellPosition { row: 12, col: 0 });
        vt.select_at(None, None, "cell").unwrap();
        vt.adjust_selection("left").unwrap();
        assert_eq!(
            vt.selection_positions().unwrap(),
            SelectionPositions {
                start: CellPosition { row: 12, col: 0 },
                end: CellPosition { row: 11, col: 6 },
            }
        );
        vt.adjust_selection("up").unwrap();
        vt.write(b"more output\r\n");
        vt.adjust_selection("page_up").unwrap();
        let selected = vt.selection_positions().unwrap();
        assert_eq!(selected.start, CellPosition { row: 12, col: 0 });
        assert_eq!(selected.end, CellPosition { row: 6, col: 6 });
        assert!(u64::from(selected.end.row) >= vt.scrollbar().offset);
        assert!(u64::from(selected.end.row) < vt.scrollbar().offset + vt.scrollbar().len);
        assert_eq!(
            vt.selection_text().as_deref(),
            Some("6\nline 07\nline 08\nline 09\nline 10\nline 11\nm")
        );
        vt.adjust_selection("page_down").unwrap();
        vt.adjust_selection("down").unwrap();
        vt.adjust_selection("line_start").unwrap();
        assert_eq!(
            vt.selection_positions().unwrap().end,
            CellPosition { row: 11, col: 0 }
        );
        vt.adjust_selection("line_end").unwrap();
        assert_eq!(
            vt.selection_positions().unwrap().end,
            CellPosition { row: 11, col: 19 }
        );
        vt.adjust_selection("home").unwrap();
        assert_eq!(
            vt.selection_positions().unwrap().end,
            CellPosition { row: 0, col: 0 }
        );
        vt.adjust_selection("end").unwrap();
        assert_eq!(
            vt.selection_positions().unwrap().end,
            CellPosition { row: 12, col: 19 }
        );
        vt.clear_selection();
        assert_eq!(vt.selection_positions(), None);
        assert!(
            vt.adjust_selection("left")
                .unwrap_err()
                .contains("needs a selection")
        );
    }

    #[test]
    fn exact_selection_reaches_into_history_and_follows_the_moving_end() {
        let mut vt = Vt::new(20, 2);
        vt.write(b"first\r\nsecond\r\nthird\r\nfourth");
        let at = CellPosition { row: 3, col: 2 };
        let to = CellPosition { row: 0, col: 2 };
        vt.select_at(Some(at), Some(to), "word").unwrap();
        assert_eq!(
            vt.selection_positions(),
            Some(SelectionPositions { start: at, end: to })
        );
        assert_eq!(
            vt.selection_text().as_deref(),
            Some("rst\nsecond\nthird\nfou")
        );
        assert_eq!(vt.scrollbar().offset, 0);
        let invalid = CellPosition { row: 10, col: 0 };
        assert!(vt.select_at(Some(at), Some(invalid), "cell").is_err());
        assert_eq!(
            vt.selection_positions(),
            Some(SelectionPositions { start: at, end: to })
        );
    }

    #[test]
    fn exact_line_selection_covers_physical_rows_in_either_direction() {
        let mut vt = Vt::new(5, 4);
        vt.write(b"abcdef\r\n\r\nlast");
        let wrapped = CellPosition { row: 1, col: 0 };
        let blank = CellPosition { row: 2, col: 1 };
        vt.select_at(Some(wrapped), None, "line").unwrap();
        assert_eq!(vt.selection_text().as_deref(), Some("abcdef"));
        vt.select_at(Some(wrapped), Some(blank), "line").unwrap();
        assert_eq!(
            vt.selection_positions(),
            Some(SelectionPositions {
                start: wrapped,
                end: CellPosition { row: 2, col: 4 },
            })
        );
        vt.select_at(Some(blank), Some(wrapped), "line").unwrap();
        assert_eq!(
            vt.selection_positions(),
            Some(SelectionPositions {
                start: CellPosition { row: 2, col: 4 },
                end: wrapped,
            })
        );
        vt.select_at(Some(blank), Some(blank), "line").unwrap();
        assert_eq!(
            vt.selection_positions(),
            Some(SelectionPositions {
                start: CellPosition { row: 2, col: 0 },
                end: CellPosition { row: 2, col: 4 },
            })
        );
    }

    #[test]
    fn shift_click_extends_the_selection_from_its_start() {
        let mut vt = Vt::new(20, 3);
        vt.write(b"first line\r\nsecond line\r\nthird");
        assert!(
            !vt.extend_selection(3, 1),
            "nothing to extend without a selection"
        );
        vt.select_at(Some(CellPosition { row: 0, col: 6 }), None, "cell")
            .unwrap();
        assert!(vt.extend_selection(5, 1));
        assert_eq!(
            vt.selection_positions().unwrap(),
            SelectionPositions {
                start: CellPosition { row: 0, col: 6 },
                end: CellPosition { row: 1, col: 5 },
            }
        );
        assert_eq!(vt.selection_text().as_deref(), Some("line\nsecond"));
        // Clicking before the start reverses it; the start stays put.
        assert!(vt.extend_selection(0, 0));
        assert_eq!(vt.selection_text().as_deref(), Some("first l"));
        // Past the grid, the end clamps to the last cell.
        assert!(vt.extend_selection(99, 99));
        assert_eq!(
            vt.selection_positions().unwrap().end,
            CellPosition { row: 2, col: 19 }
        );
    }

    #[test]
    fn keyboard_selection_matches_mouse_words_lines_and_highlights() {
        let mut vt = Vt::new(30, 3);
        vt.write("hello 日本語\r\nsecond line".as_bytes());
        let at = Some(CellPosition { row: 0, col: 1 });
        vt.select_at(at, None, "word").unwrap();
        assert_eq!(vt.selection_text().as_deref(), Some("hello"));
        let word = vt.selection_positions();
        for _ in 0..2 {
            vt.select(Select::Press, 1, 0, 14.0, 5.0, 10.0, 60.0);
            vt.select(Select::Release, 1, 0, 14.0, 5.0, 10.0, 60.0);
        }
        assert_eq!(vt.selection_positions(), word);
        vt.select_at(at, None, "line").unwrap();
        assert_eq!(vt.selection_text().as_deref(), Some("hello 日本語"));
        let line = vt.selection_positions();
        vt.select(Select::Press, 1, 0, 14.0, 5.0, 10.0, 60.0);
        vt.select(Select::Release, 1, 0, 14.0, 5.0, 10.0, 60.0);
        assert_eq!(vt.selection_positions(), line);
        vt.select_at(Some(CellPosition { row: 1, col: 0 }), None, "cell")
            .unwrap();
        vt.adjust_selection("right").unwrap();
        assert_eq!(vt.selection_text().as_deref(), Some("se"));
        let frame = vt.frame();
        assert_eq!(frame.rows[1][0].painted_bg(), Some(theme().selection_bg));
        assert_eq!(frame.rows[1][1].painted_bg(), Some(theme().selection_bg));
        assert_ne!(frame.rows[1][2].painted_bg(), Some(theme().selection_bg));
        let selected = vt.selection_positions();
        assert!(
            vt.select_at(Some(CellPosition { row: 100, col: 0 }), None, "cell")
                .is_err()
        );
        assert!(vt.select_at(at, None, "invalid").is_err());
        assert!(vt.adjust_selection("word").is_err());
        assert_eq!(vt.selection_positions(), selected);
        vt.write(b"\x1b[?1049h\x1b[H");
        assert_eq!(vt.cursor_position().row, 0);
        assert_eq!(vt.selection_positions(), None);
        vt.select_at(None, None, "cell").unwrap();
        vt.adjust_selection("home").unwrap();
        assert_eq!(vt.selection_positions().unwrap().end.row, 0);
    }

    fn finish_search(vt: &mut Vt) {
        for _ in 0..100_000 {
            if vt.search_progress().complete {
                return;
            }
            vt.progress_search();
        }
        panic!("terminal search did not finish incrementally");
    }

    #[test]
    fn terminal_search_matches_case_insensitively_and_wraps_navigation() {
        let mut vt = Vt::new(32, 4);
        vt.write(b"Needle here\r\nnot this\r\nneedle again");
        vt.select(Select::Press, 0, 0, 1.0, 5.0, 10.0, 40.0);
        vt.select(Select::Drag, 5, 0, 60.0, 5.0, 10.0, 40.0);
        vt.select(Select::Release, 5, 0, 60.0, 5.0, 10.0, 40.0);
        let clipboard_selection = vt.selection_text();
        assert!(clipboard_selection.is_some());
        vt.start_search("needle");
        finish_search(&mut vt);

        assert_eq!(vt.search_progress().total, 2);
        assert_eq!(vt.search_progress().selected, None);
        assert_eq!(vt.search_spans.len(), 2);
        assert!(vt.search_spans.iter().all(|span| !span.selected));

        assert!(vt.search_navigate(false));
        assert_eq!(vt.search_progress().selected, Some(0));
        assert!(vt.search_spans.iter().any(|span| span.selected));
        assert_eq!(
            vt.selection_text(),
            clipboard_selection,
            "search doesn't replace the user's copy selection"
        );
        assert!(vt.search_navigate(false));
        assert_eq!(vt.search_progress().selected, Some(1));
        assert!(vt.search_navigate(false));
        assert_eq!(
            vt.search_progress().selected,
            Some(0),
            "next wraps to newest"
        );
        assert!(vt.search_navigate(true));
        assert_eq!(
            vt.search_progress().selected,
            Some(1),
            "previous wraps to oldest"
        );

        vt.clear_search();
        assert_eq!(vt.search_progress(), SearchProgress::default());
        assert!(vt.search_spans.is_empty());
    }

    #[test]
    fn terminal_search_covers_scrollback_and_its_state_is_per_terminal() {
        let mut first = Vt::new(32, 3);
        let mut second = Vt::new(32, 3);
        for line in 0..10 {
            first.write(format!("first-{line}\r\n").as_bytes());
            second.write(format!("second-{line}\r\n").as_bytes());
        }

        first.start_search("first-0");
        second.start_search("second-9");
        finish_search(&mut first);
        finish_search(&mut second);
        assert_eq!(first.search_progress().total, 1);
        assert_eq!(second.search_progress().total, 1);
        assert!(
            first.search_spans.is_empty(),
            "old scrollback isn't in the viewport yet"
        );
        let second_spans = second.search_spans.clone();
        assert!(
            !second_spans.is_empty(),
            "the second terminal's current match is visible"
        );

        assert!(first.search_navigate(false));
        assert!(
            !first.search_spans.is_empty(),
            "selecting a history result scrolls it into view"
        );
        assert!(first.search_spans.iter().all(|span| span.selected));
        assert_eq!(
            second.search_spans, second_spans,
            "searching one terminal doesn't draw in another"
        );
    }

    #[test]
    fn terminal_search_highlights_both_cells_of_a_wide_character() {
        let spans = |cols: u16, text: &str, query: &str| {
            let mut vt = Vt::new(cols, 3);
            vt.write(text.as_bytes());
            vt.start_search(query);
            finish_search(&mut vt);
            vt.search_spans
                .iter()
                .map(|span| (span.row, span.start, span.end))
                .collect::<Vec<_>>()
        };
        assert_eq!(spans(20, "日本語 ab", "本"), vec![(0, 2, 3)]);
        assert_eq!(spans(20, "日本語 ab", "日本"), vec![(0, 0, 3)]);
        assert_eq!(spans(20, "x😀y", "😀"), vec![(0, 1, 2)]);
        assert_eq!(
            spans(6, "abcd日", "日"),
            vec![(0, 4, 5)],
            "in the last two columns"
        );
        assert_eq!(
            spans(5, "abcd日", "d日"),
            vec![(0, 3, 4), (1, 0, 1)],
            "wrapped to the next row"
        );
        assert_eq!(
            spans(20, "日本語 ab", "語 a"),
            vec![(0, 4, 7)],
            "a narrow end keeps its own cell"
        );
    }

    #[test]
    fn scrollback_retains_five_thousand_styled_lines() {
        for cols in [80, 200] {
            let mut vt = Vt::new(cols, 25);
            for line in 1..=5000 {
                vt.write(
                    format!(
                        "\x1b[1;31m{line:04}\x1b[0m {}\r\n",
                        "x".repeat(cols as usize - 6)
                    )
                    .as_bytes(),
                );
            }
            vt.scroll_viewport(-10_000);
            for first in (1..=5000).step_by(25) {
                let frame = vt.frame();
                for (offset, row) in frame.rows.iter().enumerate() {
                    let text: String = row.iter().map(|c| c.text.as_str()).collect();
                    assert!(
                        text.starts_with(&format!("{:04} ", first + offset)),
                        "{cols} columns: {text:?}"
                    );
                }
                vt.scroll_viewport(25);
            }
        }
    }

    #[test]
    fn vs16_makes_an_emoji_two_cells_wide() {
        let mut vt = Vt::new(10, 2);
        vt.write("\u{270d}\u{fe0f}!\x1bc\u{270d}\u{fe0f}!".as_bytes());
        let f = vt.frame();
        assert!(f.rows[0][0].wide, "also after a reset");
        assert_eq!(f.rows[0][0].text, "\u{270d}\u{fe0f}");
        assert_eq!(f.rows[0][2].text, "!");
    }

    #[test]
    fn synchronized_output_releases_at_its_deadline() {
        let mut vt = Vt::new(20, 3);
        vt.write(b"before");
        vt.write(b"\x1b[?2026h\r\x1b[Kafter");
        let text = |frame: Frame| {
            frame.rows[0]
                .iter()
                .map(|c| c.text.as_str())
                .collect::<String>()
        };
        assert!(text(vt.frame()).starts_with("before"));
        let since = Instant::now() - MAX_HOLD - Duration::from_millis(1);
        vt.shared.held_since = Some(since);
        assert_eq!(vt.render_hold_deadline(), Some(since + MAX_HOLD));
        assert!(text(vt.frame()).starts_with("after"));
        assert_eq!(vt.render_hold_deadline(), None);
    }

    #[test]
    fn synchronized_output_captures_alternate_screen_after_entering() {
        let mut vt = Vt::new(20, 3);
        assert!(!vt.frame().alt_screen);

        vt.write(b"\x1b[?1049h\x1b[41m\x1b[2J\x1b[?2026h");
        let frame = vt.frame();
        assert!(frame.alt_screen);
        assert_eq!(frame.rows[0][0].bg, Some(theme().palette16[1]));
        assert!(vt.render_hold_deadline().is_some());

        vt.write(b"\x1b[?1049l");
        assert!(!vt.alt_screen());
        assert!(vt.frame().alt_screen);
        vt.write(b"\x1b[?2026l");
        assert!(!vt.frame().alt_screen);
    }

    #[test]
    fn synchronized_output_captures_primary_screen_after_leaving() {
        let mut vt = Vt::new(20, 3);
        vt.write(b"shell\x1b[?1049h");
        assert!(vt.frame().alt_screen);

        vt.write(b"\x1b[?1049l\x1b[?2026h");
        let frame = vt.frame();
        assert!(!frame.alt_screen);
        assert_eq!(frame.rows[0][0].text, "s");
        assert!(vt.render_hold_deadline().is_some());

        vt.write(b"\x1b[?1049h");
        assert!(vt.alt_screen());
        assert!(!vt.frame().alt_screen);
        vt.write(b"\x1b[?2026l");
        assert!(vt.frame().alt_screen);
    }

    #[test]
    fn styled_text_reaches_the_frame() {
        let mut vt = Vt::new(20, 3);
        vt.write(b"hi \x1b[1;31mred\x1b[0m\r\n\xe4\xb8\xad!");
        let f = vt.frame();
        assert_eq!(f.rows.len(), 3);
        let first: String = f.rows[0].iter().map(|c| c.text.as_str()).collect();
        assert!(first.starts_with("hi red"), "{first:?}");
        assert!(f.rows[0][3].bold);
        assert_eq!(f.rows[0][3].fg, theme().palette16[1]);
        assert!(f.rows[1][0].wide);
        assert_eq!(f.rows[1][0].text, "中");
        assert_eq!(f.rows[1][1].text, "");
        assert_eq!(f.rows[1][2].text, "!");
        let c = f.cursor.unwrap();
        assert_eq!((c.x, c.y), (3, 1));
    }

    #[test]
    fn a_frame_reads_again_only_the_rows_that_changed() {
        let mut vt = Vt::new(20, 4);
        // The cursor ends on the last row: the row it leaves counts as changed.
        vt.write(b"one\r\ntwo\r\nthree\r\n");
        let before = vt.frame();
        vt.write(b"\x1b[2;1Hchanged");
        let after = vt.frame();
        let same = |y: usize| Rc::ptr_eq(&before.rows[y], &after.rows[y]);
        assert!(same(0) && same(2), "untouched rows aren't read again");
        assert!(!same(1));
        assert!(
            after.rows[1]
                .iter()
                .map(|c| c.text.as_str())
                .collect::<String>()
                .starts_with("changed")
        );
        vt.write(b"\x1b]4;1;rgb:12/34/56\x1b\\");
        let recolored = vt.frame();
        assert!(
            !Rc::ptr_eq(&after.rows[0], &recolored.rows[0]),
            "a palette change reads every row"
        );
    }

    #[test]
    fn resize_queues_a_report_only_when_the_program_requested_it() {
        let mut vt = Vt::new(20, 4);
        vt.resize(30, 5, 9, 18);
        assert!(
            vt.take_replies().is_empty(),
            "a shell receives no resize input"
        );
        vt.write(b"\x1b[?2048h");
        assert_eq!(
            vt.take_replies(),
            b"\x1b[48;5;30;90;270t",
            "enabling reports current geometry before pixel mouse input"
        );
        vt.resize(40, 6, 9, 18);
        assert_eq!(vt.take_replies(), b"\x1b[48;6;40;108;360t");
        assert!(vt.take_replies().is_empty(), "the report is sent only once");
        vt.write(b"\x1b[?2048l");
        vt.resize(50, 7, 9, 18);
        assert!(vt.take_replies().is_empty());
    }

    #[test]
    fn text_that_would_vanish_turns_readable() {
        let (ink, white, dark_red) = (
            Rgb(0x25, 0x27, 0x2c),
            Rgb(0xff, 0xff, 0xff),
            Rgb(0x46, 0x1e, 0x20),
        );
        assert_eq!(readable(ink, white, 1.6), ink);
        assert_ne!(readable(ink, dark_red, 1.6), ink);
        assert_eq!(
            readable(Rgb(0xfa, 0xfa, 0xfa), white, 1.6),
            Rgb(0x1b, 0x1b, 0x1e)
        );
        // Dim text keeps its color.
        assert_eq!(
            readable(Rgb(0x7b, 0x7e, 0x87), white, 1.6),
            Rgb(0x7b, 0x7e, 0x87)
        );
    }

    #[test]
    fn program_colors_are_unchanged_by_default_and_contrast_reloads_live() {
        let mut vt = Vt::new(8, 4);
        let original = theme();
        assert_eq!(original.minimum_contrast, 1.0);
        vt.write(b"\x1b[38;2;215;153;33;48;2;104;157;106m XX  \x1b[0m\r\n\x1b[38;5;178;48;5;72m XX  \x1b[0m\r\n\x1b[33;46m XX  \x1b[0m");
        let expected = [Rgb(215, 153, 33), Rgb(215, 175, 0), original.palette16[3]];
        let before = vt.frame();
        for (row, fg) in before.rows.iter().zip(expected) {
            assert_eq!(row[1].fg, fg);
        }
        vt.set_theme(Theme {
            minimum_contrast: 1.6,
            ..original.clone()
        });
        let adjusted = vt.frame();
        for (i, fg) in expected.iter().enumerate() {
            assert_ne!(adjusted.rows[i][1].fg, *fg);
            assert!(!Rc::ptr_eq(&before.rows[i], &adjusted.rows[i]));
        }
        vt.set_theme(original);
        let restored = vt.frame();
        for (i, fg) in expected.iter().enumerate() {
            assert_eq!(restored.rows[i][1].fg, *fg);
        }
    }

    #[test]
    fn graphics_keep_low_contrast_colors_in_frames() {
        let mut vt = Vt::new(8, 2);
        vt.set_theme(Theme {
            minimum_contrast: 1.6,
            ..theme()
        });
        let fg = Rgb(30, 31, 40);
        for code in (0x2500..=0x259f)
            .chain(0xe0b0..=0xe0d7)
            .chain(0x1fb00..=0x1fbff)
            .chain(0x1cc00..=0x1cebf)
            .chain([0x23fa])
        {
            let ch = char::from_u32(code).unwrap();
            vt.write(format!("\x1b[H\x1b[38;2;30;31;40;48;2;32;33;42m{ch}X").as_bytes());
            let frame = vt.frame();
            assert_eq!(frame.rows[0][0].fg, fg, "{code:x}");
            let text = frame.rows[0].iter().find(|c| c.text == "X").unwrap();
            assert_ne!(text.fg, fg, "ordinary text still gets contrast adjustment");
        }
        for code in [
            0x24ff, 0x25a0, 0xe0af, 0xe0d8, 0x1faff, 0x1fc00, 0x1cbff, 0x1cec0,
        ] {
            assert!(
                !preserves_graphics_color(&char::from_u32(code).unwrap().to_string()),
                "{code:x}"
            );
        }
    }

    #[test]
    fn repeated_clicks_select_words_then_lines() {
        let mut vt = Vt::new(30, 3);
        vt.write(b"hello world\r\nsecond line");
        for (x, expected) in [
            (12.0, None),
            (14.0, Some("hello")),
            (13.0, Some("hello world")),
        ] {
            vt.select(Select::Press, 1, 0, x, 5.0, 10.0, 60.0);
            vt.select(Select::Release, 1, 0, x, 5.0, 10.0, 60.0);
            assert_eq!(vt.selection_text().as_deref(), expected);
        }
        // A nearby cell outside the pixel tolerance starts a new gesture.
        vt.select(Select::Press, 2, 0, 27.0, 5.0, 10.0, 60.0);
        vt.select(Select::Release, 2, 0, 27.0, 5.0, 10.0, 60.0);
        assert_eq!(vt.selection_text(), None);
    }

    #[test]
    fn keys_follow_the_program_modes() {
        let mut vt = Vt::new(20, 3);
        assert_eq!(
            vt.encode_key(GHOSTTY_KEY_A, 0, 0, Some("a"), Some('a')),
            b"a"
        );
        assert_eq!(
            vt.encode_key(GHOSTTY_KEY_C, GHOSTTY_MODS_CTRL as u16, 0, None, Some('c')),
            b"\x03"
        );
        assert_eq!(
            vt.encode_key(GHOSTTY_KEY_ARROW_UP, 0, 0, None, None),
            b"\x1b[A"
        );
        vt.write(b"\x1b[?1h"); // application cursor keys
        assert_eq!(
            vt.encode_key(GHOSTTY_KEY_ARROW_UP, 0, 0, None, None),
            b"\x1bOA"
        );
    }

    #[test]
    fn a_selection_shown_while_dragging_matches_the_rows_it_covers() {
        let mut vt = Vt::new(20, 6);
        vt.write(b"aaaa\r\nbbbb\r\ncccc\r\ndddd\r\neeee\r\n");
        let highlighted = |f: &Frame| {
            f.rows
                .iter()
                .map(|r| {
                    r.iter()
                        .any(|c| c.painted_bg() == Some(theme().selection_bg))
                })
                .collect::<Vec<_>>()
        };
        vt.frame();
        vt.select(Select::Press, 0, 0, 1.0, 5.0, 10.0, 20.0);
        for row in 1..5 {
            vt.select(
                Select::Drag,
                2,
                row,
                25.0,
                row as f32 * 20.0 + 5.0,
                10.0,
                20.0,
            );
            vt.frame();
        }
        vt.select(Select::Drag, 2, 1, 25.0, 25.0, 10.0, 20.0);
        assert_eq!(
            highlighted(&vt.frame()),
            [true, true, false, false, false, false],
            "back up to row 1"
        );
    }

    #[test]
    fn a_drag_ends_under_the_pointer_with_fractional_cells() {
        // At zoom 1.3 a cell is 9.75 px wide: the selection must end where the
        // pointer is, not run ahead of it as x grows.
        let mut vt = Vt::new(80, 2);
        let line: String = (0..80).map(|i| char::from(b'a' + (i % 26) as u8)).collect();
        vt.write(line.as_bytes());
        let cw = 9.75;
        let x = 39.0 * cw + 6.0; // past the middle of column 39
        vt.select(Select::Press, 0, 0, 1.0, 5.0, cw, 40.0);
        vt.select(Select::Drag, 39, 0, x, 5.0, cw, 40.0);
        vt.select(Select::Release, 39, 0, x, 5.0, cw, 40.0);
        assert_eq!(vt.selection_text().as_deref(), Some(&line[..40]));
    }

    #[test]
    fn a_cell_joins_the_drag_only_past_its_middle_with_fractional_cells() {
        // Just before the middle of column 39 (9.75 px cells): 39 stays out. A
        // cell width rounded down to 9 puts the pointer past "the middle" and
        // the highlight flickers between cells as the pointer moves.
        let mut vt = Vt::new(80, 2);
        let line: String = (0..80).map(|i| char::from(b'a' + (i % 26) as u8)).collect();
        vt.write(line.as_bytes());
        let cw = 9.75;
        let x = 39.0 * cw + 4.0;
        vt.select(Select::Press, 0, 0, 1.0, 5.0, cw, 40.0);
        vt.select(Select::Drag, 39, 0, x, 5.0, cw, 40.0);
        vt.select(Select::Release, 39, 0, x, 5.0, cw, 40.0);
        assert_eq!(vt.selection_text().as_deref(), Some(&line[..39]));
    }

    #[test]
    fn mouse_reports_the_cell_under_the_pointer_with_fractional_cells() {
        // Programs that take the mouse (pi, vim) get the pointer's cell. At
        // zoom 1.3 a cell is 11.7 px; rounded to 11 the column ran ahead.
        let mut vt = Vt::new(80, 2);
        vt.write(b"\x1b[?1000h\x1b[?1006h");
        let (cw, ch) = (11.7, 30.0);
        let x = 39.0 * cw + 5.0; // inside column 39 (1-based 40)
        let bytes = vt.encode_mouse(
            GHOSTTY_MOUSE_ACTION_PRESS,
            Some(GHOSTTY_MOUSE_BUTTON_LEFT),
            0,
            x,
            10.0,
            (80, 2, cw, ch),
            false,
        );
        assert_eq!(String::from_utf8_lossy(&bytes), "\x1b[<0;40;1M");
    }

    #[test]
    fn mouse_hover_tracks_only_changed_cells_and_respects_button_mode() {
        let mut vt = Vt::new(80, 2);
        let size = (80, 2, 10.0, 20.0);
        vt.write(b"\x1b[?1003h\x1b[?1006h");
        assert_eq!(
            vt.encode_mouse(GHOSTTY_MOUSE_ACTION_MOTION, None, 0, 15.0, 5.0, size, false),
            b"\x1b[<35;2;1M"
        );
        assert!(
            vt.encode_mouse(GHOSTTY_MOUSE_ACTION_MOTION, None, 0, 16.0, 5.0, size, false)
                .is_empty()
        );
        assert_eq!(
            vt.encode_mouse(GHOSTTY_MOUSE_ACTION_MOTION, None, 0, 25.0, 5.0, size, false),
            b"\x1b[<35;3;1M"
        );
        vt.write(b"\x1b[?1002h");
        assert!(
            vt.encode_mouse(GHOSTTY_MOUSE_ACTION_MOTION, None, 0, 35.0, 5.0, size, false)
                .is_empty()
        );
        assert_eq!(
            vt.encode_mouse(
                GHOSTTY_MOUSE_ACTION_MOTION,
                Some(GHOSTTY_MOUSE_BUTTON_LEFT),
                0,
                35.0,
                5.0,
                size,
                true
            ),
            b"\x1b[<32;4;1M"
        );
        vt.write(b"\x1b[?1003h\x1b[?1016h");
        assert_eq!(
            vt.encode_mouse(GHOSTTY_MOUSE_ACTION_MOTION, None, 0, 15.0, 5.0, size, false),
            b"\x1b[<35;15;5M"
        );
        assert_eq!(
            vt.encode_mouse(GHOSTTY_MOUSE_ACTION_MOTION, None, 0, 16.0, 5.0, size, false),
            b"\x1b[<35;16;5M"
        );
    }

    #[test]
    fn mouse_clicks_do_not_report_same_cell_drags_in_any_cell_encoding() {
        let size = (80, 2, 11.7, 20.0);
        for tracking in [b"\x1b[?1002h".as_slice(), b"\x1b[?1003h"] {
            for format in [
                b"".as_slice(),
                b"\x1b[?1005h",
                b"\x1b[?1006h",
                b"\x1b[?1015h",
            ] {
                let mut vt = Vt::new(80, 2);
                vt.write(tracking);
                vt.write(format);
                let left = Some(GHOSTTY_MOUSE_BUTTON_LEFT);
                for _ in 0..2 {
                    assert!(
                        !vt.encode_mouse(
                            GHOSTTY_MOUSE_ACTION_PRESS,
                            left,
                            0,
                            15.0,
                            5.0,
                            size,
                            true
                        )
                        .is_empty()
                    );
                    assert!(
                        vt.encode_mouse(
                            GHOSTTY_MOUSE_ACTION_MOTION,
                            left,
                            0,
                            15.0,
                            5.0,
                            size,
                            true
                        )
                        .is_empty()
                    );
                    assert!(
                        vt.encode_mouse(
                            GHOSTTY_MOUSE_ACTION_MOTION,
                            left,
                            0,
                            16.0,
                            6.0,
                            size,
                            true
                        )
                        .is_empty()
                    );
                    assert!(
                        !vt.encode_mouse(
                            GHOSTTY_MOUSE_ACTION_RELEASE,
                            left,
                            0,
                            16.0,
                            6.0,
                            size,
                            false
                        )
                        .is_empty()
                    );
                    assert!(
                        vt.encode_mouse(
                            GHOSTTY_MOUSE_ACTION_MOTION,
                            None,
                            0,
                            16.0,
                            6.0,
                            size,
                            false
                        )
                        .is_empty()
                    );
                }
                assert!(
                    !vt.encode_mouse(GHOSTTY_MOUSE_ACTION_PRESS, left, 0, 15.0, 5.0, size, true)
                        .is_empty()
                );
                assert!(
                    !vt.encode_mouse(GHOSTTY_MOUSE_ACTION_MOTION, left, 0, 25.0, 5.0, size, true)
                        .is_empty()
                );
                assert!(
                    vt.encode_mouse(GHOSTTY_MOUSE_ACTION_MOTION, left, 0, 26.0, 6.0, size, true)
                        .is_empty()
                );
                // Another button can report at the same cell; press/release are never filtered.
                let right = Some(GHOSTTY_MOUSE_BUTTON_RIGHT);
                assert!(
                    !vt.encode_mouse(GHOSTTY_MOUSE_ACTION_PRESS, right, 0, 25.0, 5.0, size, true)
                        .is_empty()
                );
                assert!(
                    vt.encode_mouse(GHOSTTY_MOUSE_ACTION_MOTION, right, 0, 26.0, 6.0, size, true)
                        .is_empty()
                );
                assert!(
                    !vt.encode_mouse(GHOSTTY_MOUSE_ACTION_MOTION, left, 0, 26.0, 6.0, size, true)
                        .is_empty()
                );
                assert!(
                    !vt.encode_mouse(
                        GHOSTTY_MOUSE_ACTION_RELEASE,
                        right,
                        0,
                        26.0,
                        6.0,
                        size,
                        true
                    )
                    .is_empty()
                );
            }
        }
    }

    #[test]
    fn button_motion_needs_the_views_press_ownership_gate() {
        let mut vt = Vt::new(80, 2);
        vt.write(b"\x1b[?1002h\x1b[?1006h");
        // Ghostty trusts the event's button even if this pane never saw a press.
        assert_eq!(
            vt.encode_mouse(
                GHOSTTY_MOUSE_ACTION_MOTION,
                Some(GHOSTTY_MOUSE_BUTTON_LEFT),
                0,
                35.0,
                5.0,
                (80, 2, 10.0, 20.0),
                false
            ),
            b"\x1b[<32;4;1M"
        );
    }

    #[test]
    fn select_all_covers_history_and_screen_from_any_viewport() {
        let mut vt = Vt::new(12, 2);
        vt.write("old 日本語\r\nwrapped abcdefghijklmnop\r\nlast".as_bytes());
        for scroll in [0, -100, 1] {
            vt.scroll_viewport(scroll);
            vt.select_all();
            assert_eq!(
                vt.selection_text().as_deref(),
                Some("old 日本語\nwrapped abcdefghijklmnop\nlast")
            );
            vt.clear_selection();
            assert_eq!(vt.selection_text(), None);
        }
    }

    #[test]
    fn select_all_uses_only_the_active_screen() {
        let mut vt = Vt::new(20, 3);
        vt.select_all();
        assert_eq!(vt.selection_text(), None);
        vt.write(b"primary history\r\nprimary screen\x1b[?1049h\x1b[Halt only");
        vt.select_all();
        assert_eq!(vt.selection_text().as_deref(), Some("alt only"));
        vt.write(b"\x1b[?1049l");
        vt.select_all();
        assert_eq!(
            vt.selection_text().as_deref(),
            Some("primary history\nprimary screen")
        );
        vt.select(Select::Press, 0, 0, 2.0, 5.0, 10.0, 60.0);
        assert_eq!(
            vt.selection_text(),
            None,
            "a plain click clears select-all too"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "manual 64 MiB scrollback performance check"]
    fn select_all_large_scrollback() {
        let mut vt = Vt::new(80, 25);
        let bytes = 64usize * 1024 * 1024;
        let lines = usize::MAX;
        unsafe {
            ok(
                ghostty_terminal_set(
                    vt.term,
                    GHOSTTY_TERMINAL_OPT_SCROLLBACK_MAX_BYTES,
                    &bytes as *const _ as *const c_void,
                ),
                "scrollback bytes",
            );
            ok(
                ghostty_terminal_set(
                    vt.term,
                    GHOSTTY_TERMINAL_OPT_SCROLLBACK_MAX_LINES,
                    &lines as *const _ as *const c_void,
                ),
                "scrollback lines",
            );
        }
        let line = format!("{}\r\n", "x".repeat(79));
        for _ in 0..200_000 {
            vt.write(line.as_bytes());
        }
        let memory = || {
            std::fs::read_to_string("/proc/self/status")
                .unwrap()
                .lines()
                .find(|line| line.starts_with("VmRSS:"))
                .unwrap()
                .to_owned()
        };
        let before = memory();
        let started = Instant::now();
        for _ in 0..1000 {
            vt.select_all();
        }
        eprintln!(
            "64 MiB budget, {} rows; 1000 selections: {:?}; RSS before {before}, after {}",
            vt.scrollbar().total,
            started.elapsed(),
            memory()
        );
        let text = vt.selection_text().unwrap();
        assert!(text.starts_with(&"x".repeat(79)));
        assert!(text.trim_end().ends_with(&"x".repeat(79)));
        eprintln!("copy on request: {} bytes", text.len());
    }

    #[test]
    fn dragging_selects_and_copies_text() {
        let mut vt = Vt::new(20, 3);
        vt.write(b"hello world\r\nsecond");
        vt.select(Select::Press, 0, 0, 2.0, 5.0, 10.0, 60.0);
        vt.select(Select::Drag, 4, 0, 46.0, 5.0, 10.0, 60.0);
        vt.select(Select::Release, 4, 0, 46.0, 5.0, 10.0, 60.0);
        assert_eq!(vt.selection_text().as_deref(), Some("hello"));
        vt.clear_selection();
        assert_eq!(vt.selection_text(), None);
    }

    #[test]
    fn kitty_images_are_stored_placed_and_acknowledged() {
        let mut vt = Vt::new(20, 5);
        vt.resize(20, 5, 8, 16);
        // A 1x1 red PNG, transmitted and displayed, asking for a reply.
        vt.write(b"\x1b_Ga=T,f=100,i=7,q=0;iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==\x1b\\");
        let p = vt.placements();
        assert_eq!(p.len(), 1, "{p:?}");
        assert_eq!((p[0].image, p[0].col, p[0].row), (7, 0, 0));
        assert_eq!(p[0].pixel_geometry(9.75, 20.5, 1.0), [0.0, 0.0, 1.0, 1.0]);
        let (w, h, bgra) = vt.image_bgra(7, p[0].source).unwrap();
        assert_eq!((w, h), (1, 1));
        assert_eq!(&bgra[..], &[0, 0, 255, 255]);
        let reply = String::from_utf8(vt.take_replies()).unwrap();
        assert!(reply.contains("i=7") && reply.contains("OK"), "{reply:?}");
    }

    #[test]
    fn kitty_direct_placement_offsets_apply_in_device_pixels() {
        let mut vt = Vt::new(20, 5);
        vt.resize(20, 5, 8, 16);
        vt.write(b"\x1b[2;3H\x1b_Ga=T,f=32,s=1,v=1,i=7,c=1,r=1,X=7,Y=5,C=1;/wAA/w==\x1b\\");
        let p = vt.placements();
        assert_eq!(p.len(), 1, "{p:?}");
        assert_eq!(p[0].pixel_geometry(8.0, 16.0, 1.0), [23.0, 21.0, 1.0, 11.0]);
        assert_eq!(p[0].pixel_geometry(4.0, 8.0, 2.0), [11.5, 10.5, 0.5, 5.5]);

        vt.resize(20, 5, 4, 4);
        let p = vt.placements();
        assert_eq!(p.len(), 1, "{p:?}");
        assert_eq!(p[0].pixel_geometry(4.0, 4.0, 1.0), [11.0, 7.0, 1.0, 1.0]);
    }

    fn virtual_image(vt: &mut Vt, id: u32, placement: u32) {
        use base64::Engine;
        let pixels = base64::engine::general_purpose::STANDARD.encode([255u8, 0, 0].repeat(32));
        vt.write(
            format!("\x1b_Ga=T,U=1,f=24,i={id},p={placement},s=8,v=4,c=8,r=4,q=2;{pixels}\x1b\\")
                .as_bytes(),
        );
    }

    fn placeholder(row: usize, col: usize, high: Option<usize>) -> String {
        let marks = [
            '\u{305}', '\u{30d}', '\u{30e}', '\u{310}', '\u{312}', '\u{33d}', '\u{33e}', '\u{33f}',
        ];
        format!(
            "\u{10eeee}{}{}{}",
            marks[row],
            marks[col],
            high.map(|i| marks[i].to_string()).unwrap_or_default()
        )
    }

    #[test]
    fn kitty_placeholders_resolve_slices_and_scroll_with_their_cells() {
        let mut vt = Vt::new(20, 6);
        vt.resize(20, 6, 8, 8);
        virtual_image(&mut vt, 7, 0);
        vt.write(b"\x1b[38;5;7m");
        for row in 0..4 {
            for col in 0..8 {
                vt.write(placeholder(row, col, None).as_bytes());
            }
            vt.write(b"\r\n");
        }
        let frame = vt.frame();
        assert!(
            frame
                .rows
                .iter()
                .flat_map(|r| r.iter())
                .all(|c| c.text.is_empty())
        );
        // The row slices join into one sprite, so no seams show between rows.
        let p = vt.placements();
        assert_eq!(p.len(), 1, "{p:?}");
        assert_eq!(
            (p[0].image, p[0].col, p[0].row, p[0].width, p[0].height),
            (7, 0, 0, 64, 32)
        );
        assert_eq!(p[0].source, [0, 0, 8, 4]);
        assert_eq!(p[0].pixel_geometry(9.75, 20.5, 2.0), [0.0, 0.0, 78.0, 82.0]);
        vt.write(b"\x1b[6;1H\n\n");
        vt.frame();
        let p = vt.placements();
        assert_eq!(p.len(), 1, "{p:?}");
        assert_eq!((p[0].row, p[0].height, p[0].source), (0, 16, [0, 2, 8, 2]));
    }

    #[test]
    fn kitty_placeholders_support_partial_runs_and_omitted_diacritics() {
        let mut vt = Vt::new(20, 6);
        vt.resize(20, 6, 8, 8);
        virtual_image(&mut vt, 7, 0);
        vt.write(b"\x1b[38;5;7m");
        vt.write(
            format!(
                "{}\u{10eeee}  {}",
                placeholder(2, 3, None),
                placeholder(2, 7, None)
            )
            .as_bytes(),
        );
        let p = vt.placements();
        assert_eq!(p.len(), 2, "{p:?}");
        assert_eq!((p[0].col, p[0].width, p[0].source), (0, 16, [3, 2, 2, 1]));
        assert_eq!((p[1].col, p[1].width, p[1].source), (4, 8, [7, 2, 1, 1]));
    }

    #[test]
    fn kitty_placeholders_decode_ids_before_theme_and_contrast() {
        let mut vt = Vt::new(20, 6);
        vt.resize(20, 6, 8, 8);
        virtual_image(&mut vt, 0x01020304, 0x050607);
        virtual_image(&mut vt, 263, 0);
        let mut theme = vt.theme.clone();
        theme.minimum_contrast = 21.0;
        theme.palette16[7] = Rgb(255, 0, 0);
        vt.set_theme(theme);
        vt.write(b"\x1b[38;2;2;3;4;58;2;5;6;7m");
        vt.write(placeholder(1, 2, Some(1)).as_bytes());
        vt.write(b"\x1b[59;38;2;0;1;7m");
        vt.write(placeholder(3, 4, None).as_bytes());
        vt.frame();
        let p = vt.placements();
        assert_eq!(p.len(), 2, "{p:?}");
        assert_eq!((p[0].image, p[0].source), (0x01020304, [2, 1, 1, 1]));
        assert_eq!((p[1].image, p[1].source), (263, [4, 3, 1, 1]));
    }

    #[test]
    fn kitty_placeholders_without_images_never_draw_text_or_decorations() {
        let mut vt = Vt::new(20, 6);
        vt.write("\x1b[4;9m\u{10eeee}\u{305}\u{30d}".as_bytes());
        let frame = vt.frame();
        let c = &frame.rows[0][0];
        assert!(c.text.is_empty() && c.underline.is_none() && !c.strike);
        assert!(vt.placements().is_empty());
    }

    #[test]
    fn cells_carry_the_underline_style_and_its_color() {
        let mut vt = Vt::new(20, 6);
        // Every way to ask for each style, one cell each.
        let styles = [
            ("4", Some(Underline::Single)),
            ("4:1", Some(Underline::Single)),
            ("21", Some(Underline::Double)),
            ("4:2", Some(Underline::Double)),
            ("4:3", Some(Underline::Curly)),
            ("4:4", Some(Underline::Dotted)),
            ("4:5", Some(Underline::Dashed)),
            ("4:0", None),
        ];
        for (sgr, _) in styles {
            vt.write(format!("\x1b[{sgr}mx\x1b[0m").as_bytes());
        }
        let frame = vt.frame();
        for (x, (sgr, style)) in styles.into_iter().enumerate() {
            assert_eq!(frame.rows[0][x].underline, style, "SGR {sgr}");
            assert_eq!(frame.rows[0][x].underline_color, None, "SGR {sgr}");
        }
        assert_eq!(frame.rows[0][styles.len()].underline, None);

        // The color in both spellings, from the palette, taken back with 59,
        // and without an underline to draw it.
        vt.write(b"\r\n\x1b[38;2;1;2;3m");
        vt.write(b"\x1b[4:3m\x1b[58:2::255:0:0ma\x1b[58;2;0;255;0mb\x1b[58:5:196mc\x1b[58;5;1md\x1b[59me\x1b[24m\x1b[58:2::255:0:0mf\x1b[0m");
        let frame = vt.frame();
        let colors: Vec<_> = frame.rows[1][..6]
            .iter()
            .map(|c| c.underline_color)
            .collect();
        assert_eq!(
            colors,
            [
                Some(Rgb(255, 0, 0)),
                Some(Rgb(0, 255, 0)),
                Some(Rgb(255, 0, 0)),
                Some(theme().palette16[1]),
                None,
                None
            ]
        );
        assert!(
            frame.rows[1][..5]
                .iter()
                .all(|c| c.underline == Some(Underline::Curly) && c.fg == Rgb(1, 2, 3))
        );
        assert_eq!(frame.rows[1][5].underline, None);

        // Reverse video swaps the text's colors, not the underline's.
        vt.write(b"\r\n\x1b[7;4;58:2::9:8:7mr\x1b[0m");
        let c = vt.frame().rows[2][0].clone();
        assert_eq!(
            (c.underline, c.underline_color),
            (Some(Underline::Single), Some(Rgb(9, 8, 7)))
        );
    }

    #[test]
    fn underline_color_set_before_the_underline_appears_with_it() {
        let mut vt = Vt::new(20, 2);
        // 58 first, no underline yet: the color waits on the style, not the order.
        vt.write(b"\x1b[58:5:196ma\x1b[4:2mb\x1b[24mc\x1b[4md\x1b[58:2::1:2:3me\x1b[0m");
        let frame = vt.frame();
        let cells: Vec<_> = frame.rows[0][..5]
            .iter()
            .map(|c| (c.underline, c.underline_color))
            .collect();
        let (red, own) = (Some(Rgb(255, 0, 0)), Some(Rgb(1, 2, 3)));
        assert_eq!(
            cells,
            [
                (None, None),
                (Some(Underline::Double), red),
                (None, None),
                (Some(Underline::Single), red),
                (Some(Underline::Single), own)
            ]
        );
    }

    #[test]
    fn kitty_placeholder_cache_tracks_writes_resize_and_viewport() {
        let mut vt = Vt::new(20, 6);
        vt.resize(20, 6, 8, 8);
        virtual_image(&mut vt, 7, 0);
        vt.write(b"\x1b[38;5;7m");
        vt.write(placeholder(0, 0, None).as_bytes());
        let first = vt.placements();
        assert_eq!(first, vt.placements());
        assert!(vt.placements_cache.borrow().is_some());
        vt.resize(20, 6, 16, 16);
        assert!(vt.placements_cache.borrow().is_none());
        assert_eq!(vt.placements()[0].width, 16);
        vt.write(b"\x1b[6;1H\n\n");
        assert!(vt.placements().is_empty());
        vt.scroll_viewport(-2);
        assert_eq!(vt.placements().len(), 1);
        vt.scroll_to_bottom();
        assert!(vt.placements().is_empty());
        vt.scroll_viewport(-2);
        assert_eq!(vt.placements().len(), 1);
        vt.write(b"\x1b_Ga=d,d=I,i=7,q=2\x1b\\");
        assert!(vt.placements().is_empty());
    }

    #[test]
    fn kitty_placeholders_repeat_enlarged_source_pixels_without_holes() {
        let mut vt = Vt::new(20, 6);
        vt.resize(20, 6, 8, 8);
        vt.write(b"\x1b_Ga=T,U=1,f=24,i=7,s=1,v=1,c=4,r=4,q=2;/wAA\x1b\\\x1b[38;5;7m");
        for row in 0..4 {
            for col in 0..4 {
                vt.write(placeholder(row, col, None).as_bytes());
            }
            vt.write(b"\r\n");
        }
        let placements = vt.placements();
        assert_eq!(placements.len(), 4);
        for p in placements {
            assert_eq!(p.source, [0, 0, 1, 1]);
            assert_eq!((p.width, p.height), (32, 8));
        }
    }

    #[test]
    fn kitty_placeholders_use_the_fixed_layer_below_nonnegative_direct_images() {
        let mut vt = Vt::new(20, 6);
        vt.resize(20, 6, 8, 8);
        virtual_image(&mut vt, 7, 1);
        vt.write(b"\x1b_Ga=p,U=1,i=7,p=1,c=8,r=4,z=10,q=2\x1b\\\x1b[38;5;7m");
        vt.write(placeholder(0, 0, None).as_bytes());
        vt.write(b"\x1b[H\x1b_Ga=T,f=24,i=8,s=1,v=1,z=1,q=2;/wAA\x1b\\");
        let placements = vt.placements();
        assert_eq!(placements.len(), 2);
        assert_eq!((placements[0].image, placements[0].z), (7, -1));
        assert_eq!((placements[1].image, placements[1].z), (8, 1));
    }

    #[test]
    fn kitty_placeholder_diacritics_match_the_vendored_table() {
        assert_eq!(kitty_placeholder_diacritic_index(0x305), Some(0));
        assert_eq!(kitty_placeholder_diacritic_index(0x1d244), Some(296));
        assert_eq!(kitty_placeholder_diacritic_index(0x301), None);
    }

    #[test]
    fn kitty_placeholders_center_images_without_stretching() {
        let mut vt = Vt::new(20, 6);
        vt.resize(20, 6, 8, 20);
        virtual_image(&mut vt, 7, 0);
        vt.write(b"\x1b[38;5;7m");
        vt.write(placeholder(1, 0, None).as_bytes());
        vt.write(placeholder(1, 1, None).as_bytes());
        let p = vt.placements();
        assert_eq!(p.len(), 1, "{p:?}");
        assert_eq!(p[0].source, [0, 0, 2, 2]);
        assert_eq!((p[0].width, p[0].height, p[0].offset), (16, 16, [0, 4]));
    }

    #[test]
    fn links_follow_wrapped_lines() {
        let mut vt = Vt::new(20, 4);
        vt.write(b"go https://example.com/a/long/path ok");
        let hit = vt.link_at(5, 1, found).unwrap();
        assert_eq!(hit.target, "https://example.com/a/long/path");
        assert_eq!(hit.spans, vec![(0, 3, 19), (1, 0, 13)]);
        assert_eq!(vt.link_at(1, 0, found), None);
        assert_eq!(vt.link_at(16, 1, found), None);
    }

    #[test]
    fn links_wrapped_out_of_view_keep_their_whole_text() {
        let mut vt = Vt::new(10, 2);
        vt.write(b"https://example.com/abcdefgh");
        // Three rows of link on a two-row screen: the first scrolled away.
        let hit = vt.link_at(2, 0, found).unwrap();
        assert_eq!(hit.target, "https://example.com/abcdefgh");
        assert_eq!(hit.spans, vec![(0, 0, 9), (1, 0, 7)]);
    }

    #[test]
    fn links_join_lines_a_program_broke() {
        let mut vt = Vt::new(20, 4);
        // Broken by the program, as Claude Code does: a newline, then indentation.
        vt.write(b"  see /tmp/abc/de\r\n  fg/x.png ok");
        let whole = |text: &str, at: usize, _| {
            let range = crate::links::find(text, at)?;
            (&text[range.clone()] == "/tmp/abc/defg/x.png").then_some(range)
        };
        for (col, row) in [(8, 0), (3, 1)] {
            let hit = vt.link_at(col, row, whole).unwrap();
            assert_eq!(hit.target, "/tmp/abc/defg/x.png");
            assert_eq!(hit.spans, vec![(0, 6, 16), (1, 2, 9)]);
        }
        // A word ending the line above stays out of it.
        let mut vt = Vt::new(16, 4);
        vt.write(b"> I think when\r\n  /tmp/abc/de\r\n  fg/x.png ok");
        let hit = vt.link_at(3, 1, whole).unwrap();
        assert_eq!(hit.spans, vec![(1, 2, 12), (2, 2, 9)]);
        assert_eq!(
            vt.link_at(3, 2, whole).unwrap().target,
            "/tmp/abc/defg/x.png"
        );
        let mut vt = Vt::new(20, 4);
        vt.write(b"  see /tmp/abc/de\r\n  fg/x.png ok");
        // What reads as a link on its own line keeps it unless the join is one.
        let unjoined = |text: &str, at: usize, scan| {
            crate::links::find(text, at).filter(|_| scan == LinkScan::Plain)
        };
        assert_eq!(vt.link_at(8, 0, unjoined).unwrap().target, "/tmp/abc/de");
        assert_eq!(vt.link_at(13, 1, whole), None);
    }

    #[test]
    fn a_resolved_join_wins_over_an_unresolved_match() {
        let mut vt = Vt::new(20, 4);
        vt.write(b"  see /tmp/abc/de\r\n  fg/x.png ok");
        let find = |text: &str, at, scan| {
            let range = crate::links::find(text, at)?;
            (scan == LinkScan::Unresolved || &text[range.clone()] == "/tmp/abc/defg/x.png")
                .then_some(range)
        };
        assert_eq!(
            vt.link_at(8, 0, find).unwrap().target,
            "/tmp/abc/defg/x.png"
        );
    }

    #[test]
    fn joined_lines_prefer_the_longest_link() {
        // Broken next to slashes: the first rows name folders that exist.
        let mut vt = Vt::new(15, 4);
        vt.write(b"  /Users/me/ab\r\n  /Workspace/o\r\n  /x.rs end");
        let exists = |text: &str, at: usize, _| {
            let range = crate::links::find(text, at)?;
            [
                "/Users/me/ab",
                "/Users/me/ab/Workspace/o",
                "/Users/me/ab/Workspace/o/x.rs",
            ]
            .contains(&&text[range.clone()])
            .then_some(range)
        };
        for (col, row) in [(4, 0), (4, 1), (3, 2)] {
            assert_eq!(
                vt.link_at(col, row, exists).unwrap().target,
                "/Users/me/ab/Workspace/o/x.rs"
            );
        }
    }

    #[test]
    fn only_rows_reaching_the_edge_join() {
        let exists = |text: &str, at: usize, _| {
            let range = crate::links::find(text, at)?;
            ["src/", "src/vt.rs", "/tmp/ab", "/tmp/ab/cd/x.png"]
                .contains(&&text[range.clone()])
                .then_some(range)
        };
        // A folder an agent lists, its files below: not one path.
        let mut vt = Vt::new(30, 4);
        vt.write(b"src/\r\n  vt.rs");
        assert_eq!(vt.link_at(1, 0, exists), None);
        assert_eq!(vt.link_at(3, 1, exists), None);
        // A blank line ends what a program broke.
        let mut vt = Vt::new(11, 4);
        vt.write(b"see /tmp/ab\r\n\r\n/cd/x.png");
        assert_eq!(vt.link_at(6, 0, exists).unwrap().target, "/tmp/ab");
    }

    #[test]
    fn joined_lines_tell_find() {
        let mut vt = Vt::new(26, 4);
        vt.write(b"Visit https://example.com\r\n  and then run it");
        // Glued, the URL would take in the word below it.
        assert_eq!(
            vt.link_at(3, 1, found).unwrap().target,
            "https://example.comand"
        );
        let unjoined = |text: &str, at: usize, scan| {
            crate::links::find(text, at).filter(|_| scan == LinkScan::Plain)
        };
        assert_eq!(vt.link_at(3, 1, unjoined), None);
        assert_eq!(
            vt.link_at(8, 0, unjoined).unwrap().target,
            "https://example.com"
        );
    }

    #[test]
    fn find_last_sees_the_link_returned() {
        let mut vt = Vt::new(6, 4);
        vt.write(b"  xx/a\r\n  b");
        let seen = std::cell::RefCell::new(String::new());
        // Joined, a shorter link than the row's own: the row's wins.
        let find = |text: &str, at: usize, scan| {
            let range = if scan == LinkScan::Joined {
                at..at + 1
            } else {
                crate::links::word(text, at)?
            };
            *seen.borrow_mut() = text[range.clone()].to_owned();
            Some(range)
        };
        assert_eq!(vt.link_at(3, 0, find).unwrap().target, "xx/a");
        assert_eq!(*seen.borrow(), "xx/a");
    }

    #[test]
    fn joins_that_leave_the_word_alone_skip_find() {
        let mut vt = Vt::new(13, 4);
        vt.write(b"one two three\r\nfour five six\r\nseven");
        let mut calls = Vec::new();
        assert_eq!(
            vt.link_at(6, 1, |_: &str, _, scan| {
                calls.push(scan);
                None
            }),
            None
        );
        assert_eq!(calls, [LinkScan::Plain, LinkScan::Unresolved]);
    }

    fn found(text: &str, at: usize, _: LinkScan) -> Option<std::ops::Range<usize>> {
        crate::links::find(text, at)
    }

    #[test]
    fn marked_links_open_their_uri() {
        let mut vt = Vt::new(30, 2);
        vt.write(b"see \x1b]8;;https://herdr.dev\x1b\\the docs\x1b]8;;\x1b\\ now");
        let hit = vt.link_at(6, 0, found).unwrap();
        assert_eq!(hit.target, "https://herdr.dev");
        assert_eq!(hit.spans, vec![(0, 4, 11)]);
        assert_eq!(vt.link_at(13, 0, found), None);
    }

    #[test]
    fn osc52_writes_are_decoded_and_bounded() {
        use base64::Engine;
        let mut vt = Vt::new(80, 24);
        vt.write(b"\x1b]52;c;aGVs");
        assert_eq!(vt.take_clipboard(), [None, None]);
        vt.write(b"bG8=\x07");
        assert_eq!(vt.take_clipboard(), [Some("hello".into()), None]);
        vt.write(b"\x1b]52;c;8J+YgA==\x1b\\");
        assert_eq!(vt.take_clipboard(), [Some("😀".into()), None]);
        for selector in b"01234567" {
            vt.write(format!("\x1b]52;{};aGk=\x07", *selector as char).as_bytes());
            assert_eq!(vt.take_clipboard(), [Some("hi".into()), None]);
        }
        vt.write(b"\x1b]52;p;aGk=\x07");
        let expected = if cfg!(target_os = "linux") {
            Some("hi".into())
        } else {
            None
        };
        assert_eq!(vt.take_clipboard(), [None, expected]);
        for sequence in [
            b"\x1b]52;c;?\x07".as_slice(),
            b"\x1b]52;c;%%%\x07",
            b"\x1b]52;c;/w==\x07",
            b"\x1b]52;s;aGk=\x07",
        ] {
            vt.write(sequence);
            assert_eq!(vt.take_clipboard(), [None, None]);
            assert!(vt.take_replies().is_empty());
        }
        let limit =
            base64::engine::general_purpose::STANDARD.encode(vec![b'x'; MAX_CLIPBOARD_BYTES]);
        vt.write(format!("\x1b]52;c;{limit}\x07").as_bytes());
        assert_eq!(
            vt.take_clipboard()[0].as_ref().map(String::len),
            Some(MAX_CLIPBOARD_BYTES)
        );
        let huge =
            base64::engine::general_purpose::STANDARD.encode(vec![b'x'; MAX_CLIPBOARD_BYTES + 1]);
        vt.write(format!("\x1b]52;c;{huge}\x07").as_bytes());
        assert_eq!(vt.take_clipboard(), [None, None]);
        vt.write(b"\x1b]52;c;b2s=\x07");
        assert_eq!(vt.take_clipboard(), [Some("ok".into()), None]);
        vt.allow_clipboard_write(false);
        vt.write(b"\x1b]52;c;aGk=\x07");
        assert_eq!(vt.take_clipboard(), [None, None]);
        vt.allow_clipboard_write(true);
        vt.write(b"\x1b]52;c;YQ==\x07\x1b]52;c;Yg==\x07");
        assert_eq!(vt.take_clipboard(), [Some("b".into()), None]);
        vt.write(b"\x1b]52;c;YQ==\x07\x1b]52;c;\x07");
        assert_eq!(vt.take_clipboard(), [Some(String::new()), None]);
        vt.write(b"\x1b]52;p;\x1b\\");
        let expected = if cfg!(target_os = "linux") {
            Some(String::new())
        } else {
            None
        };
        assert_eq!(vt.take_clipboard(), [None, expected]);
    }

    #[test]
    fn title_is_reported_once() {
        let mut vt = Vt::new(20, 3);
        vt.write(b"\x1b]2;hello\x07");
        assert_eq!(vt.take_title().as_deref(), Some("hello"));
        assert_eq!(vt.take_title(), None);
    }

    #[test]
    fn absolute_scroll_refreshes_search_highlights_across_pages() {
        let mut vt = Vt::new(80, 24);
        vt.write(b"ONLY TOP NEEDLE\r\n");
        for line in 1..=2000 {
            vt.write(format!("nonmatching line {line}\r\n").as_bytes());
        }
        vt.start_search("NEEDLE");
        finish_search(&mut vt);
        assert_eq!(vt.search_progress().total, 1);
        assert!(vt.search_spans.is_empty());

        vt.scroll_to_row(0);
        assert_eq!(vt.search_spans.len(), 1);
        assert_eq!(vt.search_spans[0].row, 0);
        for row in [500, 1000, 1500] {
            vt.scroll_to_row(row);
            assert!(vt.search_spans.is_empty(), "stale highlights at row {row}");
            vt.scroll_to_top();
            assert_eq!(
                vt.search_spans.len(),
                1,
                "missing top highlight after row {row}"
            );
            assert_eq!(vt.search_spans[0].row, 0);
        }
    }

    #[test]
    fn scroll_to_top_reaches_the_oldest_line_and_bottom_returns() {
        let mut vt = Vt::new(20, 5);
        for line in 1..=50 {
            vt.write(format!("{line:04}\r\n").as_bytes());
        }
        let visible = |vt: &mut Vt| -> Vec<String> {
            vt.frame()
                .rows
                .iter()
                .map(|row| row.iter().map(|c| c.text.as_str()).collect::<String>())
                .collect()
        };
        vt.scroll_to_top();
        let top = visible(&mut vt);
        assert!(top[0].starts_with("0001"), "{top:?}");
        vt.scroll_to_bottom();
        let bottom = visible(&mut vt);
        assert!(
            bottom.iter().any(|row| row.starts_with("0050")),
            "{bottom:?}"
        );
    }
}
