//! A pane showing one core terminal: bytes in from the core, frames drawn
//! with GPUI, keys and mouse encoded by libghostty-vt and sent back.

mod drag_paths;

use crate::application_scroll::ApplicationScroll;
use crate::hc::{Core, Stream};
use crate::smooth_scroll::{SmoothScroll, ScrollOwner, scroll_owner};
use crate::vt::{self, CursorShape, Rgb, Select, Vt};
use ghostty_sys::*;
use gpui::prelude::FluentBuilder as _;
use gpui::*;
use gpui_base::input::{Input, InputEditorStyle, InputEvent, InputState};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use std::collections::HashMap;
use std::future::Future;
use std::task::Poll;
use crate::links;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

const OUTPUT_TIME_PER_TURN: Duration = Duration::from_millis(6);

fn output_turn(
    first: Stream,
    rx: &async_channel::Receiver<Stream>,
    budget: Duration,
) -> impl Iterator<Item = Stream> + '_ {
    let deadline = Instant::now() + budget;
    let mut first = Some(first);
    let mut ended = false;
    std::iter::from_fn(move || {
        let item = if let Some(first) = first.take() {
            first
        } else {
            // Released cores send frames of at most 16 KiB; a turn can overshoot by one frame.
            if ended || Instant::now() >= deadline { return None; }
            rx.try_recv().ok()?
        };
        ended = matches!(item, Stream::Closed(_) | Stream::Lost);
        Some(item)
    })
}

fn pad() -> (f32, f32) {
    let p = crate::settings::get().terminal_padding;
    let zoom = crate::settings::zoom();
    (p[0] * zoom, p[1] * zoom)
}

pub(crate) fn grid_size(bounds: Size<Pixels>, cell: Size<Pixels>) -> (u16, u16) {
    let (px_, py_) = pad();
    let cols = ((f32::from(bounds.width) - 2.0 * px_) / f32::from(cell.width)).floor().max(2.0) as u16;
    let rows = ((f32::from(bounds.height) - 2.0 * py_) / f32::from(cell.height)).floor().max(1.0) as u16;
    (cols, rows)
}

pub fn hsla(c: Rgb) -> Hsla {
    Rgba { r: c.0 as f32 / 255.0, g: c.1 as f32 / 255.0, b: c.2 as f32 / 255.0, a: 1.0 }.into()
}

#[derive(Clone, Debug, PartialEq)]
enum LinkTarget {
    External(links::Click),
    Terminal(String),
}

#[derive(Clone, Debug, PartialEq)]
struct LinkQuery {
    cwd: Option<PathBuf>,
    paths: Vec<String>,
}

impl LinkQuery {
    fn resolve(&self, current: impl Fn() -> bool) -> HashMap<String, links::Resolved> {
        self.paths.iter().take_while(|_| current()).map(|path| (path.clone(), links::resolve(path, self.cwd.as_deref(), false))).collect()
    }
}

#[derive(Default)]
struct LinkCache {
    query: Option<LinkQuery>,
    resolved: Option<HashMap<String, links::Resolved>>,
}

impl LinkCache {
    fn request(&mut self, query: Option<LinkQuery>) -> bool {
        if self.query == query { return false; }
        self.query = query;
        self.resolved = None;
        true
    }

    fn complete(&mut self, query: &LinkQuery, resolved: HashMap<String, links::Resolved>) -> bool {
        if self.query.as_ref() != Some(query) { return false; }
        self.resolved = Some(resolved);
        true
    }
}

pub enum TerminalEvent {
    Peek(String),
    Link(links::Click),
    TitleChanged,
    SelectionChanged,
    /// History scroll position changed enough for mods that watch `panes().scroll`.
    ScrollChanged,
    /// The program ended.
    Ended,
    /// Right-click where the program doesn't take the mouse: the pane menu.
    ContextMenu(Point<Pixels>),
    /// Something the person asked for failed: an error toast.
    Notice { title: String, body: String },
}

/// Rows of scrollback history as Ghostty's scrollbar reports them. `from_bottom`
/// is 0 when the viewport is at (or past) the end; absent on the alternate screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScrollMetrics {
    pub total: u64,
    pub offset: u64,
    pub len: u64,
    pub from_bottom: u64,
}

impl ScrollMetrics {
    pub fn json(self) -> Value {
        json!({
            "total": self.total,
            "offset": self.offset,
            "len": self.len,
            "from_bottom": self.from_bottom,
        })
    }
}

fn scroll_state_changed(previous: Option<u64>, current: Option<u64>) -> bool {
    previous.map(|n| n > 0) != current.map(|n| n > 0)
}

#[derive(Default)]
struct ProgramPadding {
    /// The chosen cell background, or no dominant color.
    choice: Option<Option<Rgb>>,
    background: Option<Rgb>,
}

/// What the canvas closures need, shared outside the entity so prepaint can resize.
struct Grid {
    padding: Option<ProgramPadding>,
    vt: Vt,
    fitted: (u16, u16),
    size_control: bool,
    leads: Option<bool>,
    core: Arc<Core>,
    channel: Option<u32>,
    attach_ready: bool,
    fit_ready: Option<async_channel::Sender<()>>,
    cell: Size<Pixels>,
    /// The window's scale factor, from the last prepaint. Programs see cells,
    /// images and pixel mouse reports in device pixels, as in Ghostty.
    scale: f32,
    /// The cell in device pixels the local screen was sized with.
    vt_cell: (u32, u32),
    /// The colors and device-pixel cell size the core was last told.
    told_display: Option<DisplayFacts>,
    /// Top-left of the cell grid in window coordinates, from the last paint.
    origin: Point<Pixels>,
    buttons_down: Vec<MouseButton>,
    /// Kitty images uploaded for drawing, by (image, generation, source rect).
    images: HashMap<(u32, u64, [u32; 4]), Arc<RenderImage>>,
    /// Where the pointer is over the pane.
    hover: Option<Point<Pixels>>,
    /// The link under the pointer to underline: (row, first column, last column).
    link_spans: vt::Spans,
    /// Text an input method is still composing ("nihao" before "\u{4f60}\u{597d}"),
    /// drawn at the cursor; the program sees only the finished text.
    marked: Option<String>,
    /// The cursor's cell in window coordinates, from the last paint: where the
    /// input method puts its candidate window.
    cursor_at: Option<Bounds<Pixels>>,
    application_scroll: ApplicationScroll<ApplicationRow>,
    application_rows: Vec<ApplicationRow>,
    application_epoch: Instant,
    history_scroll: Option<HistoryScroll>,
    scroll_offset: f32,
    /// The scroll thumb's grabbable lane from the last paint, in window
    /// coordinates (wider than the few px drawn).
    thumb: Option<Bounds<Pixels>>,
    track: Option<Bounds<Pixels>>,
    /// Each row's drawing, kept while the row is the same `Rc`, wherever it moved.
    painted: Vec<PaintedRow>,
    /// Font size, cell size, cell font, bold weight, loaded fonts, `font_ligatures`, and `terminal_rtl` used to draw.
    painted_with: (u32, Size<Pixels>, Font, u16, u64, bool, bool),
}

pub struct TerminalView {
    pub address: String,
    pub title: String,
    pub ended: Option<String>,
    /// The core connection dropped; waiting to reattach.
    pub lost: bool,
    /// A left-button selection drag is in progress.
    selecting: bool,
    /// That drag began with Shift+click on a selection: it moves the selection's end.
    extending: bool,
    published_selection: Option<vt::SelectionPositions>,
    /// A scroll thumb drag is: the px into the thumb it was grabbed at.
    scrollbar_grab: Option<f32>,
    selection_pointer: Point<Pixels>,
    selection_scroll: Option<Task<()>>,
    /// The terminal's folder, for links to relative paths.
    pub cwd: Option<PathBuf>,
    pub link_handlers: Rc<RefCell<links::Handlers>>,
    /// The link under the pointer while the link modifier is held.
    link: Option<LinkTarget>,
    link_cache: LinkCache,
    link_generation: Arc<AtomicU64>,
    link_resolver: Option<Task<()>>,
    link_click_resolver: Option<Task<()>>,
    /// Right-clicks go to the program when it takes the mouse (Shift: the menu).
    pub right_click_to_program: bool,
    /// Files on their way to this terminal's machine for over a second: what
    /// the pane says meanwhile, by send.
    sending: Vec<(u64, &'static str)>,
    grid: Rc<RefCell<Grid>>,
    focus: FocusHandle,
    was_focused: bool,
    focus_seen: bool,
    pending_focus: bool,
    /// The window frame this terminal was last put on screen in (`FRAME`).
    shown_in: Cell<u64>,
    /// When the person last typed or sent an active pointer event here.
    typed_at: Cell<Option<Instant>>,
    /// Scrolled this gesture, in lines, toward the next whole one.
    scrolled: Point<f32>,
    /// Search UI and query belong to this terminal view, not the window. Each
    /// terminal in a tab therefore keeps its own query and match position.
    search_open: bool,
    /// Restore the last keyboard target when returning to this pane.
    search_keys: bool,
    search_query: String,
    search_input: Option<Entity<InputState>>,
    pending_search_nav: Option<bool>,
    search_task: Option<Task<()>>,
    attach_deadline: Instant,
    /// Last observed distance; output only publishes transitions to/from the end.
    published_from_bottom: Option<u64>,
    _render_hold: Option<(Instant, Task<()>)>,
    _reader: Option<Task<()>>,
}

thread_local! {
    /// Terminals with output waiting for the next tick of the output clock.
    static OUTPUT_CLOCK: RefCell<Vec<WeakEntity<TerminalView>>> = const { RefCell::new(Vec::new()) };
}

/// The window's frame number, counted where the window renders.
static FRAME: AtomicU64 = AtomicU64::new(0);

pub fn next_frame() {
    FRAME.fetch_add(1, Ordering::Relaxed);
}

pub fn flush_output_clock(cx: &mut gpui::App) {
    for view in OUTPUT_CLOCK.with(|c| std::mem::take(&mut *c.borrow_mut())) {
        let _ = view.update(cx, |_, cx| cx.notify());
    }
}

impl EventEmitter<TerminalEvent> for TerminalView {}

#[derive(Clone, Copy, PartialEq, Eq)]
struct DisplayFacts {
    fg: Rgb,
    bg: Rgb,
    cursor: Rgb,
    /// In device pixels, what the core reports to programs (CSI 14t, 16t).
    cell: (u32, u32),
}

/// Only send changed facts; a theme switch need not change the cell size.
fn display_update(told: &mut Option<DisplayFacts>, theme: &vt::Theme, cell: (u32, u32)) -> Option<serde_json::Value> {
    let facts = DisplayFacts { fg: theme.fg, bg: theme.bg, cursor: theme.cursor, cell };
    if *told == Some(facts) {
        return None;
    }
    *told = Some(facts);
    let hex = |c: Rgb| format!("#{:02x}{:02x}{:02x}", c.0, c.1, c.2);
    Some(json!({"fg": hex(facts.fg), "bg": hex(facts.bg), "cursor": hex(facts.cursor), "cell": [cell.0, cell.1]}))
}

pub fn initial_display(window: &Window) -> serde_json::Value {
    display_update(&mut None, &vt::theme(), device_cell(cell_size(window), window.scale_factor())).unwrap()
}

#[derive(Clone)]
struct ApplicationRow(Rc<Vec<vt::Cell>>);

fn blank_application_cell(c: &vt::Cell) -> bool {
    c.underline.is_none() && !c.strike && c.text.chars().all(char::is_whitespace)
}

fn same_application_cell(a: &vt::Cell, b: &vt::Cell) -> bool {
    a.painted_bg() == b.painted_bg() && ((blank_application_cell(a) && blank_application_cell(b)) || a == b)
}

impl PartialEq for ApplicationRow {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0) || (self.0.len() == other.0.len()
            && self.0.iter().zip(other.0.iter()).all(|(a, b)| same_application_cell(a, b)))
    }
}

fn application_overlay_row(base: &ApplicationRow, current: &ApplicationRow) -> bool {
    base.0.len() == current.0.len() && base.0.iter().zip(current.0.iter())
        .all(|(old, new)| same_application_cell(old, new) || (new.bg.is_some() && new.bg != old.bg))
}

/// When `covered` can be `text` under a small overlay, return `row` with the
/// overlay's cells blank, and whether the text around it proves the match.
fn uncover_application_row(covered: &ApplicationRow, text: &ApplicationRow, row: &ApplicationRow) -> Option<(ApplicationRow, bool)> {
    let (covered, text) = (&covered.0, &text.0);
    if covered.len() != text.len() || covered.len() != row.0.len() { return None; }
    let over: Vec<usize> = (0..covered.len()).filter(|&x| !same_application_cell(&covered[x], &text[x])).collect();
    if over.is_empty() || over.len() * 2 > covered.len() { return None; }
    let sure = if over.iter().all(|&x| covered[x].bg.is_some() && covered[x].bg != text[x].bg) {
        text.iter().any(|c| !blank_application_cell(c))
    } else {
        // Without a background, accept one label-sized span and ask for more text.
        if over.len() < 5 || over.windows(2).any(|w| w[1] - w[0] > OVERLAY_GAP + 1) { return None; }
        let span = over[0]..=over[over.len() - 1];
        (0..text.len()).filter(|x| !span.contains(x) && text[*x].text.chars().any(char::is_alphanumeric)).count() >= 3
    };
    let mut cells = (*row.0).clone();
    for x in over {
        if cells[x].bg.is_some() && cells[x].bg != text[x].bg || cells[x] == covered[x] {
            cells[x] = vt::Cell { bg: text[x].bg, ..Default::default() };
        }
    }
    Some((ApplicationRow(Rc::new(cells)), sure))
}

/// Blank cells allowed between the words of one overlay.
const OVERLAY_GAP: usize = 2;

/// Columns that stay put beside scrolling text must not decide which rows moved.
/// Blank them in the rows used to follow the text; painting draws them fixed.
fn hide_fixed_columns(rows: &mut [ApplicationRow]) {
    hide_application_side_panel(rows);
    hide_application_scrollbar(rows);
}

/// A side panel on the right has its own background from the same column to
/// the edge in every row of the screen.
fn hide_application_side_panel(rows: &mut [ApplicationRow]) {
    const MIN_COLUMNS: usize = 10;
    let start = |row: &ApplicationRow| {
        let bg = row.0.last()?.bg?;
        let start = row.0.iter().rposition(|c| c.bg != Some(bg))? + 1;
        Some((start, row.0.len(), bg))
    };
    let Some(panel) = rows.first().and_then(start) else { return };
    let (from, columns, bg) = panel;
    if columns - from < MIN_COLUMNS || (columns - from) * 5 > columns * 2
        || rows.iter().any(|row| start(row) != Some(panel)) { return; }
    for row in rows {
        if row.0[from..].iter().all(blank_application_cell) { continue; }
        let mut cells = (*row.0).clone();
        cells[from..].fill(vt::Cell { bg: Some(bg), ..Default::default() });
        row.0 = Rc::new(cells);
    }
}

/// A scrollbar in the last column stays put while the text beside it moves.
/// Blank it in the rows used to follow the text; painting then draws it fixed.
/// A plain border has one style; a scrollbar has a track and a thumb.
fn hide_application_scrollbar(rows: &mut [ApplicationRow]) {
    const MIN_ROWS: usize = 5;
    let bar = |row: &ApplicationRow| row.0.last()
        .filter(|c| matches!(c.text.as_str(), "│" | "┃" | "║" | "█" | "▐" | "▌" | "▕" | "▏" | "┆" | "┊" | "░" | "▒" | "▓" | "╻" | "╹" | "╽" | "╿")).cloned();
    let mut start = 0;
    while start < rows.len() {
        let Some(first) = bar(&rows[start]) else { start += 1; continue };
        let mut end = start + 1;
        let mut styles = false;
        while let Some(cell) = rows.get(end).and_then(bar) {
            styles |= cell != first;
            end += 1;
        }
        if styles && end - start >= MIN_ROWS {
            for row in &mut rows[start..end] {
                let mut cells = (*row.0).clone();
                if let Some(last) = cells.last_mut() { *last = vt::Cell { bg: last.bg, ..Default::default() }; }
                row.0 = Rc::new(cells);
            }
        }
        start = end;
    }
}

fn application_row_anchor(row: &ApplicationRow) -> Option<u64> {
    use std::hash::{Hash, Hasher};
    let row = &row.0;
    if !row.iter().any(|c| c.text.chars().any(|ch| !ch.is_whitespace())) { return None; }
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for cell in row.iter() {
        if blank_application_cell(cell) { "".hash(&mut hasher); } else { cell.text.hash(&mut hasher); }
    }
    Some(hasher.finish())
}

struct HistoryScroll {
    controller: SmoothScroll,
    epoch: Instant,
    metrics: (u32, u32),
}

impl Grid {
    fn cancel_smooth_scroll(&mut self) {
        self.history_scroll = None;
        self.origin.y -= px(self.scroll_offset);
        self.scroll_offset = 0.0;
    }

    /// Follow Ghostty's real viewport when output, keys or other actions move
    /// it. While reading history, output moves the live bottom, not the text
    /// under the reader. No child input or terminal resize is involved.
    fn sync_smooth_scroll(&mut self) -> bool {
        if !crate::settings::get().smooth_scrolling
            || scroll_owner(self.vt.mouse_tracking(), self.vt.alt_screen()) != ScrollOwner::NativeHistory
            || self.vt.render_held() || self.vt.has_image_placements() {
            self.cancel_smooth_scroll();
            return false;
        }
        let metrics = self.vt.scroll_metrics();
        if let Some(history) = &mut self.history_scroll {
            if history.metrics != metrics {
                if metrics.0 >= history.metrics.0 && metrics.1 >= history.metrics.1 {
                    history.controller.output_appended(metrics.0, metrics.1 - history.metrics.1);
                } else {
                    history.controller.set_extent(metrics.0);
                    history.controller.jump_to(metrics.1 as f64);
                }
                history.metrics = metrics;
            }
        } else {
            let mut controller = SmoothScroll::new(metrics.0, true);
            controller.jump_to(metrics.1 as f64);
            self.history_scroll = Some(HistoryScroll { controller, epoch: Instant::now(), metrics });
        }
        true
    }

    fn stop_scroll_animation(&mut self) {
        let Some(history) = &mut self.history_scroll else { return };
        let metrics = self.vt.scroll_metrics();
        let shown = metrics.1 as f64 + self.scroll_offset as f64 / f32::from(self.cell.height) as f64;
        history.controller.jump_to(shown);
        history.metrics = metrics;
    }

    // Advance before publishing scroll state and resolving hovered links.
    fn advance_history(&mut self, window: &Window, cx: &App) {
        if self.history_scroll.is_none() || !self.sync_smooth_scroll() { return; }
        let history = self.history_scroll.as_mut().unwrap();
        history.controller.set_animate_wheel(!cx.reduce_motion());
        let active = history.controller.advance(history.epoch.elapsed());
        if active { window.request_animation_frame(); }
        let Some(p) = history.controller.presentation(f32::from(self.cell.height) as f64) else { return };
        if p.anchor_rows_above_bottom != history.metrics.1 {
            self.vt.scroll_to_position(p.anchor_rows_above_bottom);
            history.metrics = self.vt.scroll_metrics();
        }
        if !active && !p.needs_bottom_guard_row {
            self.cancel_smooth_scroll();
            return;
        }
        self.origin.y -= px(self.scroll_offset);
        self.scroll_offset = p.translate_y_px as f32;
        self.origin.y += px(self.scroll_offset);
    }

    fn ready_to_attach(&mut self) {
        self.attach_ready = true;
        if let Some(ready) = self.fit_ready.take() {
            let _ = ready.try_send(());
        }
    }

    fn refresh_theme(&mut self, theme: &vt::Theme, cell: (u32, u32), preference: Option<(u16, u16)>) {
        self.vt.set_theme(theme.clone());
        if let Some(chan) = self.channel {
            let mut facts = display_update(&mut self.told_display, theme, cell);
            if let Some((cols, rows)) = preference {
                facts.get_or_insert_with(|| json!({}))["size"] = json!({"cols": cols, "rows": rows});
            }
            if let Some(facts) = facts {
                self.core.facts(chan, &facts);
            }
        }
    }

    /// Resolve the color from the resized frame that this canvas will paint.
    fn frame_for_padding(&mut self) -> Option<vt::Frame> {
        let padding = self.padding.as_mut()?;
        if padding.background.is_none() && !self.vt.might_render_alt() {
            return None;
        }
        let frame = self.vt.frame();
        padding.choice = frame.alt_screen.then(|| padding_background(&frame, padding.choice)).flatten();
        padding.background = match padding.choice {
            Some(Some(color)) => Some(color),
            Some(None) if frame.bg != vt::theme().bg && crate::settings::get().terminal_opacity == 1. => Some(frame.bg),
            _ => None,
        };
        Some(frame)
    }

    fn fit(&mut self, cols: u16, rows: u16, cell: Size<Pixels>, scale: f32) {
        self.cell = cell;
        self.scale = scale;
        let changed = self.fitted != (cols, rows);
        self.fitted = (cols, rows);
        let dev = device_cell(cell, scale);
        self.refresh_theme(&vt::theme(), dev, (self.size_control && changed).then_some(self.fitted));
        self.ready_to_attach();
        if self.size_control {
            if dev != self.vt_cell {
                self.cancel_smooth_scroll();
                self.application_scroll.reset();
                self.vt.set_cell_size(dev.0, dev.1);
                self.vt_cell = dev;
            }
        } else if self.resize_vt(cols, rows) {
            self.request_fit();
            if let Some(ch) = self.channel {
                self.core.automatic_input(ch, &self.vt.take_replies());
            }
        }
    }

    fn resize_vt(&mut self, cols: u16, rows: u16) -> bool {
        let dev = device_cell(self.cell, self.scale);
        if (cols, rows) == (self.vt.cols, self.vt.rows) && dev == self.vt_cell {
            return false;
        }
        self.vt_cell = dev;
        self.cancel_smooth_scroll();
        self.application_scroll.reset();
        self.vt.resize(cols, rows, dev.0, dev.1);
        true
    }

    fn show_fit(&self) -> bool {
        self.leads == Some(false) && (self.vt.cols, self.vt.rows) != self.fitted
    }

    fn request_fit(&self) {
        if let Some(ch) = self.channel {
            let (cols, rows) = self.fitted;
            self.core.resize(ch, cols, rows);
        }
    }
}

/// A cell in device pixels.
fn device_cell(cell: Size<Pixels>, scale: f32) -> (u32, u32) {
    let px = |v: Pixels| (f32::from(v) * scale).round().max(1.0) as u32;
    (px(cell.width), px(cell.height))
}

// Held-button events belong to the pane that received the press.
fn track_mouse_button(buttons: &mut Vec<MouseButton>, action: GhosttyMouseAction, button: Option<MouseButton>) -> bool {
    if let Some(button) = button {
        if action == GHOSTTY_MOUSE_ACTION_PRESS {
            if !buttons.contains(&button) {
                buttons.push(button);
            }
        } else if !buttons.contains(&button) {
            return false;
        } else if action == GHOSTTY_MOUSE_ACTION_RELEASE {
            buttons.retain(|b| *b != button);
        }
    }
    true
}

impl TerminalView {
    #[cfg(test)]
    fn attach(core: Arc<Core>, address: String, size_hint: (u16, u16), cx: &mut Context<Self>) -> Self {
        Self::attach_with_mode(core, address, size_hint, true, cx)
    }

    /// Waits for pane layout before replay, bounded so an unpainted view still attaches.
    pub fn attach_with_mode(core: Arc<Core>, address: String, size_hint: (u16, u16), resumed: bool, cx: &mut Context<Self>) -> Self {
        let attach_deadline = cx.background_executor().now() + Duration::from_millis(100);
        let mut view = TerminalView {
            address: address.clone(),
            title: address.clone(),
            ended: None,
            lost: false,
            selecting: false,
            extending: false,
            published_selection: None,
            scrollbar_grab: None,
            selection_pointer: Point::default(),
            selection_scroll: None,
            cwd: None,
            link_handlers: Rc::default(),
            link: None,
            link_cache: LinkCache::default(),
            link_generation: Arc::new(AtomicU64::new(0)),
            link_resolver: None,
            link_click_resolver: None,
            right_click_to_program: false,
            sending: Vec::new(),
            grid: Rc::new(RefCell::new(Grid {
                padding: None,
                vt: Vt::new(size_hint.0.max(2), size_hint.1.max(1)),
                fitted: (size_hint.0.max(2), size_hint.1.max(1)),
                size_control: core.supports_size_control(),
                leads: None,
                core: core.clone(),
                channel: None,
                attach_ready: false,
                fit_ready: None,
                cell: size(px(9.0), px(18.0)),
                scale: 1.0,
                vt_cell: (9, 18),
                told_display: None,
                origin: Point::default(),
                buttons_down: Vec::new(),
                images: HashMap::new(),
                hover: None,
                link_spans: Vec::new(),
                marked: None,
                cursor_at: None,
                application_scroll: ApplicationScroll::default(),
                application_rows: Vec::new(),
                application_epoch: Instant::now(),
                history_scroll: None,
                scroll_offset: 0.0,
                thumb: None,
                track: None,
                painted: Vec::new(),
                painted_with: (0, Size::default(), font(""), 0, 0, false, false),
            })),
            focus: cx.focus_handle(),
            was_focused: false,
            focus_seen: false,
            pending_focus: false,
            shown_in: Cell::new(0),
            typed_at: Cell::new(None),
            scrolled: point(0.0, 0.0),
            search_open: false,
            search_keys: false,
            search_query: String::new(),
            search_input: None,
            pending_search_nav: None,
            search_task: None,
            attach_deadline,
            published_from_bottom: None,
            _render_hold: None,
            _reader: None,
        };
        view.connect(core, resumed, cx);
        view
    }

    /// Attaches to the same terminal on a (new) core connection.
    pub fn reattach(&mut self, core: Arc<Core>, cx: &mut Context<Self>) {
        if matches!(self.ended.as_deref(), Some("exited" | "killed" | "finished")) {
            return;
        }
        self.ended = None;
        self.lost = false;
        self.connect(core, true, cx);
        cx.notify();
    }

    /// A kept terminal can restart without its core connection changing.
    pub fn reattach_if_needed(&mut self, core: Arc<Core>, cx: &mut Context<Self>) {
        if self.lost || self.ended.is_some() { self.reattach(core, cx); }
    }

    /// Attaches off the UI thread: a terminal on a machine still dialing can
    /// take seconds, and the window must keep drawing meanwhile.
    fn connect(&mut self, core: Arc<Core>, resumed: bool, cx: &mut Context<Self>) {
        self._render_hold = None;
        let fit_ready = {
            let mut g = self.grid.borrow_mut();
            g.leads = None;
            g.size_control = core.supports_size_control();
            let (cols, rows) = g.fitted;
            // The core repaints the whole screen (and history) on attach.
            let cell = device_cell(g.cell, g.scale);
            g.cancel_smooth_scroll();
            g.application_scroll.reset();
            g.vt = Vt::new(cols, rows);
            g.vt.resize(cols, rows, cell.0, cell.1);
            if self.search_open {
                g.vt.start_search(&self.search_query);
            }
            g.vt_cell = cell;
            g.told_display = None;
            g.core = core.clone();
            g.channel = None;
            if g.attach_ready {
                None
            } else {
                let (ready, wait) = async_channel::bounded(1);
                g.fit_ready = Some(ready);
                Some(wait)
            }
        };
        self.selection_changed(cx);
        let address = self.address.clone();
        let deadline = cx.background_executor().timer(self.attach_deadline.saturating_duration_since(cx.background_executor().now()));
        // Replacing the task drops an attach still in flight for an older connection.
        self._reader = Some(cx.spawn(async move |this, cx| {
            if let Some(ready) = fit_ready {
                let mut ready = std::pin::pin!(ready.recv());
                let mut deadline = std::pin::pin!(deadline);
                std::future::poll_fn(|cx| {
                    if ready.as_mut().poll(cx).is_ready() || deadline.as_mut().poll(cx).is_ready() {
                        Poll::Ready(())
                    } else {
                        Poll::Pending
                    }
                }).await;
            }
            let Ok((cols, rows, facts)) = this.update(cx, |this, _| {
                let mut g = this.grid.borrow_mut();
                g.ready_to_attach();
                let cell = device_cell(g.cell, g.scale);
                let facts = display_update(&mut g.told_display, &vt::theme(), cell).unwrap();
                (g.fitted.0, g.fitted.1, facts)
            }) else { return };
            let attached = cx.background_executor().spawn(async move { core.attach(&address, cols, rows, facts, resumed) }).await;
            let Ok(Some(rx)) = this.update(cx, |this, cx| this.attached(attached, (cols, rows), cx)) else {
                return;
            };
            // Keep the first history paint together; live output gets the shorter budget.
            let mut budget = Duration::from_millis(250);
            while let Ok(first) = rx.recv().await {
                let alive = this.update(cx, |this, cx| this.ingest(output_turn(first, &rx, budget), cx));
                budget = OUTPUT_TIME_PER_TURN;
                if !matches!(alive, Ok(true)) {
                    break;
                }
                if !rx.is_empty() {
                    // A ready receiver does not yield to input and painting.
                    let mut yielded = false;
                    std::future::poll_fn(|cx| {
                        if std::mem::replace(&mut yielded, true) {
                            Poll::Ready(())
                        } else {
                            cx.waker().wake_by_ref();
                            Poll::Pending
                        }
                    }).await;
                }
            }
        }));
    }

    fn attached(
        &mut self,
        attached: anyhow::Result<crate::hc::Attached>,
        attached_size: (u16, u16),
        cx: &mut Context<Self>,
    ) -> Option<async_channel::Receiver<Stream>> {
        cx.notify();
        match attached {
            Ok(attached) => {
                self.lost = false;
                let mut g = self.grid.borrow_mut();
                // Replay uses the size requested by attach, not a newer pane layout.
                if !attached.size_control && g.fitted != attached_size {
                    g.core.detach(attached.channel);
                    let core = g.core.clone();
                    drop(g);
                    self.connect(core, true, cx);
                    return None;
                }
                g.channel = Some(attached.channel);
                g.size_control = attached.size_control;
                g.vt.set_core_size_reports(attached.size_control);
                if !attached.size_control {
                    g.resize_vt(attached_size.0, attached_size.1);
                }
                let cell = device_cell(g.cell, g.scale);
                let preference = (attached.size_control && g.fitted != attached_size).then_some(g.fitted);
                g.refresh_theme(&vt::theme(), cell, preference);
                if std::mem::take(&mut self.pending_focus) {
                    g.core.focus(attached.channel, true);
                }
                drop(g);
                if let Some(t) = attached.terminal.get("title").and_then(|t| t.as_str()).filter(|t| !t.is_empty()) {
                    self.set_title(t, cx);
                }
                cx.emit(TerminalEvent::SelectionChanged);
                Some(attached.stream)
            }
            // Gone for good (removed, finished, unknown) versus a connection problem.
            Err(e) if crate::hc::error_kind(&e) == Some("unavailable") || format!("{e:#}").contains("lost the core") || format!("{e:#}").contains("no reply") => {
                self.lost = true;
                None
            }
            // It ended between being listed and being attached: its pane goes,
            // like one whose program exits while shown.
            Err(e) if crate::hc::error_kind(&e) == Some("finished") => {
                self.ended = Some("finished".into());
                cx.emit(TerminalEvent::Ended);
                None
            }
            Err(e) => {
                // A failed lookup or reconnect is not evidence the program exited.
                self.ended = Some(format!("{e:#}"));
                None
            }
        }
    }

    /// Attached tabs follow the window's theme even when they are not drawn.
    pub fn refresh_theme(&self) {
        let mut g = self.grid.borrow_mut();
        let cell = device_cell(g.cell, g.scale);
        g.refresh_theme(&vt::theme(), cell, None);
    }

    /// Its title as shown (see `shown_title`); news only when that changed.
    fn set_title(&mut self, title: &str, cx: &mut Context<Self>) {
        let shown = shown_title(title);
        if shown != self.title {
            self.title = shown.into_owned();
            cx.emit(TerminalEvent::TitleChanged);
        }
    }

    #[cfg(test)]
    pub(crate) fn dimensions(&self) -> (u16, u16) {
        let grid = self.grid.borrow();
        (grid.vt.cols, grid.vt.rows)
    }

    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    /// The focused terminal remains the action target while its local find
    /// input owns keyboard focus (notably for search, copy and paste commands).
    pub fn owns_keyboard_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus.is_focused(window) || self.find_field_focused(window, cx)
    }

    pub fn focus_target(&self, cx: &App) -> FocusHandle {
        if self.search_open && self.search_keys
            && let Some(input) = &self.search_input
        {
            return input.read(cx).focus_handle(cx);
        }
        self.focus.clone()
    }

    fn find_field_focused(&self, window: &Window, cx: &App) -> bool {
        self.search_open
            && self.search_input.as_ref().is_some_and(|input| input.read(cx).focus_handle(cx).is_focused(window))
    }

    fn edit_find(name: &str, window: &mut Window, cx: &mut App) -> bool {
        let action: Box<dyn gpui::Action> = match name {
            "terminal.copy" => Box::new(gpui_base::input::Copy),
            "terminal.paste" => Box::new(gpui_base::input::Paste),
            _ => return false,
        };
        window.dispatch_action(action, cx);
        cx.stop_propagation();
        true
    }

    pub fn detach(&self) {
        let g = self.grid.borrow();
        if let Some(ch) = g.channel {
            g.core.detach(ch);
        }
    }

    #[cfg(test)]
    pub(crate) fn ingest_test_output(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        assert!(self.ingest([Stream::Data(bytes.to_vec())], cx));
    }

    /// Feeds relayed bytes in; returns false once the stream is over.
    fn ingest(&mut self, batch: impl IntoIterator<Item = Stream>, cx: &mut Context<Self>) -> bool {
        let mut open = true;
        let mut size_changed = false;
        let title = {
            let mut g = self.grid.borrow_mut();
            for item in batch {
                match item {
                    Stream::Data(bytes) => {
                        g.vt.allow_clipboard_write(crate::settings::get().clipboard_write);
                        g.vt.write(&bytes);
                        let [clipboard, primary] = g.vt.take_clipboard();
                        if let Some(text) = clipboard {
                            cx.write_to_clipboard(ClipboardItem::new_string(text));
                        }
                        #[cfg(target_os = "linux")]
                        if let Some(text) = primary {
                            cx.write_to_primary(ClipboardItem::new_string(text));
                        }
                        #[cfg(not(target_os = "linux"))]
                        let _ = primary;
                        if let Some(ch) = g.channel {
                            g.core.credit(ch, bytes.len());
                            // What the core leaves to viewers (e.g. kitty graphics replies).
                            let replies = g.vt.take_replies();
                            g.core.automatic_input(ch, &replies);
                        }
                    }
                    Stream::SizeControl { cols, rows, leads } if g.size_control && cols > 0 && rows > 0 => {
                        size_changed |= g.leads != Some(leads);
                        g.leads = Some(leads);
                        size_changed |= g.resize_vt(cols, rows);
                    }
                    Stream::SizeControl { .. } => {}
                    Stream::Closed(why) if why["reason"] == "size_control_lost" => {
                        g.channel = None;
                        self.lost = true;
                        cx.notify();
                        return false;
                    }
                    Stream::Closed(why) => {
                        open = false;
                        g.channel = None;
                        self.ended = Some(why.get("reason").and_then(|r| r.as_str()).unwrap_or("ended").to_owned());
                    }
                    Stream::Lost => {
                        g.channel = None;
                        self.lost = true;
                        cx.notify();
                        return false;
                    }
                }
            }
            g.vt.take_title()
        };
        if let Some(title) = title {
            let title = if title.is_empty() { self.address.clone() } else { title };
            self.set_title(&title, cx);
        }
        self.selection_changed(cx);
        if !open {
            cx.emit(TerminalEvent::Ended);
        }
        // GPUI can retain this pane's drawing while other panes paint.
        // Wake it at the sync deadline even if the program sends no more bytes.
        let deadline = self.grid.borrow().vt.render_hold_deadline();
        if self._render_hold.as_ref().map(|(deadline, _)| *deadline) != deadline {
            self._render_hold = deadline.map(|deadline| (deadline, cx.spawn(async move |this, cx| {
                cx.background_executor().timer(deadline.saturating_duration_since(Instant::now())).await;
                let _ = this.update(cx, |this, cx| {
                    if this.on_screen_this_frame() {
                        cx.notify();
                    }
                });
            })));
        }
        self.publish_scroll_if_changed(cx);
        // Output in a terminal nobody sees doesn't redraw the window; it's
        // drawn fresh when shown again. Nor does output that changed nothing
        // on screen (an agent spinning its title).
        if self.on_screen_this_frame() {
            if size_changed {
                cx.notify();
            } else if self.grid.borrow_mut().vt.shows_change() {
                self.redraw_soon(cx);
            }
        }
        open
    }

    /// Output is drawn on a shared clock (~30 a second), so panes printing
    /// out of step share window frames; right after active input, at once.
    fn redraw_soon(&self, cx: &mut Context<Self>) {
        if self.typed_at.get().is_some_and(|t| t.elapsed() < Duration::from_millis(200)) {
            cx.notify();
            return;
        }
        let me = cx.entity().downgrade();
        let start = OUTPUT_CLOCK.with(|c| {
            let mut c = c.borrow_mut();
            if !c.iter().any(|w| w.entity_id() == me.entity_id()) {
                c.push(me);
            }
            c.len() == 1
        });
        if start {
            cx.spawn(async |_, cx| {
                cx.background_executor().timer(Duration::from_millis(33)).await;
                cx.update(flush_output_clock);
            })
            .detach();
        }
    }

    pub(crate) fn set_padding_extension(view: &Entity<Self>, extend: bool, cx: &mut App) -> Option<Rgb> {
        let (background, redraw) = {
            let mut grid = view.read(cx).grid.borrow_mut();
            let changed = grid.padding.is_some() != extend;
            if changed {
                grid.padding = extend.then(ProgramPadding::default);
            }
            let redraw = changed && grid.vt.rendered_alt_screen();
            (grid.padding.as_ref().and_then(|padding| padding.background), redraw)
        };
        if redraw {
            let id = view.entity_id();
            cx.defer(move |cx| cx.notify(id));
        }
        background
    }

    pub(crate) fn program_background(&self) -> Option<Rgb> {
        self.grid.borrow().padding.as_ref().and_then(|padding| padding.background)
    }

    /// The window puts this terminal on screen in the frame it's building.
    pub fn mark_shown(&self) {
        self.shown_in.set(FRAME.load(Ordering::Relaxed));
    }

    /// A hidden pane cannot render its focus loss.
    pub fn blur(&mut self) {
        self.focus_seen = true;
        self.pending_focus = false;
        if self.was_focused {
            self.was_focused = false;
            let g = self.grid.borrow();
            if let Some(ch) = g.channel {
                g.core.focus(ch, false);
            }
        }
    }


    /// Sizes a terminal that isn't on screen as its pane would be (`AppWindow::fit_hidden_tabs`).
    pub fn fit(&self, cols: u16, rows: u16, cell: Size<Pixels>, scale: f32) {
        self.grid.borrow_mut().fit(cols, rows, cell, scale);
    }

    pub fn on_screen_this_frame(&self) -> bool {
        self.shown_in.get() == FRAME.load(Ordering::Relaxed)
    }

    fn send(&self, bytes: &[u8]) {
        self.typed_at.set(Some(Instant::now()));
        let mut g = self.grid.borrow_mut();
        if let Some(ch) = g.channel
            && !bytes.is_empty()
        {
            g.cancel_smooth_scroll();
            g.application_scroll.finish();
            g.vt.scroll_to_bottom();
            g.core.input(ch, bytes);
        }
    }

    fn send_pointer_input(&self, g: &Grid, bytes: &[u8], interactive: bool) {
        if let Some(ch) = g.channel
            && !bytes.is_empty()
        {
            if interactive {
                self.typed_at.set(Some(Instant::now()));
            }
            g.core.input(ch, bytes);
        }
    }

    fn paste_paths(&self, paths: impl IntoIterator<Item = String>) {
        // Inside WSL the shell is a Unix one, whatever the window runs on.
        let local_windows = cfg!(windows) && crate::wsl::active().is_none();
        match drag_paths::quote_paths(paths, &self.address, local_windows) {
            Ok(text) => {
                let bytes = self.grid.borrow().vt.paste_bytes(&text);
                self.send(&bytes);
            }
            Err(body) => drag_paths::unavailable(body),
        }
    }

    fn dropped_from_mod(&mut self, paths: &herdr_shell::DraggedPaths, window: &mut Window, cx: &mut Context<Self>) {
        match drag_paths::same_machine(paths, &self.address) {
            Ok(same) => {
                self.focus.focus(window, cx);
                if same {
                    self.paste_paths(paths.paths.clone());
                } else {
                    self.dropped(paths.paths.iter().map(PathBuf::from).collect(), cx);
                }
            }
            Err(body) => drag_paths::unavailable(body),
        }
    }

    /// Files dropped on the terminal: their paths typed in, quoted, as a paste
    /// (agents read a dropped image that way). A terminal on another machine
    /// gets each file copied there first (`hc put`), and its path there.
    fn dropped(&mut self, paths: Vec<std::path::PathBuf>, cx: &mut Context<Self>) {
        if !self.address.contains('/') {
            let paths = stage_temporary_screenshot(&paths).unwrap_or(paths);
            if crate::wsl::active().is_none() {
                return self.paste_paths(paths.iter().map(|p| p.to_string_lossy().into_owned()));
            }
            // Guest paths: the shell is inside the distribution, and wslpath
            // spawns a process, so convert off the UI thread.
            cx.spawn(async move |this, cx| {
                let paths = cx.background_executor().spawn(async move {
                    paths.iter().map(|p| crate::wsl::linux_path_if_active(p)).collect::<Result<Vec<_>, _>>()
                }).await;
                let _ = this.update(cx, |this, _| match paths {
                    Ok(paths) => this.paste_paths(paths),
                    Err(e) => tracing::warn!("cannot paste dropped paths: {e}"),
                });
            }).detach();
            return;
        }
        self.put_there(paths, false, cx);
    }

    /// Copies files to this terminal's machine (`hc put`) and pastes their
    /// paths there; `copies`: the local files were only for sending.
    fn put_there(&self, paths: Vec<std::path::PathBuf>, copies: bool, cx: &mut Context<Self>) {
        if let Err(body) = drag_paths::validate_upload(&paths) {
            return drag_paths::unavailable(body);
        }
        let addr = self.address.clone();
        static SENDS: AtomicU64 = AtomicU64::new(0);
        let send = SENDS.fetch_add(1, Ordering::Relaxed);
        let label = match (copies, paths.len()) {
            (true, _) => "Sending image…",
            (false, 1) => "Sending file…",
            _ => "Sending files…",
        };
        let done = Rc::new(Cell::new(false));
        let shown = done.clone();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            if !shown.get() {
                let _ = this.update(cx, |this, cx| {
                    this.sending.push((send, label));
                    cx.notify();
                });
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let (there, refused) = cx
                .background_executor()
                .spawn(async move {
                    let (mut there, mut refused) = (Vec::new(), Vec::new());
                    for p in &paths {
                        let name = || if copies { "the pasted image".to_owned() } else { p.file_name().unwrap_or(p.as_os_str()).to_string_lossy().into_owned() };
                        if let Some(why) = drag_paths::upload_refusal(p) {
                            refused.push((name(), why.to_owned()));
                            continue;
                        }
                        let path = match crate::wsl::linux_path_if_active(p) {
                            Ok(path) => path,
                            Err(e) => {
                                tracing::warn!("cannot send dropped path: {e}");
                                refused.push((name(), e));
                                continue;
                            }
                        };
                        let out = crate::core_bin::command().args(["put", "--json", &addr]).arg(path).output();
                        if copies {
                            let _ = std::fs::remove_file(p);
                        }
                        match out.map_err(|e| e.to_string()).and_then(|o| put_answer(&o.stdout, &o.stderr)) {
                            Ok(path) => there.push(path),
                            Err(why) => refused.push((name(), why)),
                        }
                    }
                    (there, refused)
                })
                .await;
            // A closed pane is gone here: its paths go nowhere.
            let _ = this.update(cx, |this, cx| {
                done.set(true);
                this.sending.retain(|(s, _)| *s != send);
                cx.notify();
                if !there.is_empty() {
                    this.paste_paths(there);
                }
                if let Some((title, body)) = refusal_notice(&refused) {
                    cx.emit(TerminalEvent::Notice { title, body });
                }
            });
        })
        .detach();
    }

    /// Text as a paste; copied files (Finder, a clipboard manager's image) as
    /// if dropped; an image alone (a screenshot) as Ctrl+V pastes it.
    pub fn paste(&mut self, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else { return };
        if let Some(paths) = copied_files(&item) {
            self.dropped(paths, cx);
        } else if let Some(text) = item.text() {
            let bytes = self.grid.borrow().vt.paste_bytes(&text);
            self.send(&bytes);
        } else if item.entries().iter().any(|e| matches!(e, ClipboardEntry::Image(_))) {
            self.paste_image(cx);
        }
    }

    /// Ctrl+V: a remote image, clipboard text on Windows, or the key itself.
    pub fn paste_image(&mut self, cx: &mut Context<Self>) {
        if self.send_image(cx) {
            return;
        }
        let text = if cfg!(windows) { cx.read_from_clipboard().and_then(|c| c.text()) } else { None };
        let bytes = paste_image_fallback(&mut self.grid.borrow_mut().vt, text.as_deref());
        if let Some(bytes) = bytes {
            self.send(&bytes);
        }
    }

    /// An agent on another machine reads that machine's clipboard, so this
    /// one's image goes there as a file, and its path is pasted. A local
    /// program reads the clipboard itself: nothing to do.
    fn send_image(&self, cx: &mut Context<Self>) -> bool {
        if !self.address.contains('/') {
            return false;
        }
        let Some(path) = cx.read_from_clipboard().and_then(|item| image_file(&item)) else { return false };
        self.put_there(vec![path], true, cx);
        true
    }

    /// Copies the selection to the clipboard (and the primary selection on Linux).
    /// Returns whether anything was copied. Does not clear the selection: mouse
    /// copy-on-select uses this and keeps the highlight.
    pub fn copy(&mut self, cx: &mut Context<Self>) -> bool {
        if self.grid.borrow_mut().application_scroll.finish() { cx.notify(); }
        let Some(text) = self.grid.borrow().vt.selection_text() else {
            return false;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
        #[cfg(target_os = "linux")]
        cx.write_to_primary(ClipboardItem::new_string(text));
        true
    }

    fn copy_primary(&self, _cx: &mut Context<Self>) {
        #[cfg(target_os = "linux")]
        if let Some(text) = self.grid.borrow().vt.selection_text() {
            _cx.write_to_primary(ClipboardItem::new_string(text));
        }
    }

    pub fn selection(&self) -> Option<vt::SelectionPositions> {
        self.grid.borrow().vt.selection_positions()
    }

    fn selection_changed(&mut self, cx: &mut Context<Self>) {
        let selection = self.selection();
        if selection != self.published_selection {
            self.published_selection = selection;
            cx.emit(TerminalEvent::SelectionChanged);
        }
    }

    pub fn selection_command(&mut self, name: &str, args: &serde_json::Value, cx: &mut Context<Self>) -> Result<(), String> {
        let mut grid = self.grid.borrow_mut();
        grid.cancel_smooth_scroll();
        grid.application_scroll.finish();
        match name {
            "terminal.select" => {
                let at = match args.get("at") {
                    None => None,
                    Some(value) if value.as_str() == Some("cursor") => None,
                    Some(value) => Some(serde_json::from_value::<vt::CellPosition>(value.clone())
                        .map_err(|_| "terminal.select at is cursor or {row, col} with nonnegative whole numbers")?),
                };
                let mode = match args.get("mode") {
                    None => "cell",
                    Some(value) => value.as_str().ok_or("terminal.select mode is cell, word or line")?,
                };
                let to = args.get("to").map(|value| {
                    serde_json::from_value::<vt::CellPosition>(value.clone())
                        .map_err(|_| "terminal.select to is {row, col} with nonnegative whole numbers")
                }).transpose()?;
                grid.vt.select_at(at, to, mode)?;
            }
            "terminal.adjust_selection" => {
                let direction = args.get("direction").and_then(serde_json::Value::as_str).ok_or("terminal.adjust_selection needs a direction")?;
                grid.vt.adjust_selection(direction)?;
            }
            "terminal.clear_selection" => grid.vt.clear_selection(),
            _ => unreachable!(),
        }
        drop(grid);
        self.selection_changed(cx);
        self.publish_scroll_if_changed(cx);
        self.copy_primary(cx);
        cx.notify();
        Ok(())
    }

    pub fn select_all(&mut self, cx: &mut Context<Self>) {
        self.grid.borrow_mut().vt.select_all();
        self.selection_changed(cx);
        self.copy_primary(cx);
        cx.notify();
    }

    pub fn clear_selection(&mut self, cx: &mut Context<Self>) {
        self.grid.borrow_mut().application_scroll.finish();
        self.grid.borrow_mut().vt.clear_selection();
        self.selection_changed(cx);
        cx.notify();
    }

    /// Opens the find bar inside this terminal view. Keeping the input entity
    /// here means its query and selection survive tab switches independently.
    pub fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.grid.borrow_mut().cancel_smooth_scroll();
        self.grid.borrow_mut().application_scroll.finish();
        let reopening = !self.search_open;
        let input = if let Some(input) = self.search_input.clone() {
            input
        } else {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder("Find in terminal"));
            cx.subscribe(&input, |this, input, event: &InputEvent, cx| match event {
                InputEvent::Change => {
                    this.search_query = input.read(cx).value().to_string();
                    this.pending_search_nav = None;
                    this.grid.borrow_mut().vt.set_search_needle(&this.search_query);
                    this.ensure_search_task(cx);
                    cx.notify();
                }
                InputEvent::PressEnter { shift, .. } => this.queue_search_navigation(*shift, cx),
                InputEvent::Focus => this.search_keys = true,
                _ => {}
            })
            .detach();
            self.search_input = Some(input.clone());
            input
        };
        // Re-applied on every open, so a theme change while the bar was closed
        // doesn't leave the field with the old colors.
        input.update(cx, |state, _| state.set_editor_style(find_input_style()));

        self.search_open = true;
        self.search_keys = true;
        self.search_query = input.read(cx).value().to_string();
        self.grid.borrow_mut().vt.start_search(&self.search_query);
        self.focus_search_input(window, cx);
        if reopening && !self.search_query.is_empty() {
            if let Some(input) = &self.search_input {
                input.update(cx, |state, cx| state.select_all(window, cx));
            }
        }
        self.ensure_search_task(cx);
        cx.notify();
    }

    fn focus_search_input(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(input) = &self.search_input {
            input.update(cx, |state, cx| state.focus(window, cx));
        }
    }

    fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_open = false;
        self.pending_search_nav = None;
        self.search_task.take();
        self.grid.borrow_mut().vt.clear_search();
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn queue_search_navigation(&mut self, previous: bool, cx: &mut Context<Self>) {
        if !self.search_open || self.search_query.is_empty() {
            return;
        }
        if self.grid.borrow().vt.search_progress().complete {
            self.pending_search_nav = None;
            self.grid.borrow_mut().cancel_smooth_scroll();
            self.grid.borrow_mut().application_scroll.finish();
            if self.grid.borrow_mut().vt.search_navigate(previous) {
                self.publish_scroll_if_changed(cx);
                cx.notify();
            }
        } else {
            self.pending_search_nav = Some(previous);
            self.ensure_search_task(cx);
        }
    }

    fn ensure_search_task(&mut self, cx: &mut Context<Self>) {
        if !self.search_open || self.search_query.is_empty() || self.search_task.is_some() {
            return;
        }
        self.search_task = Some(cx.spawn(async move |this, cx| loop {
            let delay = this.update(cx, |this, cx| {
                if !this.search_open {
                    return None;
                }
                if this.shown_in.get() != FRAME.load(Ordering::Relaxed) {
                    return Some(Duration::from_millis(250));
                }
                if this.search_query.is_empty() {
                    return Some(Duration::from_millis(200));
                }

                let mut grid = this.grid.borrow_mut();
                let mut changed = grid.vt.progress_search();
                if grid.vt.search_progress().complete
                    && let Some(previous) = this.pending_search_nav.take()
                {
                    grid.cancel_smooth_scroll();
                    grid.application_scroll.finish();
                    changed |= grid.vt.search_navigate(previous);
                }
                let busy = !grid.vt.search_progress().complete || this.pending_search_nav.is_some();
                drop(grid);
                if changed {
                    this.publish_scroll_if_changed(cx);
                    cx.notify();
                }
                Some(if busy { Duration::from_millis(33) } else { Duration::from_millis(200) })
            }).unwrap_or(None);
            let Some(delay) = delay else { break };
            cx.background_executor().timer(delay).await;
        }));
    }

    pub fn send_key(&mut self, keys: &str, cx: &mut Context<Self>) -> Result<(), String> {
        let event = synthetic_key(keys)?;
        if self.grid.borrow().channel.is_none() {
            return Err(format!("terminal {:?} has no attached input channel", self.address));
        }
        self.send_key_event(&event, true, cx);
        Ok(())
    }

    fn key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.find_field_focused(window, cx) && ev.keystroke.key == "escape" {
            self.close_search(window, cx);
            cx.stop_propagation();
            return;
        }
        if self.find_field_focused(window, cx) {
            // The input entity owns text editing and Enter navigation; never
            // leak its keystrokes into the shell running in this terminal.
            return;
        }
        if self.send_key_event(ev, false, cx) {
            cx.stop_propagation();
        }
    }

    fn send_key_event(&mut self, ev: &KeyDownEvent, force_alt: bool, cx: &mut Context<Self>) -> bool {
        if self.grid.borrow_mut().application_scroll.finish() { cx.notify(); }
        let k = &ev.keystroke;
        // Typing clears a selection, as in Herdr.
        if !k.key.starts_with("shift") && !k.key.starts_with("control") && !k.key.starts_with("alt") {
            self.clear_selection(cx);
        }
        let bytes = key_bytes_with_alt_override(&mut self.grid.borrow_mut().vt, ev, force_alt);
        if let Some(bytes) = bytes {
            self.send(&bytes);
            return true;
        }
        false
    }

    fn scroll(&mut self, ev: &ScrollEvent, _w: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let mut g = self.grid.borrow_mut();
        if g.sync_smooth_scroll() {
            let height = f32::from(g.cell.height) as f64;
            let speed = crate::settings::get().terminal_scroll_speed as f64;
            // X11 reports high-resolution valuators as fractional Lines too.
            // Preserve that distance instead of quantizing it through scroll_steps.
            let wheel = match ev.delta {
                ScrollDelta::Lines(p) if cfg!(target_os = "macos") && speed == 1.0 => macos_wheel_steps(p.y) as f64,
                ScrollDelta::Lines(p) if cfg!(target_os = "macos") => macos_wheel_rows(p.y) as f64,
                ScrollDelta::Lines(p) if ev.touch_phase == TouchPhase::Moved => p.y as f64,
                _ => 0.0,
            };
            let history = g.history_scroll.as_mut().unwrap();
            history.controller.set_animate_wheel(!cx.reduce_motion());
            match (ev.delta, ev.touch_phase) {
                (ScrollDelta::Pixels(p), TouchPhase::Moved) => history.controller.touchpad_pixels(f32::from(p.y) as f64 * speed, height),
                (ScrollDelta::Pixels(_), TouchPhase::Started) => history.controller.touchpad_pixels(0.0, height),
                (ScrollDelta::Lines(_), _) => history.controller.wheel_rows(wheel * speed, history.epoch.elapsed()),
                _ => {},
            }
            drop(g);
            cx.notify();
            return;
        }
        let steps = scroll_delta_steps(&mut self.scrolled, ev.delta, ev.touch_phase, g.cell, g.vt.cols, g.vt.rows, crate::settings::get().terminal_scroll_speed);
        let n = steps.y.unsigned_abs() as usize;
        if steps.x == 0 && n == 0 {
            return;
        }
        let up = steps.y > 0;
        if crate::settings::get().smooth_scrolling && !cx.reduce_motion() && !self.selecting
            && (g.vt.mouse_tracking() || g.vt.alt_screen()) && !g.vt.has_image_placements() {
            let now = g.application_epoch.elapsed();
            g.application_scroll.wheel(steps.y, now);
        }
        if g.vt.mouse_tracking() {
            let ((x, y), size) = mouse_at(&g, ev.position);
            let out = scroll_mouse_bytes(&mut g.vt, steps, ev.modifiers, x, y, size);
            self.send_pointer_input(&g, &out, true);
        } else if n == 0 {
            return;
        } else if g.vt.alt_screen() {
            let out = scroll_arrow_bytes(&mut g.vt, steps.y);
            self.send_pointer_input(&g, &out, true);
        } else {
            g.vt.scroll_viewport(if up { -(n as isize) } else { n as isize });
        }
        drop(g);
        self.publish_scroll_if_changed(cx);
        cx.notify();
    }

    pub fn scroll_history(&mut self, target: ScrollTarget, cx: &mut Context<Self>) {
        let mut g = self.grid.borrow_mut();
        g.cancel_smooth_scroll();
        g.application_scroll.finish();
        let rows = g.vt.rows;

        match target {
            ScrollTarget::Lines(lines) => g.vt.scroll_viewport(lines),
            ScrollTarget::Pages(pages) => g.vt.scroll_viewport(pages_to_lines(pages, rows)),
            ScrollTarget::Top => g.vt.scroll_to_top(),
            ScrollTarget::Bottom => g.vt.scroll_to_bottom(),
        }
        drop(g);
        self.publish_scroll_if_changed(cx);
        cx.notify();
    }

    pub fn text_rows(&self, from: u64, count: u64) -> vt::TextRows {
        self.grid.borrow().vt.text_rows(from, count)
    }

    /// History scroll metrics for mods (`panes().scroll`). None on the alternate screen.
    pub fn scroll_metrics(&self) -> Option<ScrollMetrics> {
        let g = self.grid.borrow();
        if g.vt.alt_screen() {
            return None;
        }
        let sb = g.vt.scrollbar();
        let from_bottom = sb.total.saturating_sub(sb.offset.saturating_add(sb.len));
        Some(ScrollMetrics { total: sb.total, offset: sb.offset, len: sb.len, from_bottom })
    }

    fn publish_scroll_if_changed(&mut self, cx: &mut Context<Self>) {
        let from_bottom = self.scroll_metrics().map(|m| m.from_bottom);
        let previous = self.published_from_bottom;
        self.published_from_bottom = from_bottom;
        if scroll_state_changed(previous, from_bottom) {
            cx.emit(TerminalEvent::ScrollChanged);
        }
    }

    /// The program tracks the mouse and Shift isn't held (Shift keeps the mouse Herdr's).
    fn takes_mouse(&self, mods: Modifiers) -> bool {
        self.grid.borrow().vt.mouse_tracking() && !mods.shift
    }

    /// Sends a mouse event to a program that tracks the mouse. Returns whether it did
    /// (shift keeps the mouse for Herdr: selecting, the menu).
    fn mouse(&mut self, action: GhosttyMouseAction, button: Option<MouseButton>, pos: Point<Pixels>, mods: Modifiers) -> bool {
        let mut g = self.grid.borrow_mut();
        if !track_mouse_button(&mut g.buttons_down, action, button) {
            return false;
        }
        if !g.vt.mouse_tracking() || mods.shift {
            return false;
        }
        let b = button.map(|b| match b {
            MouseButton::Left => GHOSTTY_MOUSE_BUTTON_LEFT,
            MouseButton::Right => GHOSTTY_MOUSE_BUTTON_RIGHT,
            MouseButton::Middle => GHOSTTY_MOUSE_BUTTON_MIDDLE,
            _ => GHOSTTY_MOUSE_BUTTON_UNKNOWN,
        });
        let ((mut x, y), size) = mouse_at(&g, pos);
        // The program reports cells as it laid them out, not as they show reordered.
        if crate::settings::get().terminal_rtl
            && let Some(cells) = g.vt.viewport_row((y / size.3) as u16)
        {
            x = bidi_shift_x(&cells, x, size.2, false);
        }
        let any = !g.buttons_down.is_empty();
        let bytes = g.vt.encode_mouse(action, b, mouse_mods(mods), x, y, size, any);
        // Unpressed pointer motion keeps the normal output pacing.
        self.send_pointer_input(&g, &bytes, action != GHOSTTY_MOUSE_ACTION_MOTION || button.is_some());
        true
    }

    /// The pointer is over the pane: pressing or letting go of the link key redraws it.
    pub fn hovered(&self) -> bool {
        self.grid.borrow().hover.is_some()
    }

    fn link_query(&self, pos: Point<Pixels>) -> (Option<(LinkTarget, vt::Spans)>, LinkQuery) {
        let mut paths = Vec::new();
        let terminal = self.link_at_with(pos, |path| {
            if !paths.iter().any(|p| p == path) { paths.push(path.to_owned()); }
            None
        });
        (terminal, LinkQuery { cwd: self.cwd.clone(), paths })
    }

    /// WSL filesystem checks spawn processes; render only collects candidates and
    /// reads a view-local result. Clicks reuse it when the query matches.
    fn link_at(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) -> Option<(LinkTarget, vt::Spans)> {
        let remote = self.address.contains('/');
        if remote || crate::wsl::active().is_none() {
            return self.link_at_with(pos, |path| Some(links::resolve(path, self.cwd.as_deref(), remote)));
        }
        let (terminal, query) = self.link_query(pos);
        if query.paths.is_empty() { self.clear_link_query(); return terminal; }
        if self.link_cache.request(Some(query.clone())) {
            self.link_generation.fetch_add(1, Ordering::Relaxed);
        }
        if let Some(resolved) = &self.link_cache.resolved {
            return self.link_at_with(pos, |path| resolved.get(path).cloned());
        }
        if self.link_resolver.is_none() {
            let generation = self.link_generation.clone();
            let ticket = generation.load(Ordering::Relaxed);
            let requested = query.clone();
            self.link_resolver = Some(cx.spawn(async move |this, cx| {
                let completed = requested.clone();
                let resolved = cx.background_executor().spawn(async move {
                    requested.resolve(|| generation.load(Ordering::Relaxed) == ticket)
                }).await;
                let _ = this.update(cx, |this, cx| {
                    this.link_resolver = None;
                    if this.link_generation.load(Ordering::Relaxed) == ticket && this.cwd == completed.cwd {
                        this.link_cache.complete(&completed, resolved);
                    }
                    cx.notify();
                });
            }));
        }
        None
    }

    fn clear_link_query(&mut self) {
        if self.link_cache.request(None) { self.link_generation.fetch_add(1, Ordering::Relaxed); }
    }

    fn click_link(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        let remote = self.address.contains('/');
        if remote || crate::wsl::active().is_none() {
            if let Some((target, _)) = self.link_at_with(pos, |path| Some(links::resolve(path, self.cwd.as_deref(), remote))) {
                Self::open_link(target, cx);
                return true;
            }
            return false;
        }
        let (terminal, query) = self.link_query(pos);
        self.link_click_resolver = None;
        if query.paths.is_empty() {
            if let Some((target, _)) = terminal {
                Self::open_link(target, cx);
                return true;
            }
            return false;
        }
        if self.link_cache.query.as_ref() == Some(&query)
            && let Some(resolved) = &self.link_cache.resolved
        {
            if let Some((target, _)) = self.link_at_with(pos, |path| resolved.get(path).cloned()) {
                Self::open_link(target, cx);
                return true;
            }
            return false;
        }
        self.link_click_resolver = Some(cx.spawn(async move |this, cx| {
            let requested = query.clone();
            let resolved = cx.background_executor().spawn(async move { requested.resolve(|| true) }).await;
            let _ = this.update(cx, |this, cx| {
                let (current_terminal, current) = this.link_query(pos);
                this.link_click_resolver = None;
                if current == query && current_terminal == terminal
                    && let Some((target, _)) = this.link_at_with(pos, |path| resolved.get(path).cloned())
                {
                    Self::open_link(target, cx);
                }
            });
        }));
        true
    }

    fn open_link(target: LinkTarget, cx: &mut Context<Self>) {
        match target {
            LinkTarget::External(click) if !click.handlers.is_empty() => cx.emit(TerminalEvent::Link(click)),
            LinkTarget::External(click) => {
                if let Some(target) = click.native {
                    links::open(&target);
                }
            }
            LinkTarget::Terminal(address) => cx.emit(TerminalEvent::Peek(address)),
        }
    }

    /// The link at a window position, and where it shows. A `None` from
    /// `resolve` means the candidate has not been checked yet; a resolved
    /// candidate without a native opener may still have a mod handler.
    fn link_at_with(&self, pos: Point<Pixels>, mut resolve: impl FnMut(&str) -> Option<links::Resolved>) -> Option<(LinkTarget, vt::Spans)> {
        let g = self.grid.borrow();
        let (x, y) = local(&g, pos);
        if g.scroll_offset != 0.0 && !(0.0..f32::from(g.cell.height) * f32::from(g.vt.rows)).contains(&(y + g.scroll_offset)) {
            return None;
        }
        let (mut col, row) = ((x / f32::from(g.cell.width)) as u16, (y / f32::from(g.cell.height)) as u16);
        // The link is in logical columns, the pointer in visual ones.
        if crate::settings::get().terminal_rtl
            && let Some(cells) = g.vt.viewport_row(row)
            && let Some(visual) = bidi_row(&cells)
            && let Some(&logical) = visual.map.get(col as usize)
        {
            col = logical as u16;
        }
        let active = self.link_handlers.borrow();
        let mut target = None;
        use vt::LinkScan;
        let hit = g.vt.link_at(col, row, |text, at, scan| {
            if scan == LinkScan::Unresolved && active.is_empty() {
                return None;
            }
            if let Some(range) = links::find(text, at)
                && let Some(link) = resolve(&text[range.clone()])
            {
                let eligible = match scan {
                    LinkScan::Plain => link.native.is_some(),
                    LinkScan::Joined => matches!(link.native, Some(links::Target::File(_))),
                    LinkScan::Unresolved => link.native.is_none(),
                };
                if eligible {
                    target = Some(LinkTarget::External(link.click(&active)?));
                    return Some(range);
                }
            }
            if scan != LinkScan::Plain {
                return None;
            }
            let range = links::word(text, at)?;
            let address = crate::mods::terminal_address(&text[range.clone()], &self.address)?;
            target = Some(LinkTarget::Terminal(address));
            Some(range)
        })?;
        // OSC 8 bypasses text detection. The URI is already the full destination.
        let target = target.or_else(|| resolve(&hit.target)?.click(&active).map(LinkTarget::External))?;
        Some((target, hit.spans))
    }

    /// Starts a mouse selection. With `extend` (a single Shift+click) and a selection on
    /// screen, the press moves that selection's end instead, as in Terminal.app.
    fn start_selection(&mut self, pos: Point<Pixels>, extend: bool, cx: &mut Context<Self>) {
        self.grid.borrow_mut().stop_scroll_animation();
        self.grid.borrow_mut().application_scroll.finish();
        self.selecting = true;
        self.selection_pointer = pos;
        self.extending = extend && self.selection().is_some();
        if self.extending {
            // This press bypasses the normal gesture, so end its click sequence.
            self.grid.borrow_mut().vt.reset_selection_gesture();
        }
        self.select(Select::Press, pos, cx);
        self.selection_scroll = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(50)).await;
                let keep = this.update(cx, |this, cx| {
                    if !this.selecting { return false; }
                    if this.shown_in.get() != FRAME.load(Ordering::Relaxed) {
                        this.finish_selection(None, cx);
                        return false;
                    }
                    let mut g = this.grid.borrow_mut();
                    let y = f32::from(this.selection_pointer.y - g.origin.y) + g.scroll_offset;
                    let lines = selection_scroll_lines(y, f32::from(g.cell.height), g.vt.rows);
                    if lines != 0 {
                        g.cancel_smooth_scroll();
                        g.vt.scroll_viewport(lines);
                        drop(g);
                        this.select(Select::Drag, this.selection_pointer, cx);
                        this.publish_scroll_if_changed(cx);
                    }
                    true
                }).unwrap_or(false);
                if !keep { break; }
            }
        }));
    }

    fn finish_selection(&mut self, pos: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        self.selecting = false;
        let mut g = self.grid.borrow_mut();
        g.buttons_down.retain(|b| *b != MouseButton::Left);
        if let Some(pos) = pos {
            drop(g);
            self.select(Select::Release, pos, cx);
            self.extending = false;
        } else {
            self.extending = false;
            g.vt.clear_selection();
            drop(g);
            self.selection_changed(cx);
            cx.notify();
        }
    }

    /// Selecting with the mouse (when the program doesn't take it).
    fn select(&mut self, step: Select, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let mut g = self.grid.borrow_mut();
        let (x, y) = local(&g, pos);
        let (cw, ch) = (f32::from(g.cell.width), f32::from(g.cell.height));
        let row = g.history_scroll.as_ref()
            .and_then(|h| h.controller.presentation(ch as f64))
            .and_then(|p| p.displayed_row_at((y + g.scroll_offset) as f64, ch as f64))
            .map_or((y / ch) as u16, |r| r.min(u16::MAX as u32) as u16);
        let height = ch * (g.vt.rows as f32 + if g.scroll_offset != 0.0 { 1.0 } else { 0.0 });

        // A right-to-left row shows its cells reordered: the pointer is over a visual
        // column, the selection wants the logical cell shown there. The row is read
        // from the screen now, as the autoscroll tick has just moved it.
        let x = if crate::settings::get().terminal_rtl
            && let Some(cells) = g.vt.viewport_row(row.min(g.vt.rows.saturating_sub(1) + u16::from(g.scroll_offset != 0.0)))
        {
            bidi_shift_x(&cells, x, cw, true)
        } else {
            x
        };
        let col = (x / cw) as u16;
        if self.extending {
            g.vt.extend_selection(col, row);
        } else {
            g.vt.select(step, col, row, x, y, cw, height);
        }
        drop(g);
        self.selection_changed(cx);
        if matches!(step, Select::Release) {
            if crate::settings::get().copy_on_select {
                // Copy on select, as in Herdr.
                self.copy(cx);
            } else {
                self.copy_primary(cx);
            }
        }
        cx.notify();
    }
}

#[derive(Debug, PartialEq)]
pub enum ScrollTarget {
    Lines(isize),
    Pages(f64),
    Top,
    Bottom,
}

pub fn scroll_target(args: &Value) -> Result<ScrollTarget, String> {
    let given: Vec<&str> = ["lines", "pages", "to"].into_iter().filter(|key| is_given(args, key)).collect();
    match given.as_slice() {
        [] => Err("terminal.scroll needs one of lines, pages, to".into()),
        ["lines"] => whole_lines_arg(args).map(ScrollTarget::Lines),
        ["pages"] => pages_arg(args).map(ScrollTarget::Pages),
        ["to"] => edge_arg(args),
        _ => Err(format!("terminal.scroll takes one of lines, pages, to, not {}", given.join(" and "))),
    }
}

fn is_given(args: &Value, key: &str) -> bool {
    args.get(key).is_some_and(|value| !value.is_null())
}

fn whole_lines_arg(args: &Value) -> Result<isize, String> {
    let value = &args["lines"];
    value.as_i64().and_then(|lines| isize::try_from(lines).ok()).ok_or_else(|| format!("terminal.scroll lines is not a whole number: {value}"))
}

fn pages_arg(args: &Value) -> Result<f64, String> {
    let value = &args["pages"];
    value.as_f64().filter(|pages| pages.is_finite()).ok_or_else(|| format!("terminal.scroll pages is not a finite number: {value}"))
}

fn edge_arg(args: &Value) -> Result<ScrollTarget, String> {
    let value = &args["to"];
    match value.as_str() {
        Some("top") => Ok(ScrollTarget::Top),
        Some("bottom") => Ok(ScrollTarget::Bottom),
        _ => Err(format!("terminal.scroll to is \"top\" or \"bottom\", not {value}")),
    }
}

fn pages_to_lines(pages: f64, rows: u16) -> isize {
    (pages * f64::from(rows)).round() as isize
}

fn selection_scroll_lines(y: f32, cell_height: f32, rows: u16) -> isize {
    let height = cell_height * rows as f32;
    let outside = if y < 0.0 { y } else if y >= height { y - height + 1.0 } else { return 0 };
    (outside / cell_height).abs().ceil().clamp(1.0, 5.0) as isize * if outside < 0.0 { -1 } else { 1 }
}

/// A scroll thumb's top and length in px inside a `track` px lane: the
/// scrollable area is `total` rows, the `len`-row viewport sits `offset` rows
/// from its top. None when nothing scrolls; `min` keeps a huge scrollback
/// grabbable. The proportions are Herdr's scrollbar's.
fn scrollbar_thumb(total: u64, offset: u64, len: u64, track: f32, min: f32) -> Option<(f32, f32)> {
    scrollbar_thumb_at(total, offset as f64, len, track, min)
}

fn scrollbar_thumb_at(total: u64, offset: f64, len: u64, track: f32, min: f32) -> Option<(f32, f32)> {
    if total <= len || len == 0 || track <= 0.0 {
        return None;
    }
    let thumb = (track * len as f32 / total as f32).clamp(min.min(track), track);
    let travel = track - thumb;
    let top = if travel <= 0.0 { 0.0 } else { (offset.clamp(0.0, (total - len) as f64) / (total - len) as f64) as f32 * travel };
    Some((top, thumb))
}

// Use existing padding when possible, otherwise overlay the last few pixels.
// Scrollback appearing must not resize the terminal or reflow its output.
fn scrollbar_lane(bounds: Bounds<Pixels>, origin: Point<Pixels>, text_width: Pixels, height: Pixels) -> Bounds<Pixels> {
    let edge = bounds.origin.x + bounds.size.width;
    let left = (origin.x + text_width).min(edge - px(8.0)).max(bounds.origin.x);
    Bounds::new(point(left, origin.y), size(edge - left, height))
}

fn scrollbar_grab_at(top: f32, len: f32, y: f32) -> f32 {
    if y >= top && y < top + len { y - top } else { len / 2.0 }
}

/// The scroll position a thumb dragged to `top` px lands on, as a row offset
/// from the scrollback's top (`Vt::scroll_to_row`'s).
fn scrollbar_row_at(total: u64, len: u64, track: f32, min: f32, top: f32) -> usize {
    let Some((_, thumb)) = scrollbar_thumb(total, 0, len, track, min) else { return 0 };
    let travel = track - thumb;
    if travel <= 0.0 {
        return 0;
    }
    (top.clamp(0.0, travel) / travel * (total - len) as f32).round() as usize
}

/// A title as it's shown: an agent's spinner in front of it (`\u{2733} Fix the
/// tests`, braille dots) is no part of it, nor braille dots after a short
/// prefix (`\u{03c0} \u{2839} task`). Herdr draws its own, and a title that
/// spins would redraw every mod that shows titles, 10 times a second.
pub(crate) fn shown_title(title: &str) -> std::borrow::Cow<'_, str> {
    use std::borrow::Cow;
    // Frames agents spin, not status icons (\u{2713} build stays): braille dots,
    // Claude Code's stars and its half circles.
    let spinner = |c: char| {
        matches!(c, '\u{2800}'..='\u{28ff}' | '\u{00b7}' | '\u{2722}' | '\u{2733}' | '\u{2736}' | '\u{273b}' | '\u{273d}' | '\u{25d0}'..='\u{25d3}')
    };
    let rest = title.trim_start_matches(|c: char| spinner(c) || c.is_whitespace());
    let led = title.len() - rest.len();
    if !rest.is_empty() && title[..led].chars().any(spinner) && title[..led].ends_with(char::is_whitespace) {
        return Cow::Borrowed(rest);
    }
    let braille = |w: &str| !w.is_empty() && w.chars().all(|c| matches!(c, '\u{2800}'..='\u{28ff}'));
    let mut words = title.splitn(3, ' ');
    match (words.next(), words.next()) {
        (Some(prefix), Some(frame)) if !prefix.is_empty() && prefix.chars().count() <= 3 && !braille(prefix) && braille(frame) => {
            match words.next().map(str::trim_start).filter(|r| !r.is_empty()) {
                Some(rest) => Cow::Owned(format!("{prefix} {rest}")),
                None => Cow::Borrowed(prefix),
            }
        }
        _ => Cow::Borrowed(title),
    }
}


/// A live macOS screenshot thumbnail, dropped before it saved.
///
/// macOS writes such an image into a private `NSIRD_*` directory under
/// `TemporaryItems` and grants read access to it only to the app that received
/// the drop, and only until the thumbnail saves.
fn is_temporary_screenshot(path: &Path) -> bool {
    if !path.is_absolute() {
        return false;
    }
    path.ancestors().skip(1).any(|directory| {
        directory
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with("NSIRD_"))
            && directory
                .parent()
                .and_then(Path::file_name)
                .is_some_and(|name| name == "TemporaryItems")
    })
}

/// Whether these bytes are an image the pane can open.
fn is_image_bytes(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x89PNG\r\n\x1a\n") || bytes.starts_with(&[0xff, 0xd8, 0xff])
}

/// Copies a live screenshot thumbnail somewhere a pane can read, and pastes
/// that path instead.
///
/// macOS gives read access to the thumbnail's temporary file only to the app
/// that received the drop; a pane's processes are children of the Herdr
/// daemon, not of this app, so they cannot open it, and the file is gone
/// within seconds. This app can read it now, so it copies the bytes into the
/// temp directory and the pane gets a path that stays readable.
fn stage_temporary_screenshot(paths: &[PathBuf]) -> Option<Vec<PathBuf>> {
    let [path] = paths else {
        return None;
    };
    if !is_temporary_screenshot(path) {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    if !is_image_bytes(&bytes) {
        return None;
    }
    let directory = std::env::temp_dir().join("herdr-drops");
    std::fs::create_dir_all(&directory).ok()?;
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_millis();
    let name = path.file_name()?.to_str()?;
    let staged = directory.join(format!("{stamp}-{name}"));
    std::fs::write(&staged, &bytes).ok()?;
    Some(vec![staged])
}

/// Files on the clipboard: their text is only the bare path, which an agent
/// reads as words, not as an image to attach.
fn copied_files(item: &ClipboardItem) -> Option<Vec<std::path::PathBuf>> {
    item.entries().iter().find_map(|e| match e {
        ClipboardEntry::ExternalPaths(p) if !p.paths().is_empty() => Some(p.paths().to_vec()),
        _ => None,
    })
}

/// The clipboard's image saved to a file of its own, for its path to be pasted.
/// `hc put --json`'s answer: the path there, or why it refused (on stderr).
fn put_answer(stdout: &[u8], stderr: &[u8]) -> Result<String, String> {
    let json = |b: &[u8]| serde_json::from_slice::<serde_json::Value>(b).unwrap_or_default();
    if let Some(path) = json(stdout)["path"].as_str() {
        return Ok(path.to_owned());
    }
    if let Some(why) = json(stderr)["error"]["message"].as_str() {
        return Err(why.to_owned());
    }
    let text = String::from_utf8_lossy(stderr).trim().to_owned();
    Err(if text.is_empty() { "hc put gave no path".to_owned() } else { text })
}

fn refusal_notice(refused: &[(String, String)]) -> Option<(String, String)> {
    match refused {
        [] => None,
        [(name, why)] => Some((format!("Couldn't send {name}"), why.clone())),
        many => {
            let mut why: Vec<&str> = many.iter().map(|(_, w)| w.as_str()).collect();
            why.dedup();
            Some((format!("Couldn't send {} files", many.len()), why.join("; ")))
        }
    }
}

fn image_file(item: &ClipboardItem) -> Option<std::path::PathBuf> {
    let image = item.entries().iter().find_map(|e| match e {
        ClipboardEntry::Image(i) => Some(i),
        _ => None,
    })?;
    let (format, bytes) = paste_image_bytes(image.format, &image.bytes)?;
    let ext = match format {
        ImageFormat::Jpeg => "jpg",
        ImageFormat::Gif => "gif",
        ImageFormat::Webp => "webp",
        ImageFormat::Svg => "svg",
        _ => "png",
    };
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos();
    let path = std::env::temp_dir().join(format!("herdr-paste-{stamp}.{ext}"));
    std::fs::write(&path, bytes).ok()?;
    Some(path)
}

fn paste_image_bytes(format: ImageFormat, bytes: &[u8]) -> Option<(ImageFormat, std::borrow::Cow<'_, [u8]>)> {
    let source = match format {
        ImageFormat::Tiff => image::ImageFormat::Tiff,
        ImageFormat::Bmp => image::ImageFormat::Bmp,
        _ => return Some((format, std::borrow::Cow::Borrowed(bytes))),
    };
    let image = image::load_from_memory_with_format(bytes, source).ok()?;
    let mut png = std::io::Cursor::new(Vec::new());
    image.write_to(&mut png, image::ImageFormat::Png).ok()?;
    Some((ImageFormat::Png, std::borrow::Cow::Owned(png.into_inner())))
}

fn mouse_mods(m: Modifiers) -> GhosttyMods {
    let mut mods = 0;
    if m.shift {
        mods |= GHOSTTY_MODS_SHIFT as GhosttyMods;
    }
    if m.alt {
        mods |= GHOSTTY_MODS_ALT as GhosttyMods;
    }
    if m.control {
        mods |= GHOSTTY_MODS_CTRL as GhosttyMods;
    }
    mods
}

fn link_mods(m: &Modifiers) -> bool {
    let key = if cfg!(target_os = "macos") { m.platform && !m.control } else { m.control && !m.platform };
    key && !m.alt && !m.shift
}

fn local(g: &Grid, p: Point<Pixels>) -> (f32, f32) {
    (f32::from(p.x - g.origin.x).max(0.0), f32::from(p.y - g.origin.y).max(0.0))
}

fn scroll_delta_steps(scrolled: &mut Point<f32>, delta: ScrollDelta, phase: TouchPhase, cell: Size<Pixels>, cols: u16, rows: u16, speed: f32) -> Point<i32> {
    let lines = match delta {
        // As in Ghostty, a sideways notch moves one column; a vertical one, three lines.
        ScrollDelta::Lines(p) if cfg!(target_os = "macos") => {
            if speed == 1.0 {
                return point(macos_wheel_steps(p.x) / 3, macos_wheel_steps(p.y));
            }
            let y = macos_wheel_rows(p.y) * speed;
            return point(macos_wheel_steps(p.x) / 3, scroll_steps(&mut scrolled.y, phase, y, rows as f32));
        },
        ScrollDelta::Lines(p) => point(wheel_lines(p.x, cols, 1.0), wheel_lines(p.y, rows, speed)),
        ScrollDelta::Pixels(p) => point(p.x / cell.width, p.y / cell.height * speed),
    };
    point(scroll_steps(&mut scrolled.x, phase, lines.x, cols as f32), scroll_steps(&mut scrolled.y, phase, lines.y, rows as f32))
}

fn wheel_lines(lines: f32, extent: u16, speed: f32) -> f32 {
    // Windows GPUI multiplies wheel ticks by WHEEL_PAGESCROLL (UINT_MAX).
    // Recover fractional pages before accumulating, independent of line speed.
    let limit = u16::MAX as f32;
    if lines.abs() > limit {
        (lines / u32::MAX as f32 * extent as f32).clamp(-limit, limit)
    } else {
        lines * speed
    }
}

fn scroll_arrow_bytes(vt: &mut Vt, steps: i32) -> Vec<u8> {
    let key = if steps > 0 { GHOSTTY_KEY_ARROW_UP } else { GHOSTTY_KEY_ARROW_DOWN };
    let mut out = Vec::new();
    for _ in 0..steps.unsigned_abs() {
        out.extend(vt.encode_key(key, 0, 0, None, None));
    }
    out
}

fn scroll_mouse_bytes(vt: &mut Vt, steps: Point<i32>, mods: Modifiers, x: f32, y: f32, size: (u32, u32, f32, f32)) -> Vec<u8> {
    let mut out = Vec::new();
    for (steps, positive, negative) in [
        (steps.y, GHOSTTY_MOUSE_BUTTON_FOUR, GHOSTTY_MOUSE_BUTTON_FIVE),
        (steps.x, GHOSTTY_MOUSE_BUTTON_SIX, GHOSTTY_MOUSE_BUTTON_SEVEN),
    ] {
        let button = if steps > 0 { positive } else { negative };
        for _ in 0..steps.unsigned_abs() {
            out.extend(vt.encode_mouse(GHOSTTY_MOUSE_ACTION_PRESS, Some(button), mouse_mods(mods), x, y, size, false));
        }
    }
    out
}

/// Whole lines to scroll for one scroll event. A touchpad sends many small
/// moves: they add up to a line before one scrolls (as in Zed), and each
/// gesture starts from nothing. Kept under a screen, so turning back is quick.
fn scroll_steps(scrolled: &mut f32, phase: TouchPhase, lines: f32, rows: f32) -> i32 {
    match phase {
        TouchPhase::Started => {
            *scrolled = 0.0;
            0
        }
        TouchPhase::Moved => {
            let before = scrolled.trunc() as i32;
            *scrolled += lines;
            let after = scrolled.trunc() as i32;
            *scrolled %= rows.max(1.0);
            after - before
        }
        _ => 0,
    }
}

/// Lines for a macOS mouse wheel event, as Ghostty scrolls them. macOS reports
/// wheel ticks, a slow notch as a fraction of one (often 0.1), so an event counts
/// as at least one tick, times Ghostty's default wheel multiplier of 3, with the
/// fraction dropped.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn macos_wheel_steps(ticks: f32) -> i32 {
    macos_wheel_rows(ticks).trunc() as i32
}

fn macos_wheel_rows(ticks: f32) -> f32 {
    if ticks == 0.0 { 0.0 } else { ticks.signum() * ticks.abs().max(1.0) * 3.0 }
}

/// A pointer position and the grid for mouse reports, in device pixels
/// (SGR-pixels mode reports pixels, as in Ghostty).
fn mouse_at(g: &Grid, p: Point<Pixels>) -> ((f32, f32), (u32, u32, f32, f32)) {
    let ((x, y), s) = (local(g, p), g.scale);
    ((x * s, y * s), (g.vt.cols as u32, g.vt.rows as u32, f32::from(g.cell.width) * s, f32::from(g.cell.height) * s))
}

/// An icon's glyph in the bundled symbols font, with its outline's bounds in
/// font units (y up).
struct IconGlyph {
    id: u32,
    units_per_em: f32,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
}

/// Read from the font file itself, not through text shaping: shaping may
/// take the character from another installed font (old Nerd Fonts put a
/// squirrel where the markdown icon is now).
fn icon_glyph(c: char) -> Option<IconGlyph> {
    thread_local! {
        static FACE: Option<ttf_parser::Face<'static>> = ttf_parser::Face::parse(crate::settings::SYMBOLS_FONT_FILE, 0).ok();
    }
    FACE.with(|face| {
        let face = face.as_ref()?;
        let id = face.glyph_index(c)?;
        let b = face.glyph_bounding_box(id)?;
        Some(IconGlyph { id: id.0 as u32, units_per_em: face.units_per_em() as f32, x0: b.x_min as f32, y0: b.y_min as f32, x1: b.x_max as f32, y1: b.y_max as f32 })
    })
}

/// A Nerd Font icon (Unicode private use areas).
fn is_icon(text: &str) -> bool {
    let mut chars = text.chars();
    matches!((chars.next(), chars.next()), (Some(c), None) if matches!(c as u32, 0xE000..=0xF8FF | 0xF0000..=0x10FFFD))
}

/// Keep the configured font’s icon proportions; only fit bundled fallback glyphs.
fn fallback_icon(text: &str, font: &Font, ts: &gpui::TextSystem) -> Option<IconGlyph> {
    let c = text.chars().next().filter(|_| is_icon(text))?;
    let id = ts.resolve_font(font);
    if ts.advance(id, px(crate::settings::font_size()), c).is_ok() {
        return None;
    }
    icon_glyph(c)
}

fn paste_image_fallback(vt: &mut vt::Vt, text: Option<&str>) -> Option<Vec<u8>> {
    // Windows console programs expect the terminal to paste clipboard text.
    if cfg!(windows) && let Some(text) = text {
        return Some(vt.paste_bytes(text));
    }
    let keystroke = Keystroke::parse("ctrl-v").ok()?;
    key_bytes(vt, &KeyDownEvent { keystroke, is_held: false, prefer_character_input: false })
}

fn synthetic_key(keys: &str) -> Result<KeyDownEvent, String> {
    let invalid = || format!("unknown terminal key {keys:?}; use one key in keys.json syntax");
    let os = if cfg!(target_os = "macos") {
        gpui::OperatingSystem::Mac
    } else if cfg!(target_os = "windows") {
        gpui::OperatingSystem::Windows
    } else {
        gpui::OperatingSystem::Linux
    };
    let mut keystroke = Keystroke::parse_with_os(keys, os).map_err(|_| invalid())?;
    let (key, shifted, base) = map_key(&keystroke.key).ok_or_else(invalid)?;
    if key == GHOSTTY_KEY_UNIDENTIFIED || keystroke.key_char.is_some() {
        return Err(invalid());
    }
    let modifiers = keystroke.modifiers;
    if !(modifiers.control || cfg!(target_os = "macos") && modifiers.platform) {
        keystroke.key_char = base.map(|base| {
            let text = if shifted || modifiers.shift {
                SHIFTED_KEYS.iter().find(|(_, unshifted)| *unshifted == base)
                    .map_or_else(|| base.to_ascii_uppercase(), |(shifted, _)| *shifted)
            } else {
                base
            };
            text.to_string()
        });
    }
    Ok(KeyDownEvent { keystroke, is_held: false, prefer_character_input: false })
}

/// What a key press sends to the program: the key described to libghostty,
/// which encodes it once, in the mode the program asked for (as Ghostty does).
fn key_bytes(vt: &mut vt::Vt, ev: &KeyDownEvent) -> Option<Vec<u8>> {
    key_bytes_with_alt_override(vt, ev, false)
}

fn key_bytes_with_alt_override(vt: &mut vt::Vt, ev: &KeyDownEvent, force_alt: bool) -> Option<Vec<u8>> {
    // GPUI sets this preference on replayed shortcut prefixes too; only
    // Windows' native composition previews defer to the text input handler.
    #[cfg(windows)]
    if ev.prefer_character_input && gpui_windows::is_native_character_input(ev) {
        return None;
    }
    let k = &ev.keystroke;
    let m = k.modifiers;
    // libghostty leaves these aliases to fixterms, but GPUI drops their
    // control text. Legacy needs explicit aliases; negotiated modes keep the chord.
    if !vt.win32.on && vt.kitty_keyboard_flags() == 0 && m.control && !m.alt && !m.platform && !m.function {
        let alias = match k.key.as_str() {
            "[" if !m.shift => Some((GHOSTTY_KEY_BRACKET_LEFT, GHOSTTY_KEY_ESCAPE)),
            "i" if !m.shift => Some((GHOSTTY_KEY_I, GHOSTTY_KEY_TAB)),
            "m" if !m.shift => Some((GHOSTTY_KEY_M, GHOSTTY_KEY_ENTER)),
            _ => None,
        };
        if let Some((key, alias)) = alias {
            let legacy = vt.encode_key(alias, 0, 0, None, None);
            return Some(control_alias_bytes(vt, key, &k.key, false, legacy));
        }
        if matches!(k.key.as_str(), "-" | "_") {
            let shifted = m.shift || k.key == "_";
            let text = if shifted { "_" } else { "-" };
            return Some(control_alias_bytes(vt, GHOSTTY_KEY_MINUS, text, shifted, vec![0x1f]));
        }
    }
    if vt.win32.on && vt.kitty_keyboard_flags() == 0 {
        if k.key == "enter" && (m.shift || m.control || m.alt) {
            return Some(crate::win32_keys::enter(m.shift, m.control, m.alt));
        }
        // ConPTY combines a bare Escape with the next key as an Alt chord.
        if k.key == "escape" {
            return Some(crate::win32_keys::escape(m.shift, m.control, m.alt));
        }
    }
    let Some((key, shifted, unshifted)) = map_key(&k.key) else {
        return k.key_char.as_ref().map(|text| text.as_bytes().to_vec());
    };
    let mut mods: GhosttyMods = 0;
    if m.shift || shifted {
        mods |= GHOSTTY_MODS_SHIFT as GhosttyMods;
    }
    if m.control {
        mods |= GHOSTTY_MODS_CTRL as GhosttyMods;
    }
    if m.alt {
        mods |= GHOSTTY_MODS_ALT as GhosttyMods;
        #[cfg(target_os = "macos")]
        if k.option_side == Some(gpui::OptionSide::Right)
            || (k.option_side == Some(gpui::OptionSide::Both) && gpui_macos::option_as_alt() == gpui_macos::OptionAsAlt::Right)
        {
            mods |= GHOSTTY_MODS_ALT_SIDE as GhosttyMods;
        }
    }
    if m.platform {
        mods |= GHOSTTY_MODS_SUPER as GhosttyMods;
    }
    let text = match k.key.as_str() {
        "space" => Some(" ".to_owned()),
        _ => k.key_char.clone(),
    };
    // macOS translates Option into text unless it is configured as Alt.
    // That text can be ASCII too (Slovenian Shift-Option-2 -> "@").
    // Other platforms keep Alt shortcuts unless they produced non-ASCII text.
    let mut consumed = mods & GHOSTTY_MODS_SHIFT as GhosttyMods;
    // A named Alt stroke carries a modifier without native Option text.
    let force_alt = force_alt && m.alt;
    let option_as_alt = force_alt || {
        #[cfg(target_os = "macos")]
        { gpui_macos::option_as_alt().uses_alt(k.option_side) }
        #[cfg(not(target_os = "macos"))]
        { false }
    };
    if m.alt && !option_as_alt && text.as_deref().is_some_and(|t| !t.is_empty() && (cfg!(target_os = "macos") || !t.is_ascii())) {
        consumed |= GHOSTTY_MODS_ALT as GhosttyMods;
    }
    Some(vt.encode_key_with_alt_override(key, mods, consumed, text.as_deref(), unshifted, force_alt))
}

fn control_alias_bytes(vt: &mut vt::Vt, key: GhosttyKey, text: &str, shifted: bool, legacy: Vec<u8>) -> Vec<u8> {
    // libghostty has no mode-2 getter. Probe with printable base text so its
    // encoder can preserve the chord when modifyOtherKeys requests CSI 27.
    let mods = GHOSTTY_MODS_CTRL as GhosttyMods | if shifted { GHOSTTY_MODS_SHIFT as GhosttyMods } else { 0 };
    let encoded = vt.encode_key(key, mods, 0, Some(text), text.chars().next());
    if encoded.starts_with(b"\x1b[27;") { encoded } else { legacy }
}

const SHIFTED_KEYS: &[(char, char)] = &[
    ('~', '`'), ('!', '1'), ('@', '2'), ('#', '3'), ('$', '4'), ('%', '5'), ('^', '6'), ('&', '7'),
    ('*', '8'), ('(', '9'), (')', '0'), ('_', '-'), ('+', '='), ('{', '['), ('}', ']'), ('|', '\\'),
    (':', ';'), ('"', '\''), ('<', ','), ('>', '.'), ('?', '/'),
];

fn map_key(key: &str) -> Option<(GhosttyKey, bool, Option<char>)> {
    let named = match key {
        "enter" => GHOSTTY_KEY_ENTER,
        "tab" => GHOSTTY_KEY_TAB,
        "escape" => GHOSTTY_KEY_ESCAPE,
        "backspace" => GHOSTTY_KEY_BACKSPACE,
        "space" => return Some((GHOSTTY_KEY_SPACE, false, Some(' '))),
        "delete" => GHOSTTY_KEY_DELETE,
        "insert" => GHOSTTY_KEY_INSERT,
        "home" => GHOSTTY_KEY_HOME,
        "end" => GHOSTTY_KEY_END,
        "pageup" => GHOSTTY_KEY_PAGE_UP,
        "pagedown" => GHOSTTY_KEY_PAGE_DOWN,
        "up" => GHOSTTY_KEY_ARROW_UP,
        "down" => GHOSTTY_KEY_ARROW_DOWN,
        "left" => GHOSTTY_KEY_ARROW_LEFT,
        "right" => GHOSTTY_KEY_ARROW_RIGHT,
        _ => GHOSTTY_KEY_UNIDENTIFIED,
    };
    if named != GHOSTTY_KEY_UNIDENTIFIED {
        return Some((named, false, None));
    }
    // C enums are int on Linux and unsigned on macOS, so offsets take the constants' own type.
    if let Some(n) = key.strip_prefix('f').and_then(|n| n.parse::<u8>().ok())
        && (1..=12).contains(&n)
    {
        return Some((GHOSTTY_KEY_F1 + (n - 1) as GhosttyKey, false, None));
    }
    let mut chars = key.chars();
    let (Some(c), None) = (chars.next(), chars.next()) else { return None };
    let (base, shifted) = match SHIFTED_KEYS.iter().find(|(s, _)| *s == c) {
        Some((_, b)) => (*b, true),
        None => (c, false),
    };
    let code = match base {
        'a'..='z' => GHOSTTY_KEY_A + (base as u8 - b'a') as GhosttyKey,
        '0'..='9' => GHOSTTY_KEY_DIGIT_0 + (base as u8 - b'0') as GhosttyKey,
        '`' => GHOSTTY_KEY_BACKQUOTE,
        '\\' => GHOSTTY_KEY_BACKSLASH,
        '[' => GHOSTTY_KEY_BRACKET_LEFT,
        ']' => GHOSTTY_KEY_BRACKET_RIGHT,
        ',' => GHOSTTY_KEY_COMMA,
        '=' => GHOSTTY_KEY_EQUAL,
        '-' => GHOSTTY_KEY_MINUS,
        '.' => GHOSTTY_KEY_PERIOD,
        '\'' => GHOSTTY_KEY_QUOTE,
        ';' => GHOSTTY_KEY_SEMICOLON,
        '/' => GHOSTTY_KEY_SLASH,
        _ => GHOSTTY_KEY_UNIDENTIFIED,
    };
    Some((code, shifted, Some(base)))
}

fn ligature_features(enabled: bool) -> FontFeatures {
    static FEATURES: std::sync::LazyLock<[FontFeatures; 2]> = std::sync::LazyLock::new(|| {
        [0, 1].map(|value| FontFeatures(Arc::new(vec![("calt".into(), value), ("liga".into(), value), ("dlig".into(), 0)])))
    });
    FEATURES[usize::from(enabled)].clone()
}

fn cell_font(bold: bool, italic: bool) -> Font {
    let mut f = font(crate::settings::terminal_font());
    f.features = ligature_features(false);
    let s = crate::settings::get();
    let weight = if bold { s.font_weight_bold } else { s.font_weight }.clamp(100, 900);
    f.weight = FontWeight(weight as f32);
    f.style = if italic { FontStyle::Italic } else { FontStyle::Normal };
    f
}

// JetBrains Mono joins punctuation, so ordinary ASCII output can keep using
// the ligatures-off font even when the setting is enabled.
fn needs_ligatures(text: &str, font: &Font) -> bool {
    font.family.as_ref() != crate::settings::DEFAULT_FONT
        || !text.is_ascii()
        || text.as_bytes().windows(2).any(|pair| pair[0].is_ascii_punctuation() && pair[1].is_ascii_punctuation())
}

#[derive(Clone, Copy, Debug)]
struct CellMetrics {
    size: Size<Pixels>,
    /// How far every glyph moves right in its cell, as Ghostty's `renderGlyph` (`glyph_x`).
    glyph_x: Pixels,
    baseline: Pixels,
    underline: Pixels,
    underline_thickness: Pixels,
    strike: Pixels,
    strike_thickness: Pixels,
}

fn cell_metrics(window: &Window) -> CellMetrics {
    let ts = window.text_system();
    let id = ts.resolve_font(&cell_font(false, false));
    let (fs, scale) = (crate::settings::font_size(), window.scale_factor());
    // Asked for on every frame; changes with the font, size, scale, line height or cell width.
    thread_local!(static LAST: Cell<Option<((FontId, u32, u32, u32, u32), CellMetrics)>> = const { Cell::new(None) });
    let s = crate::settings::get();
    let (line_height, cell_width) = (s.terminal_line_height, s.terminal_cell_width);
    let key = (id, fs.to_bits(), scale.to_bits(), line_height.to_bits(), cell_width.to_bits());
    if let Some((_, metrics)) = LAST.get().filter(|(last, _)| *last == key) {
        return metrics;
    }
    let metrics = font_cell_metrics(ts, id, fs, scale, line_height, cell_width);
    LAST.set(Some((key, metrics)));
    metrics
}

fn font_cell_metrics(ts: &WindowTextSystem, id: FontId, fs: f32, scale: f32, line_height: f32, cell_width: f32) -> CellMetrics {
    // FreeType uses integer y_ppem for metrics; CoreText uses the requested size.
    let em = if cfg!(target_os = "macos") { fs * scale } else { (fs * scale).round().max(1.0) };
    let metrics = ts.font_metrics(id);
    let unit = em / metrics.units_per_em.max(1) as f32;
    let hhea_data = ts.font_table(id, *b"hhea");
    let os2_data = ts.font_table(id, *b"OS/2");
    let post_data = ts.font_table(id, *b"post");
    let hhea = hhea_data.as_deref().and_then(ttf_parser::hhea::Table::parse);
    let os2 = os2_data.as_deref().and_then(ttf_parser::os2::Table::parse);
    let post = post_data.as_deref().and_then(ttf_parser::post::Table::parse);
    // Match Ghostty's hhea / USE_TYPO_METRICS / typo / Windows fallback order.
    let (ascent, descent, gap) = if let Some(hhea) = hhea {
        if let Some(os2) = os2 {
            if os2.use_typographic_metrics() {
                (os2.typographic_ascender() as f32, os2.typographic_descender() as f32, os2.typographic_line_gap() as f32)
            } else if hhea.ascender != 0 || hhea.descender != 0 {
                (hhea.ascender as f32, hhea.descender as f32, hhea.line_gap as f32)
            } else if os2.typographic_ascender() != 0 || os2.typographic_descender() != 0 {
                (os2.typographic_ascender() as f32, os2.typographic_descender() as f32, os2.typographic_line_gap() as f32)
            } else {
                (os2.windows_ascender() as f32, -(os2.windows_descender() as f32), 0.0)
            }
        } else {
            (hhea.ascender as f32, hhea.descender as f32, hhea.line_gap as f32)
        }
    } else {
        (metrics.ascent, metrics.descent, metrics.line_gap)
    };
    let face_height = (ascent - descent + gap) * unit;
    let height = face_height.round().max(1.0);
    let baseline_bottom = (gap * unit / 2.0 - descent * unit - (height - face_height) / 2.0).round();
    let baseline = height - baseline_bottom;
    let face_baseline = gap * unit / 2.0 - descent * unit;
    let (height, top) = adjusted_cell_height(height, face_height, baseline_bottom - face_baseline, line_height);
    let baseline = baseline + top;
    let measured_height = |ch| ts.typographic_bounds(id, px(metrics.units_per_em as f32), ch).ok()
        .map(|b| f32::from(b.size.height)).filter(|h| *h > 0.0);
    let ex = os2.and_then(|o| o.x_height()).filter(|h| *h > 0).map(|h| h as f32)
        .or_else(|| measured_height('x')).unwrap_or_else(|| {
            let cap = os2.and_then(|o| o.capital_height()).filter(|h| *h > 0).map(|h| h as f32)
                .or_else(|| measured_height('H')).unwrap_or(ascent * 0.75);
            cap * 0.75
        });
    let ul = post.map(|p| p.underline_metrics);
    let st = os2.map(|o| o.strikeout_metrics());
    let ul_thick = ul.filter(|m| m.thickness > 0).map_or(ex * unit * 0.15, |m| m.thickness as f32 * unit);
    let st_thick = st.filter(|m| m.thickness > 0).map_or(ul_thick, |m| m.thickness as f32 * unit);
    let ul_pos = ul.filter(|m| m.thickness != 0 || m.position != 0).map_or(-ul_thick, |m| m.position as f32 * unit);
    let st_pos = st.filter(|m| m.thickness != 0 || m.position != 0).map_or((ex * unit + st_thick) * 0.5, |m| m.position as f32 * unit);
    let face_width = (' '..='~').filter_map(|c| ts.advance(id, px(fs * scale), c).ok())
        .map(|s| f32::from(s.width)).reduce(f32::max).unwrap_or(fs * scale * 0.6);
    // As Ghostty's adjust-cell-width: scale the rounded cell; glyph_x re-centres the face in it.
    let width = adjusted_cell_width(face_width.round().max(1.0), cell_width);
    CellMetrics {
        size: size(px(width / scale), px(height / scale)),
        glyph_x: px(glyph_x(width, face_width) / scale),
        baseline: px(baseline / scale),
        underline: px((baseline - ul_pos).round() / scale),
        underline_thickness: px(ul_thick.ceil().max(1.0) / scale),
        strike: px((baseline - st_pos).round() / scale),
        strike_thickness: px(st_thick.ceil().max(1.0) / scale),
    }
}

// Ghostty's `Metrics` modifier: the cell times (1 + percent / 100) in f64, rounded. Taking the
// product in f32 from the multiplier can land on the other side of a half pixel (30 px at 1.05).
fn adjusted_cell_width(width: f32, multiplier: f32) -> f32 {
    let percent = ((f64::from(multiplier) - 1.0) * 100.0 * 1e4).round() / 1e4;
    ((f64::from(width) * (1.0 + percent / 100.0)).round() as f32).max(1.0)
}

// Ghostty puts an odd extra pixel on the edge that best centres the face.
fn adjusted_cell_height(height: f32, face_height: f32, face_y: f32, multiplier: f32) -> (f32, f32) {
    let adjusted = (height * multiplier).round().max(1.0);
    let half = (adjusted - height) / 2.0;
    let top = if face_y - (height - face_height) / 2.0 > 0.0 { half.ceil() } else { half.floor() };
    (adjusted, top)
}

pub fn cell_size(window: &Window) -> Size<Pixels> {
    cell_metrics(window).size
}

/// Ghostty's re-centring of glyphs in their cells (`renderGlyph`), in device
/// pixels: half the cell's difference from the face's unrounded advance.
/// CoreText (`font/face/coretext.zig`) keeps, when the cell is the narrower,
/// only the part under a whole pixel, so glyphs keep their subpixel phase
/// without sliding a pixel left; FreeType (`font/face/freetype.zig`) moves
/// only into a wider cell, by whole pixels, to keep hinting.
fn glyph_x(cell_width: f32, face_width: f32) -> f32 {
    let dx = (cell_width - face_width) / 2.0;
    if cfg!(target_os = "macos") {
        if dx < 0.0 { dx - dx.trunc() } else { dx }
    } else if dx > 0.0 {
        dx.round()
    } else {
        0.0
    }
}

/// Where a cell's shaped text paints from: its baseline on the cell's, moved across by `glyph_x`.
fn text_origin(line: &ShapedLine, origin: Point<Pixels>, metrics: CellMetrics) -> Point<Pixels> {
    let gpui_baseline = (metrics.size.height - line.ascent - line.descent) / 2.0 + line.ascent;
    origin + point(metrics.glyph_x, metrics.baseline - gpui_baseline)
}

fn paint_cell_text(line: &ShapedLine, origin: Point<Pixels>, metrics: CellMetrics, window: &mut Window, cx: &mut App) {
    let origin = text_origin(line, origin, metrics);
    let _ = line.paint(origin, metrics.size.height, TextAlign::Left, None, window, cx);
}

// Force-width shaping moves glyph origins, but does not resize fallback glyphs.
fn fallback_size(c: &vt::Cell, font: &Font, width: Pixels, ts: &gpui::WindowTextSystem) -> Option<Pixels> {
    if c.wide || c.text.is_ascii() {
        return None;
    }
    let first = c.text.chars().next()?;
    let size = px(crate::settings::font_size());
    let primary = ts.resolve_font(font);
    if ts.advance(primary, size, first).is_ok() {
        return None;
    }
    let run = TextRun { len: c.text.len(), font: font.clone(), ..Default::default() };
    let line = ts.shape_line(c.text.clone().into(), size, &[run], None);
    (line.width() > width).then(|| size * f32::from(width) / f32::from(line.width()))
}

struct BidiRow {
    cells: Vec<vt::Cell>,
    map: Vec<usize>,
    rtl: Vec<bool>,
}

/// Visual order of a row with right-to-left text. The map and direction are
/// indexed by visual column.
/// Each paragraph between runs of box-drawing characters has a left-to-right
/// base direction (as WezTerm's AutoLeftToRight), and those runs never move, so
/// table frames keep their columns. A wide character moves with its tail cell.
fn bidi_row(row: &[vt::Cell]) -> Option<BidiRow> {
    if !row.iter().any(|c| c.text.chars().any(|ch| !ch.is_ascii() && starts_right_to_left(ch))) {
        return None;
    }
    let mut cells = row.to_vec();
    let mut map: Vec<usize> = (0..row.len()).collect();
    let mut rtl = vec![false; row.len()];
    let mut changed = false;
    let mut start = 0;
    while start < row.len() {
        if is_box_drawing(&row[start]) {
            start += 1;
            continue;
        }
        let mut end = start;
        while end < row.len() && !is_box_drawing(&row[end]) {
            end += 1;
        }
        changed |= reorder_paragraph(row, &mut cells, start..end, &mut map, &mut rtl);
        start = end;
    }
    if !changed && !rtl.contains(&true) {
        return None;
    }
    let cells = map.iter().map(|&logical| cells[logical].clone()).collect();
    Some(BidiRow { cells, map, rtl })
}

/// Resolves one paragraph of `row`: mirrors single brackets at right-to-left
/// levels in `cells`, and writes its visual order and directions. Returns
/// whether the displayed cells changed.
fn reorder_paragraph(row: &[vt::Cell], cells: &mut [vt::Cell], range: std::ops::Range<usize>, map: &mut [usize], rtl: &mut [bool]) -> bool {
    // Each unit is the cell range of one grapheme; a wide tail joins its head.
    let mut units: Vec<(usize, usize)> = Vec::new();
    let mut offsets = Vec::new();
    let mut text = String::new();
    for index in range.clone() {
        if index > range.start && row[index - 1].wide && row[index].text.is_empty()
            && let Some(unit) = units.last_mut()
        {
            unit.1 = index + 1;
            continue;
        }
        offsets.push(text.len());
        units.push((index, index + 1));
        text.push_str(if row[index].text.is_empty() { " " } else { &row[index].text });
    }

    let info = unicode_bidi::ParagraphBidiInfo::new(&text, Some(unicode_bidi::Level::ltr()));
    if !info.has_rtl() {
        return false;
    }
    let levels = info.reordered_levels(0..text.len());
    let unit_levels: Vec<unicode_bidi::Level> = offsets.iter().map(|&offset| levels[offset]).collect();

    let mut mirrored = false;
    for (&(first, end), level) in units.iter().zip(&unit_levels) {
        if !level.is_rtl() || end - first != 1 {
            continue;
        }
        let mut chars = row[first].text.chars();
        if let (Some(c), None) = (chars.next(), chars.next())
            && let Some(mirror) = mirrored_bracket(c)
        {
            cells[first].text = mirror.to_string();
            mirrored = true;
        }
    }

    let mut column = range.start;
    let mut moved = false;
    for logical in unicode_bidi::ParagraphBidiInfo::reorder_visual(&unit_levels) {
        let (first, end) = units[logical];
        for cell in first..end {
            moved |= cell != column;
            map[column] = cell;
            rtl[column] = unit_levels[logical].is_rtl();
            column += 1;
        }
    }
    moved || mirrored
}

fn starts_right_to_left(c: char) -> bool {
    use unicode_bidi::BidiClass::*;
    matches!(unicode_bidi::bidi_class(c), R | AL | AN | RLE | RLO | RLI | FSI)
}

fn is_box_drawing(cell: &vt::Cell) -> bool {
    cell.text.chars().next().is_some_and(|c| ('\u{2500}'..='\u{259F}').contains(&c))
}

/// Rule L4 for common paired brackets (Bidi_Mirroring_Glyph).
fn mirrored_bracket(c: char) -> Option<char> {
    Some(match c {
        '(' => ')',
        ')' => '(',
        '[' => ']',
        ']' => '[',
        '{' => '}',
        '}' => '{',
        '<' => '>',
        '>' => '<',
        '«' => '»',
        '»' => '«',
        '‹' => '›',
        '›' => '‹',
        _ => return None,
    })
}

/// Moves a pointer's x (in any unit; `cell_w` is one cell) from the visual column
/// it is over to the logical cell shown there. Selection reflects the offset
/// in RTL cells because their leading and trailing edges swap.
fn bidi_shift_x(row: &[vt::Cell], x: f32, cell_w: f32, mirror_fraction: bool) -> f32 {
    if cell_w <= 0.0 || x < 0.0 {
        return x;
    }
    let col = (x / cell_w) as usize;
    let Some(visual) = bidi_row(row) else { return x };
    let Some(&logical) = visual.map.get(col) else { return x };
    if mirror_fraction && visual.rtl[col] {
        let offset = x - col as f32 * cell_w;
        let start = logical as f32 * cell_w;
        let end = (logical + 1) as f32 * cell_w;
        let mut shifted = (end - offset).clamp(start, end.next_down());
        // With fractional widths, dividing a rounded edge can still land in the next cell.
        while (shifted / cell_w) as usize > logical {
            shifted = shifted.next_down();
        }
        while ((shifted / cell_w) as usize) < logical {
            shifted = shifted.next_up();
        }
        return shifted;
    }
    x + (logical as f32 - col as f32) * cell_w
}

/// The visual column of each logical column in `from..=to`, merged into
/// inclusive runs of neighbouring columns (a reordered span may split in two).
fn bidi_visual_runs(map: &[usize], from: usize, to: usize) -> Vec<(usize, usize)> {
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for (column, &logical) in map.iter().enumerate() {
        if !(from..=to).contains(&logical) {
            continue;
        }
        match runs.last_mut() {
            Some(last) if last.1 + 1 == column => last.1 = column,
            _ => runs.push((column, column)),
        }
    }
    if runs.is_empty() {
        runs.push((from, to));
    }
    runs
}

/// A cell holding only right-to-left letters (Hebrew, Arabic), which a shaper
/// joins or places by their logical neighbours.
fn is_rtl_letter(cell: &vt::Cell) -> bool {
    !cell.wide && !cell.text.is_empty() && cell.text.chars().next().is_some_and(|c| matches!(unicode_bidi::bidi_class(c), unicode_bidi::BidiClass::R | unicode_bidi::BidiClass::AL))
}

/// The order in which the cells `range` of a visual row go to the shaper. A
/// stretch of right-to-left letters, which `map` shows in reverse, goes in
/// logical order: Arabic letters take their joined form from the letters
/// before and after them in reading order, and the shaper applies its own bidi.
fn bidi_shaping_order(row: &[vt::Cell], range: std::ops::Range<usize>, map: Option<&[usize]>) -> Vec<usize> {
    let Some(map) = map else { return range.collect() };
    let mut order = Vec::with_capacity(range.len());
    let mut i = range.start;
    while i < range.end {
        let mut j = i;
        if is_rtl_letter(&row[i]) {
            while j + 1 < range.end && is_rtl_letter(&row[j + 1]) && map[j + 1] + 1 == map[j] {
                j += 1;
            }
        }
        if j > i {
            order.extend((i..=j).rev());
        } else {
            order.push(i);
        }
        i = j + 1;
    }
    order
}

/// One piece of a row's drawing, in cells from the row's start.
enum RowOp {
    Bg { from: usize, to: usize, color: Hsla, selected: bool },
    Sprite { x: usize, text: String, color: Hsla },
    Icon { x: usize, offset: Point<Pixels>, font: FontId, glyph: GlyphId, size: Pixels, color: Hsla },
    Text { x: usize, line: ShapedLine },
    /// An underline in its style and color, a strikethrough in the text's color.
    Decoration { from: usize, to: usize, underline: Option<(vt::Underline, Hsla)>, strike: Option<Hsla> },
}

/// A row's drawing as last painted, with the cells and ligature cursor column
/// it was built from.
struct PaintedRow {
    cells: Rc<Vec<vt::Cell>>,
    cursor: Option<usize>,
    ops: Vec<RowOp>,
}

/// This frame's row drawings: a row that is the same `Rc` as one painted last
/// frame (`Vt::frame` keeps a row that didn't change, even when it moved) with
/// the same cursor column keeps its drawing; only the others are `build`.
/// Drawings are in cells from the row's start, so they move with their row.
fn keep_rows(
    last: Vec<PaintedRow>,
    rows: &[Rc<Vec<vt::Cell>>],
    cursor: Option<(u16, u16)>,
    mut build: impl FnMut(&[vt::Cell], Option<usize>) -> Vec<RowOp>,
) -> Vec<PaintedRow> {
    let mut kept: HashMap<_, _> =
        last.into_iter().map(|p| ((Rc::as_ptr(&p.cells), p.cursor), p.ops)).collect();
    rows.iter()
        .enumerate()
        .map(|(y, row)| {
            let column = cursor.filter(|(_, cy)| *cy as usize == y).map(|(x, _)| x as usize);
            let ops = kept.remove(&(Rc::as_ptr(row), column)).unwrap_or_else(|| build(row, column));
            PaintedRow { cells: row.clone(), cursor: column, ops }
        })
        .collect()
}

/// A row's drawing: its backgrounds, merged into runs of one color, then its
/// text in runs of one style (wide characters, sprites and icons on their own),
/// then its underlines and strikethroughs.
fn row_ops(row: &[vt::Cell], cell: Size<Pixels>, cursor: Option<usize>, window: &mut Window) -> Vec<RowOp> {
    crate::bench::count(&crate::bench::ROWS);
    // Right-to-left text is drawn in visual order; the cursor follows its cell.
    let settings = crate::settings::get();
    let visual = if settings.terminal_rtl { bidi_row(row) } else { None };
    let (row, cursor) = match &visual {
        Some(BidiRow { cells, map, .. }) => (cells.as_slice(), cursor.and_then(|c| map.iter().position(|&l| l == c))),
        None => (row, cursor),
    };
    let map = visual.as_ref().map(|visual| visual.map.as_slice());
    let ligatures = settings.font_ligatures;
    let mut ops = Vec::new();
    let mut x = 0;
    while x < row.len() {
        let Some(bg) = row[x].painted_bg() else {
            x += 1;
            continue;
        };
        let start = x;
        let selected = row[x].selection_bg.is_some();
        while x < row.len() && row[x].painted_bg() == Some(bg) && row[x].selection_bg.is_some() == selected {
            x += 1;
        }
        ops.push(RowOp::Bg { from: start, to: x, color: hsla(bg), selected });
    }
    let mut x = 0;
    while x < row.len() {
        let start = x;
        let c = &row[start];
        // Consume the first cell before dispatch: every path must make progress,
        // even when a private-use character has no bundled icon glyph.
        x += 1;
        if c.text.is_empty() && c.underline.is_none() && !c.strike {
            continue;
        }
        let color = cell_color(c);
        if crate::sprites::is_sprite(&c.text) {
            ops.push(RowOp::Sprite { x: start, text: c.text.clone(), color });
            continue;
        }
        let mut text_font = cell_font(c.bold, c.italic);
        if let Some(icon) = fallback_icon(&c.text, &text_font, window.text_system()) {
            // Fit missing icons from the bundled font by their outlines:
            // centered, as tall as fits, two cells wide when a space
            // follows (prompts, statuslines, file trees).
            let room = if row.get(x).is_none_or(|d| d.text.trim().is_empty()) { 2.0 } else { 1.0 };
            let (w, h) = (f32::from(cell.width) * room, f32::from(cell.height));
            let (gw, gh) = ((icon.x1 - icon.x0).max(1.0), (icon.y1 - icon.y0).max(1.0));
            // Up to ~1.5 cells of two, so it doesn't touch the next word.
            let scale = (w * if room > 1.0 { 0.75 } else { 0.9 } / gw).min(h * 0.72 / gh);
            // Centered in its own cell; a wider icon starts at the cell
            // and spills into the space after it.
            let cw = f32::from(cell.width);
            let left = ((cw - gw * scale) / 2.0).max(0.0) - icon.x0 * scale;
            let baseline = (h - gh * scale) / 2.0 + icon.y1 * scale;
            let font = window.text_system().resolve_font(&font(crate::settings::SYMBOLS_FONT));
            let size = px(scale * icon.units_per_em);
            ops.push(RowOp::Icon { x: start, offset: point(px(left), px(baseline)), font, glyph: GlyphId(icon.id), size, color });
            continue;
        }
        let fitted_size = fallback_size(c, &text_font, cell.width, window.text_system());
        let mut text = if c.text.is_empty() { " ".to_owned() } else { c.text.clone() };
        let mut positions = vec![(0, px(0.0))];
        // Shape the cursor cell separately, so its plain glyph doesn't cover a ligature.
        if !c.wide && fitted_size.is_none() && cursor != Some(start) {
            while x < row.len() {
                let d = &row[x];
                let same = !d.wide
                    && (!ligatures || d.painted_bg() == c.painted_bg())
                    && d.fg == c.fg
                    && d.bold == c.bold
                    && d.italic == c.italic
                    && d.faint == c.faint
                    && d.underline == c.underline
                    && d.strike == c.strike;
                // Bundled fallback icons are fitted separately from the text run.
                if !same || cursor == Some(x) || (d.text.is_empty() && d.underline.is_none() && !d.strike) || crate::sprites::is_sprite(&d.text) || fallback_icon(&d.text, &text_font, window.text_system()).is_some() || fallback_size(d, &text_font, cell.width, window.text_system()).is_some() {
                    break;
                }
                positions.push((text.len(), cell.width * (x - start) as f32));
                text.push_str(if d.text.is_empty() { " " } else { &d.text });
                x += 1;
            }
        }
        // Right-to-left letters are shaped in reading order (Arabic joining) and each
        // glyph is placed in the cell where its letter shows.
        if map.is_some() && x - start > 1 {
            let order = bidi_shaping_order(row, start..x, map);
            if order.iter().zip(start..x).any(|(a, b)| *a != b) {
                text.clear();
                positions.clear();
                for index in order {
                    positions.push((text.len(), cell.width * (index - start) as f32));
                    text.push_str(if row[index].text.is_empty() { " " } else { &row[index].text });
                }
            }
        }
        if text.trim_matches(' ').is_empty() && c.underline.is_none() && !c.strike {
            continue;
        }
        if ligatures && needs_ligatures(&text, &text_font) {
            text_font.features = ligature_features(true);
        }
        let run = TextRun {
            len: text.len(),
            font: text_font,
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let width = cell.width * if c.wide { 2.0 } else { (x - start) as f32 };
        let line = window.text_system().shape_line(text.into(), fitted_size.unwrap_or_else(|| px(crate::settings::font_size())), &[run], None)
            .with_cell_positions(&positions, width);
        ops.push(RowOp::Text { x: start, line });
    }
    row_decorations(row, &mut ops);
    ops
}

/// A cell's text color, dimmed when faint.
fn cell_color(c: &vt::Cell) -> Hsla {
    hsla(c.fg).opacity(if c.faint { 0.6 } else { 1.0 })
}

/// A row's underlines and strikethroughs, from its cells alone, so sprites,
/// icons and blanks get them too. Neighbours that look the same share one.
fn row_decorations(row: &[vt::Cell], ops: &mut Vec<RowOp>) {
    let mut x = 0;
    while x < row.len() {
        let c = &row[x];
        let start = x;
        x += if c.wide { 2 } else { 1 };
        if c.underline.is_none() && !c.strike {
            continue;
        }
        let color = cell_color(c);
        let underline = c.underline.map(|s| (s, c.underline_color.map_or(color, |u| hsla(u).opacity(color.a))));
        let strike = c.strike.then_some(color);
        match ops.last_mut() {
            Some(RowOp::Decoration { to, underline: u, strike: s, .. }) if *to == start && *u == underline && *s == strike => *to = x,
            _ => ops.push(RowOp::Decoration { from: start, to: x, underline, strike }),
        }
    }
}

/// The find field's editor colors, following the theme at open time.
fn find_input_style() -> InputEditorStyle {
    InputEditorStyle {
        foreground: crate::settings::color("foreground"),
        muted_foreground: crate::settings::color("muted"),
        background: crate::settings::color("input"),
        border: crate::settings::color("border"),
        selection: crate::settings::color("selection"),
        caret: crate::settings::color("foreground"),
        ..InputEditorStyle::default()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GridEdge {
    Top,
    Bottom,
    Left,
    Right,
}

const BAND_CELLS: usize = 4;

#[cfg(test)]
mod padding_tests;

fn padding_background(frame: &vt::Frame, previous: Option<Option<Rgb>>) -> Option<Option<Rgb>> {
    let (top, rest) = frame.rows.split_first()?;
    if let Some(previous) = previous {
        let (bottom, middle) = rest.split_last().map_or((&[][..], rest), |(row, rest)| (row.as_slice(), rest));
        let perimeter = top.iter().chain(bottom).chain(middle.iter().flat_map(|row| {
            row.first().into_iter().chain(row.last().filter(|_| row.len() > 1))
        }));
        let (matches, total) = perimeter.fold((0, 0), |(matches, total), cell| {
            (matches + usize::from(cell.bg == previous), total + 1)
        });
        // A popup can cover the interior without changing the surrounding surface.
        if matches >= BAND_CELLS && matches * 5 >= total * 4 {
            return Some(previous);
        }
    }

    let cells = || frame.rows.iter().flat_map(|row| row.iter());
    let (mut candidate, mut votes, mut retained, mut total) = (None, 0, 0, 0);
    for cell in cells() {
        total += 1;
        retained += usize::from(Some(cell.bg) == previous);
        if votes == 0 {
            (candidate, votes) = (cell.bg, 1);
        } else if cell.bg == candidate {
            votes += 1;
        } else {
            votes -= 1;
        }
    }
    if retained >= BAND_CELLS && retained * 10 >= total * 7 {
        return previous;
    }
    let matches = cells().filter(|cell| cell.bg == candidate).count();
    (matches >= BAND_CELLS && matches * 5 >= total * 4).then_some(candidate)
}

fn padding_edge_band(len: usize, background: impl Fn(usize) -> Option<Rgb>, base: Option<Rgb>) -> Option<Option<Rgb>> {
    let mut band = None;
    let mut previous_accent = false;
    let mut from = 0;
    while from < len {
        let color = background(from);
        let mut end = from + 1;
        while end < len && background(end) == color {
            end += 1;
        }
        let accent = end - from < BAND_CELLS;
        if accent {
            // Gaps in an edge row separate controls, even if the controls share a color.
            if color.is_none() || color == base || previous_accent {
                return None;
            }
        } else if band.is_some_and(|band| band != color) {
            return None;
        } else {
            band = Some(color);
        }
        previous_accent = accent;
        from = end;
    }
    band
}

fn padding_runs(frame: &vt::Frame, base: Option<Rgb>, mut paint: impl FnMut(GridEdge, std::ops::Range<usize>, Hsla)) {
    use GridEdge::*;
    let Some(first) = frame.rows.first().filter(|row| !row.is_empty()) else { return };
    let rows = frame.rows.len();
    let cols = first.len();
    let top = padding_edge_band(cols, |x| first[x].bg, base).unwrap_or(base);
    let bottom = padding_edge_band(cols, |x| frame.rows[rows - 1].get(x).and_then(|cell| cell.bg), base).unwrap_or(base);
    if let Some(color) = top {
        paint(Top, 0..cols, hsla(color));
    }
    if let Some(color) = bottom {
        paint(Bottom, 0..cols, hsla(color));
    }
    for (edge, x) in [(Left, 0), (Right, cols - 1)] {
        // A full-width bar also covers the side margins beside its first or last row.
        let start = usize::from(top != base);
        let end = rows.saturating_sub(usize::from(bottom != base)).max(start);
        let side = padding_edge_band(end - start, |y| frame.rows[start + y].get(x).and_then(|cell| cell.bg), base).unwrap_or(base);
        if let Some(color) = top.filter(|_| start > 0) {
            paint(edge, 0..start, hsla(color));
        }
        if let Some(color) = side.filter(|_| start < end) {
            paint(edge, start..end, hsla(color));
        }
        if let Some(color) = bottom.filter(|_| end < rows) {
            paint(edge, end..rows, hsla(color));
        }
    }
}

fn paint_size_hatch(pane: Bounds<Pixels>, content: Bounds<Pixels>, window: &mut Window) {
    let border = crate::settings::color("border");
    let hatch = |bounds: Bounds<Pixels>, window: &mut Window| {
        let mut path = PathBuilder::stroke(px(0.75));
        let mut x = bounds.left() - bounds.size.height;
        // Keep the diagonal phase constant across both clipped strips.
        x -= px(f32::from(x + bounds.bottom() - pane.left() - pane.top()).rem_euclid(10.0));
        while x < bounds.right() {
            path.move_to(point(x, bounds.bottom()));
            path.line_to(point(x + bounds.size.height, bounds.top()));
            x += px(10.0);
        }
        if let Ok(path) = path.build() {
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                window.paint_path(path, border.opacity(0.42));
            });
        }
    };
    if content.right() < pane.right() {
        let unused = Bounds::from_corners(point(content.right(), pane.top()), point(pane.right(), content.bottom()));
        hatch(unused, window);
        window.paint_quad(fill(Bounds::new(unused.origin, size(px(1.0), unused.size.height)), border));
    }
    if content.bottom() < pane.bottom() {
        let unused = Bounds::from_corners(point(pane.left(), content.bottom()), pane.bottom_right());
        hatch(unused, window);
        let edge_width = (content.size.width + px(1.0)).min(unused.size.width);
        window.paint_quad(fill(Bounds::new(unused.origin, size(edge_width, px(1.0))), border));
    }
}

fn paint_grid(bounds: Bounds<Pixels>, grid: &Rc<RefCell<Grid>>, focused: bool, frame: Option<vt::Frame>, window: &mut Window, cx: &mut App) {
    #[derive(PartialEq)]
    enum ImageLayer {
        BelowBackground,
        BelowText,
        AboveText,
    }

    crate::bench::count(&crate::bench::GRID);
    let mut g = grid.borrow_mut();
    let cell = g.cell;
    let metrics = cell_metrics(window);
    let (pad_x, pad_y) = pad();
    // Rows rarely fill the height exactly: split what's left above and below.
    let spare = (f32::from(bounds.size.height) - 2.0 * pad_y - f32::from(cell.height) * g.vt.rows as f32).max(0.0);
    let scale = window.scale_factor();
    let guard = g.scroll_offset != 0.0;
    let frame = if guard { g.vt.frame_with_overscan(true) } else { frame.unwrap_or_else(|| g.vt.frame()) };
    if guard && frame.rows.len() <= usize::from(g.vt.rows) { g.cancel_smooth_scroll(); }
    let padding = g.padding.as_ref().filter(|_| frame.alt_screen).map(|padding| padding.choice.flatten());
    let snap = |v: Pixels| px((f32::from(v) * scale).round() / scale);
    let origin = bounds.origin + point(px(pad_x), px(pad_y + (spare / 2.0).floor()));
    let base_origin = point(snap(origin.x), snap(origin.y));
    let origin = base_origin + point(px(0.0), px(g.scroll_offset));
    g.origin = origin;
    let mask = (g.scroll_offset != 0.0).then(|| ContentMask {
        bounds: Bounds::new(base_origin, size(cell.width * f32::from(g.vt.cols), cell.height * f32::from(g.vt.rows))),
    });
    let held = g.vt.render_hold_deadline().is_some();
    let viewport_cols = g.vt.cols;
    let now = g.application_epoch.elapsed();
    let application_enabled = crate::settings::get().smooth_scrolling
        && (g.vt.mouse_tracking() || g.vt.alt_screen()) && !cx.reduce_motion()
        && !link_mods(&window.modifiers()) && g.marked.is_none() && !g.vt.has_image_placements()
        && frame.search_spans.is_empty() && g.vt.selection_positions().is_none();
    let mut application_layer = if application_enabled {
        if !g.vt.render_held() {
            let mut rows = std::mem::take(&mut g.application_rows);
            rows.clear();
            rows.extend(frame.rows.iter().cloned().map(ApplicationRow));
            hide_fixed_columns(&mut rows);
            g.application_scroll.update_covered(&rows, now, application_row_anchor, application_overlay_row, uncover_application_row);
            g.application_rows = rows;
        }
        g.application_scroll.layer(now)
    } else {
        g.application_scroll.reset();
        g.application_rows.clear();
        None
    };
    if application_layer.as_ref().is_some_and(|layer| frame.cursor_cell.is_some_and(|(_, y)| layer.region.contains(&(y as usize)))) {
        g.application_scroll.finish();
        application_layer = None;
    }
    if application_layer.is_some() { window.request_animation_frame(); }
    let placements = g.vt.placements_for_paint().to_vec();
    let mut images = Vec::new();
    let mut keep = std::collections::HashSet::new();
    for p in &placements {
        let key = (p.image, p.generation, p.source);
        keep.insert(key);
        if !held
            && !g.images.contains_key(&key)
            && let Some((w, h, bgra)) = g.vt.image_bgra(p.image, p.source)
            && let Some(buf) = image::RgbaImage::from_raw(w, h, bgra)
        {
            g.images.insert(key, Arc::new(RenderImage::new(smallvec::smallvec![image::Frame::new(buf)])));
        }
        if let Some(img) = g.images.get(&key) {
            let [x, y, width, height] = p.pixel_geometry(f32::from(cell.width), f32::from(cell.height), scale);
            let pos = origin + point(px(x), px(y));
            // Placeholder runs contain no text and keep their fixed layer.
            let layer = if p.cell_pixels.is_some() || p.z >= 0 {
                ImageLayer::AboveText
            } else if p.z < i32::MIN / 2 {
                ImageLayer::BelowBackground
            } else {
                ImageLayer::BelowText
            };
            images.push((layer, Bounds::new(pos, size(px(width), px(height))), img.clone()));
        }
    }
    g.images.retain(|k, _| keep.contains(k));
    let link_spans = g.link_spans.clone();
    let marked = g.marked.clone();
    drop(g);

    window.paint_quad(fill(bounds, hsla(frame.bg).opacity(crate::settings::get().terminal_opacity)));
    let at = |x: usize, y: usize| origin + point(cell.width * x as f32, cell.height * y as f32);
    // Edges round to device pixels, so cells side by side meet without seams.
    let snap_box = |b: Bounds<Pixels>| {
        let (x0, x1) = (snap(b.origin.x), snap(b.origin.x + b.size.width));
        let (y0, y1) = (snap(b.origin.y), snap(b.origin.y + b.size.height));
        Bounds::new(point(x0, y0), size(x1 - x0, y1 - y0))
    };
    // Clip only the shifted cells. The scrollbar lives in the unshifted pane padding.
    window.with_content_mask(mask, |window| {
    let paint_images = |layer: ImageLayer, window: &mut Window| {
        for (image_layer, b, img) in &images {
            if *image_layer == layer {
                let _ = window.paint_image(*b, *b, Corners::default(), img.clone(), 0, false);
            }
        }
    };
    paint_images(ImageLayer::BelowBackground, window);
    if let Some(padding_base) = padding {
        // Match the base quad at the pane edges and the cell quads at the grid edges.
        let snap_outer = |v: Pixels| {
            let device = f32::from(v) * scale;
            px((device.abs() - 0.5).ceil().copysign(device) / scale)
        };
        let pane = Bounds::from_corners(
            point(snap_outer(bounds.left()), snap_outer(bounds.top())),
            point(snap_outer(bounds.right()), snap_outer(bounds.bottom())),
        );
        let cols = frame.rows.first().map_or(0, |row| row.len());
        let grid_end = at(cols, frame.rows.len());
        let (left, right, top, bottom) = (pane.left(), pane.right(), pane.top(), pane.bottom());
        padding_runs(&frame, padding_base, |edge, run, color| {
            let (start, end) = (run.start, run.end);
            let (a, b) = match edge {
                GridEdge::Top | GridEdge::Bottom => {
                    let x0 = if start == 0 { left } else { at(start, 0).x };
                    let x1 = if end == cols { right } else { at(end, 0).x };
                    let (y0, y1) = if edge == GridEdge::Top { (top, origin.y) } else { (grid_end.y, bottom) };
                    (point(x0, y0), point(x1, y1))
                }
                GridEdge::Left => (point(left, at(0, start).y), point(origin.x, at(0, end).y)),
                GridEdge::Right => (point(grid_end.x, at(0, start).y), point(right, at(0, end).y)),
            };
            if a.x < b.x && a.y < b.y {
                let b = snap_box(Bounds::from_corners(a, b)).intersect(&pane);
                window.paint_quad(fill(b, color));
            }
        });
    }

    // Each row's drawing is built once and painted again while the row is the
    // same: an agent's spinner line, or a line of output scrolling the screen,
    // rebuilds the rows that changed, not the whole screen.
    let settings = crate::settings::get();
    let ligatures = settings.font_ligatures;
    let cursor = frame.cursor_cell.filter(|_| ligatures);
    // The whole cell font and the bold weight, so a weight change redraws kept rows too.
    let with = (crate::settings::font_size().to_bits(), cell, cell_font(false, false), settings.font_weight_bold, crate::settings::fonts_added(), ligatures, settings.terminal_rtl);
    let mut last = std::mem::take(&mut grid.borrow_mut().painted);
    if grid.borrow().painted_with != with {
        last.clear();
    }
    // Feed outgoing rows through the same cache so a row leaving the viewport
    // keeps its shaped text, decorations and bidi order throughout the motion.
    let mut extra = Vec::new();
    let mut indices = Vec::new();
    if let Some(layer) = &application_layer {
        extra.extend_from_slice(&frame.rows);
        for (i, row) in layer.rows.iter().enumerate() {
            let y = (layer.first_row + i as isize) as usize;
            if layer.region.contains(&y) && Rc::ptr_eq(&frame.rows[y], &row.0) {
                indices.push(y);
            } else {
                indices.push(extra.len());
                extra.push(row.0.clone());
            }
        }
    }
    let rows = if extra.is_empty() { &frame.rows } else { &extra };
    let painted = keep_rows(last, rows, cursor, |row, column| row_ops(row, cell, column, window));
    let fixed = |y: usize| !application_layer.as_ref().is_some_and(|layer| layer.region.contains(&y));
    let stationary = || painted.iter().take(frame.rows.len()).enumerate().filter(|(y, _)| fixed(*y));

    let mut selection = Vec::new();
    for (y, row) in stationary() {
        for op in row.ops.iter() {
            if let RowOp::Bg { from, to, color, selected } = op {
                let b = Bounds::new(at(*from, y), size(cell.width * (to - from) as f32, cell.height));
                let quad = fill(snap_box(b), *color);
                if *selected {
                    selection.push(quad);
                } else {
                    window.paint_quad(quad);
                }
            }
        }
    }
    paint_images(ImageLayer::BelowText, window);

    // Keep selection and search highlights visible over negative-z images.
    for quad in selection {
        window.paint_quad(quad);
    }
    // Cells and columns in the frame are logical; a right-to-left row shows them reordered.
    let visual_row = |y: usize| {
        if settings.terminal_rtl { frame.rows.get(y).and_then(|row| bidi_row(row)) } else { None }
    };
    let visual_column = |x: u16, y: u16| visual_row(y as usize).and_then(|visual| visual.map.iter().position(|&l| l == x as usize)).unwrap_or(x as usize);
    for selected in [false, true] {
        for span in frame.search_spans.iter().filter(|span| span.selected == selected) {
            let y = span.row as usize;
            let Some(row) = frame.rows.get(y) else { continue };
            let start = span.start as usize;
            let end = (span.end as usize + 1).min(row.len());
            if start >= end {
                continue;
            }
            let opacity = if selected { 0.55 } else { 0.28 };
            let highlight = crate::settings::color("accent").opacity(opacity);
            let runs = visual_row(y).map(|visual| bidi_visual_runs(&visual.map, start, end - 1));
            for &(from, to) in runs.as_deref().unwrap_or(&[(start, end - 1)]) {
                let b = Bounds::new(at(from, y), size(cell.width * (to + 1 - from) as f32, cell.height));
                window.paint_quad(fill(snap_box(b), highlight));
            }
        }
    }
    let paint_row = |row: &PaintedRow, pos: Point<Pixels>, background: bool, window: &mut Window, cx: &mut App| {
        let at = |x: usize| pos + point(cell.width * x as f32, px(0.0));
        for op in row.ops.iter() {
            match op {
                RowOp::Bg { from, to, color, .. } if background => {
                    let b = Bounds::new(at(*from), size(cell.width * (to - from) as f32, cell.height));
                    window.paint_quad(fill(snap_box(b), *color));
                }
                RowOp::Bg { .. } => {}
                RowOp::Sprite { x, text, color } => crate::sprites::paint(text, Bounds::new(at(*x), cell), *color, window),
                RowOp::Icon { x, offset, font, glyph, size, color } => {
                    let _ = window.paint_glyph(at(*x) + *offset, *font, *glyph, *size, *color);
                }
                RowOp::Text { x, line } => {
                    paint_cell_text(line, at(*x), metrics, window, cx);
                }
                RowOp::Decoration { from, to, underline, strike } => {
                    let width = cell.width * (to - from) as f32;
                    let line = |offset: Pixels, thickness: Pixels| snap_box(Bounds::new(at(*from) + point(px(0.0), offset), size(width, thickness)));
                    let (top, thick) = (metrics.underline, metrics.underline_thickness);
                    match *underline {
                        None => {}
                        Some((vt::Underline::Single, color)) => window.paint_quad(fill(line(top, thick), color)),
                        Some((vt::Underline::Double, color)) => {
                            // A line above and a line below where the single one is, as Ghostty draws it.
                            let top = top.min(cell.height - thick * 2.0);
                            window.paint_quad(fill(line(top - thick, thick), color));
                            window.paint_quad(fill(line(top + thick, thick), color));
                        }
                        Some((vt::Underline::Curly, color)) => {
                            // GPUI's wave is three thicknesses tall, around its middle.
                            let offset = (top - thick).min(cell.height - thick * 3.0);
                            let style = UnderlineStyle { thickness: thick, color: Some(color), wavy: true };
                            window.paint_underline(at(*from) + point(px(0.0), offset), width, &style);
                        }
                        Some((vt::Underline::Dotted, color)) => {
                            // Dots wider than the line and about a dot apart, at least one a cell, as Ghostty draws them.
                            let (width, radius) = (f32::from(cell.width) * scale, std::f32::consts::FRAC_1_SQRT_2 * f32::from(thick) * scale);
                            let count = (width / (4.0 * radius)).ceil().min((width / (3.0 * radius)).floor()).min((width / (2.0 * radius + 1.0)).floor()).max(1.0);
                            let (step, dot) = (cell.width / count, px(2.0 * radius / scale));
                            let offset = (top + (thick - dot) / 2.0).min(cell.height - dot);
                            for i in 0..(to - from) * count as usize {
                                let b = Bounds::new(at(*from) + point(step * (i as f32 + 0.5) - dot / 2.0, offset), size(dot, dot));
                                window.paint_quad(fill(b, color).corner_radii(dot / 2.0));
                            }
                        }
                        Some((vt::Underline::Dashed, color)) => {
                            // In every cell a dash, a gap, and the start of the next dash, as Ghostty draws it.
                            let width = f32::from(cell.width) * scale;
                            let dash = (width / 3.0).floor() + 1.0;
                            for x in *from..*to {
                                for (start, len) in [(0.0, dash.min(width)), (2.0 * dash, (width - 2.0 * dash).max(0.0))] {
                                    let b = Bounds::new(at(x) + point(px(start / scale), top), size(px(len / scale), thick));
                                    window.paint_quad(fill(snap_box(b), color));
                                }
                            }
                        }
                    }
                    if let Some(color) = *strike {
                        window.paint_quad(fill(line(metrics.strike, metrics.strike_thickness), color));
                    }
                }
            }
        }
    };
    for (y, row) in stationary() {
        paint_row(row, at(0, y), false, window, cx);
    }
    if let Some(layer) = &application_layer {
        let clip = Bounds::new(at(0, layer.region.start), size(cell.width * viewport_cols as f32, cell.height * layer.region.len() as f32));
        window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
            for (i, &index) in indices.iter().enumerate() {
                let shown = (layer.first_row + i as isize) as f32 + layer.offset_rows as f32;
                if shown + 1.0 <= layer.region.start as f32 || shown >= layer.region.end as f32 { continue; }
                paint_row(&painted[index], origin + point(px(0.0), cell.height * shown), true, window, cx);
            }
        });
        // UI overlays such as a jump-to-bottom button can arrive one frame
        // after the scroll itself. Draw only their changed cells without
        // shifting the overlay or snapping the moving transcript.
        for y in layer.region.clone() {
            let base = &layer.rows[(y as isize - layer.first_row) as usize].0;
            let row = &frame.rows[y];
            if Rc::ptr_eq(base, row) { continue; }
            let visual = visual_row(y);
            let mut x = 0;
            while x < row.len() {
                if same_application_cell(&base[x], &row[x]) { x += 1; continue; }
                let from = x;
                while x < row.len() {
                    if !same_application_cell(&base[x], &row[x]) { x += 1; continue; }
                    // Keep moving text out of the spaces between an overlay's words.
                    let next = (x + 1..row.len().min(x + 1 + OVERLAY_GAP)).find(|&n| !same_application_cell(&base[n], &row[n]));
                    match next {
                        Some(next) if row[x..next].iter().all(blank_application_cell) => x = next,
                        _ => break,
                    }
                }
                // Text can pass under an overlay that has no background of its own.
                let opaque = settings.terminal_opacity == 1. && x < row.len() && row[from..x].iter().any(|c| c.bg.is_none());
                let runs = visual.as_ref().map(|v| bidi_visual_runs(&v.map, from, x - 1));
                for &(left, right) in runs.as_deref().unwrap_or(&[(from, x - 1)]) {
                    let clip = Bounds::new(at(left, y), size(cell.width * (right + 1 - left) as f32, cell.height));
                    if opaque { window.paint_quad(fill(snap_box(clip), hsla(frame.bg))); }
                    window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
                        paint_row(&painted[y], at(0, y), true, window, cx);
                    });
                }
            }
        }
    }
    {
        let mut g = grid.borrow_mut();
        (g.painted, g.painted_with) = (painted, with);
    }

    for &(y, x0, x1) in &link_spans {
        let Some(row) = frame.rows.get(y as usize) else { continue };
        let color = row.get(x0 as usize).map_or(hsla(vt::theme().fg), |c| hsla(c.fg));
        let (x0, x1) = (x0 as usize, (x1 as usize + 1).min(row.len()));
        if x0 >= x1 {
            continue;
        }
        let runs = visual_row(y as usize).map(|visual| bidi_visual_runs(&visual.map, x0, x1 - 1));
        for &(from, to) in runs.as_deref().unwrap_or(&[(x0, x1 - 1)]) {
            let line = Bounds::new(at(from, y as usize) + point(px(0.0), metrics.underline), size(cell.width * (to + 1 - from) as f32, metrics.underline_thickness));
            window.paint_quad(fill(snap_box(line), color));
        }
    }

    paint_images(ImageLayer::AboveText, window);

    if let Some(cur) = frame.cursor {
        let (x, y) = (cur.x as usize, cur.y as usize);
        // The cursor stays on its logical cell, wherever that shows.
        let shown = visual_row(y);
        let (x, row) = match &shown {
            Some(BidiRow { cells, map, .. }) => (map.iter().position(|&l| l == x).unwrap_or(x), Some(cells.as_slice())),
            None => (x, frame.rows.get(y).map(|r| r.as_slice())),
        };
        let wide = row.and_then(|r| r.get(x)).is_some_and(|c| c.wide);
        let w = cell.width * if wide { 2.0 } else { 1.0 };
        let color = hsla(cur.color);
        let p = at(x, y);
        match (focused, cur.shape) {
            (true, CursorShape::Block) => {
                window.paint_quad(fill(snap_box(Bounds::new(p, size(w, cell.height))), color));
                if let Some(c) = row.and_then(|r| r.get(x)).filter(|c| !c.text.is_empty()) {
                    let run = TextRun {
                        len: c.text.len(),
                        font: cell_font(c.bold, c.italic),
                        color: hsla(frame.bg),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    let line = window.text_system().shape_line(c.text.clone().into(), px(crate::settings::font_size()), &[run], None);
                    paint_cell_text(&line, p, metrics, window, cx);
                }
            }
            (true, CursorShape::Bar) => window.paint_quad(fill(snap_box(Bounds::new(p, size(px(2.0), cell.height))), color)),
            (true, CursorShape::Underline) => window.paint_quad(fill(
                snap_box(Bounds::new(p + point(px(0.0), cell.height - px(2.0)), size(w, px(2.0)))),
                color,
            )),
            _ => window.paint_quad(outline(snap_box(Bounds::new(p, size(w, cell.height))), color, BorderStyle::Solid)),
        }
    }
    // What an input method is composing, at the cursor (hidden or not):
    // underlined, on the terminal's background so the cells under it don't
    // show through.
    if let (Some((cx_, cy_)), Some(text)) = (frame.cursor_cell, marked.filter(|t| !t.is_empty())) {
        let p = at(visual_column(cx_, cy_), cy_ as usize);
        let fg = hsla(vt::theme().fg);
        let run = TextRun {
            len: text.len(),
            font: cell_font(false, false),
            color: fg,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let line = window.text_system().shape_line(text.into(), px(crate::settings::font_size()), &[run], None);
        window.paint_quad(fill(snap_box(Bounds::new(p, size(line.width, cell.height))), hsla(frame.bg)));
        paint_cell_text(&line, p, metrics, window, cx);
        let underline = Bounds::new(p + point(px(0.0), metrics.underline), size(line.width, metrics.underline_thickness));
        window.paint_quad(fill(snap_box(underline), fg));
    }
    {
        let mut g = grid.borrow_mut();
        g.cursor_at = frame.cursor_cell.map(|(x, y)| Bounds::new(at(visual_column(x, y), y as usize), cell));
    }
    });
    {
        let mut g = grid.borrow_mut();
        // As in Herdr, hide on the alternate screen and below five columns.
        g.thumb = None;
        g.track = None;
        let sb = g.vt.scrollbar();
        let track = f32::from(cell.height) * f32::from(g.vt.rows);
        if crate::settings::get().pane_scrollbars
            && !g.vt.alt_screen()
            && g.vt.cols > 4
            && let Some((top, len)) = scrollbar_thumb_at(sb.total,
                sb.offset as f64 - g.scroll_offset as f64 / f32::from(cell.height) as f64,
                sb.len, track, f32::from(cell.height))
        {
            let lane = scrollbar_lane(bounds, base_origin, cell.width * f32::from(g.vt.cols), px(track));
            let w = px(4.0);
            let x = lane.origin.x + lane.size.width - w - px(2.0);
            let color = crate::settings::color("muted");
            let rail = Bounds::new(point(x + w / 2.0 - px(0.5), base_origin.y), size(px(1.0), px(track)));
            window.paint_quad(fill(snap_box(rail), color.opacity(0.35)));
            let thumb = Bounds::new(point(x, base_origin.y + px(top)), size(w, px(len)));
            window.paint_quad(fill(snap_box(thumb), color).corner_radii(w / 2.0));
            g.thumb = Some(Bounds::new(point(lane.origin.x, thumb.origin.y), size(lane.size.width, thumb.size.height)));
            g.track = Some(lane);
        }
    }
}

/// OS text input (AltGr, Pinyin, Japanese, Korean, dead keys) types here.
/// Native composition previews reach this handler; other keys go through
/// `key_bytes`. The program gets the finished text as it is.
impl EntityInputHandler for TerminalView {
    fn text_for_range(&mut self, range: std::ops::Range<usize>, adjusted: &mut Option<std::ops::Range<usize>>, _w: &mut Window, _cx: &mut Context<Self>) -> Option<String> {
        let marked = self.grid.borrow().marked.clone().unwrap_or_default();
        let units: Vec<u16> = marked.encode_utf16().collect();
        let range = range.start.min(units.len())..range.end.min(units.len());
        *adjusted = Some(range.clone());
        Some(String::from_utf16_lossy(&units[range]))
    }

    fn selected_text_range(&mut self, _ignore_disabled: bool, _w: &mut Window, _cx: &mut Context<Self>) -> Option<UTF16Selection> {
        let len = self.grid.borrow().marked.as_ref().map_or(0, |m| m.encode_utf16().count());
        Some(UTF16Selection { range: len..len, reversed: false })
    }

    fn marked_text_range(&self, _w: &mut Window, _cx: &mut Context<Self>) -> Option<std::ops::Range<usize>> {
        self.grid.borrow().marked.as_ref().filter(|m| !m.is_empty()).map(|m| 0..m.encode_utf16().count())
    }

    fn unmark_text(&mut self, _w: &mut Window, cx: &mut Context<Self>) {
        self.grid.borrow_mut().marked = None;
        cx.notify();
    }

    fn replace_text_in_range(&mut self, _range: Option<std::ops::Range<usize>>, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.grid.borrow_mut().marked = None;
        // While the find field holds the keys, the input-method path must not
        // be a way around that (see `key_down`); with the terminal focused,
        // input methods type into the program as usual.
        if !self.find_field_focused(window, cx) {
            self.send(text.as_bytes());
        }
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _range: Option<std::ops::Range<usize>>,
        text: &str,
        _selected: Option<std::ops::Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Composition previews stay out of the terminal too while the find
        // field holds the keys; with the terminal focused they show as usual.
        if self.find_field_focused(window, cx) {
            return;
        }
        self.grid.borrow_mut().stop_scroll_animation();
        self.grid.borrow_mut().application_scroll.finish();
        self.grid.borrow_mut().marked = (!text.is_empty()).then(|| text.to_owned());
        cx.notify();
    }

    fn bounds_for_range(&mut self, range: std::ops::Range<usize>, _element: Bounds<Pixels>, _w: &mut Window, _cx: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        let g = self.grid.borrow();
        let at = g.cursor_at?;
        Some(Bounds::new(at.origin + point(g.cell.width * range.start as f32, px(0.0)), at.size))
    }

    fn character_index_for_point(&mut self, _point: Point<Pixels>, _w: &mut Window, _cx: &mut Context<Self>) -> Option<usize> {
        None
    }
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.grid.borrow_mut().advance_history(window, cx);
        self.publish_scroll_if_changed(cx);
        crate::bench::count(&crate::bench::TERMINAL);
        let terminal_focused = self.focus.is_focused(window);
        if terminal_focused {
            self.search_keys = false;
        }
        let search_focused = self.find_field_focused(window, cx);
        // The find input is part of this terminal's interaction, not a loss of
        // attention to the terminal itself. Keep core focus/cursor state, while
        // only installing the terminal's IME handler when its own focus handle
        // owns keyboard input.
        let focused = terminal_focused || search_focused;
        let focus_seen = std::mem::replace(&mut self.focus_seen, true);
        if focused != self.was_focused {
            self.was_focused = focused;
            let g = self.grid.borrow();
            // Restoring the window's focus handle is passive.
            if focus_seen || !g.size_control {
                if let Some(ch) = g.channel {
                    g.core.focus(ch, focused);
                } else {
                    self.pending_focus = focused;
                }
            }
        }
        let show_fit = self.grid.borrow().show_fit();
        let cell = cell_size(window);
        let hover = self.grid.borrow().hover;
        let found = match hover.filter(|_| link_mods(&window.modifiers())) {
            Some(pos) => self.link_at(pos, cx),
            None => { self.clear_link_query(); None }
        };
        let (link, spans) = found.unzip();
        self.link = link;
        self.grid.borrow_mut().link_spans = spans.unwrap_or_default();
        let grid = self.grid.clone();
        let grid_paint = self.grid.clone();
        let fit_view = cx.entity().downgrade();
        let selection_view = fit_view.clone();
        let (input_focus, input_view) = (self.focus.clone(), cx.entity());
        let ended = self.ended.clone().or_else(|| self.lost.then(|| "reconnecting to core…".to_owned()));
        let search_input = self.search_open.then(|| self.search_input.clone()).flatten();
        let search_progress = self.grid.borrow().vt.search_progress();
        let search_label = if self.search_query.is_empty() {
            String::new()
        } else if !search_progress.complete {
            if search_progress.total == 0 { "Searching…".to_owned() } else { format!("{}+", search_progress.total) }
        } else if search_progress.total == 0 {
            "No matches".to_owned()
        } else if let Some(selected) = search_progress.selected {
            format!("{} / {}", selected + 1, search_progress.total)
        } else {
            format!("{} matches", search_progress.total)
        };
        let address = self.address.clone();

        div()
            .id(SharedString::from(format!("term-{}", self.address)))
            .track_focus(&self.focus)
            .key_context("Terminal")
            .size_full()
            .relative()
            // Below 1, the layout's background shows through (cells a program colors stay solid).
            .bg(hsla(vt::theme().bg).opacity(crate::settings::get().terminal_opacity))
            .on_action(cx.listener(|this, a: &crate::keys::CommandBinding, window, cx| {
                if this.find_field_focused(window, cx)
                    && let Ok((name, args)) = a.command()
                    && args.as_object().is_some_and(|args| args.is_empty())
                    && Self::edit_find(&name, window, cx)
                {
                    return;
                }
                cx.propagate();
            }))
            .on_action(cx.listener(|this, a: &herdr_shell::action::ShellAction, window, cx| {
                if this.find_field_focused(window, cx) && Self::edit_find(a.id(), window, cx) {
                    return;
                }
                // `send:<text>` bindings from keys.json type into this terminal.
                match a.id().strip_prefix("send:") {
                    Some(_) if this.find_field_focused(window, cx) => cx.stop_propagation(),
                    Some(text) => this.send(text.as_bytes()),
                    None => cx.propagate(),
                }
            }))
            .on_key_down(cx.listener(Self::key_down))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| this.dropped(paths.paths().to_vec(), cx)))
            .on_drop(cx.listener(Self::dropped_from_mod))
            .on_scroll(cx.listener(Self::scroll))
            .when(self.link.is_some(), |d| d.cursor_pointer())
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if !hovered {
                    this.grid.borrow_mut().hover = None;
                    this.clear_link_query();
                    if this.link.is_some() {
                        cx.notify();
                    }
                }
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                this.focus.focus(window, cx);
                this.grid.borrow().request_fit();
                cx.notify();
                this.grid.borrow_mut().application_scroll.finish();
                if link_mods(&ev.modifiers) && this.click_link(ev.position, cx) { return; }
                let mut g = this.grid.borrow_mut();
                if let (Some(track), Some(thumb)) = (g.track, g.thumb)
                    && track.contains(&ev.position)
                {
                    let grab = scrollbar_grab_at(f32::from(thumb.origin.y), f32::from(thumb.size.height), f32::from(ev.position.y));
                    g.cancel_smooth_scroll();
                    this.scrollbar_grab = Some(grab);
                    if !thumb.contains(&ev.position) {
                        let sb = g.vt.scrollbar();
                        let top = f32::from(ev.position.y - track.origin.y) - grab;
                        let min = f32::from(g.cell.height);
                        g.vt.scroll_to_row(scrollbar_row_at(sb.total, sb.len, f32::from(track.size.height), min, top));
                    }
                    drop(g);
                    this.publish_scroll_if_changed(cx);
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                drop(g);
                if this.mouse(GHOSTTY_MOUSE_ACTION_PRESS, Some(ev.button), ev.position, ev.modifiers) {
                    // The program took the click: Herdr's old selection ends, so a copy can't repeat it.
                    this.clear_selection(cx);
                } else {
                    this.start_selection(ev.position, ev.modifiers.shift && ev.click_count <= 1, cx);
                }
            }))
            // Right-click is Herdr's menu, even when the program tracks the mouse
            // (agent TUIs do, and then a pane had no menu at all), unless the pane
            // sends right-clicks to its program.
            .on_mouse_down(MouseButton::Right, cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                if this.grid.borrow_mut().application_scroll.finish() { cx.notify(); }
                cx.stop_propagation();
                if this.right_click_to_program && this.takes_mouse(ev.modifiers) {
                    this.mouse(GHOSTTY_MOUSE_ACTION_PRESS, Some(ev.button), ev.position, ev.modifiers);
                } else {
                    cx.emit(TerminalEvent::ContextMenu(ev.position));
                }
            }))
            .on_mouse_down(MouseButton::Middle, cx.listener(|this, ev: &MouseDownEvent, _, _cx| {
                if this.grid.borrow_mut().application_scroll.finish() { _cx.notify(); }
                if !this.mouse(GHOSTTY_MOUSE_ACTION_PRESS, Some(ev.button), ev.position, ev.modifiers) {
                    // macOS has no PRIMARY selection, so an unclaimed middle-click does nothing.
                    #[cfg(target_os = "linux")]
                    if let Some(text) = _cx.read_from_primary().and_then(|item| item.text()).filter(|text| !text.is_empty()) {
                        let bytes = this.grid.borrow().vt.paste_bytes(&text);
                        this.send(&bytes);
                    }
                    #[cfg(target_os = "windows")]
                    this.paste(_cx);
                }
            }))
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                this.grid.borrow_mut().hover = Some(ev.position);
                if link_mods(&ev.modifiers) || this.link.is_some() {
                    cx.notify();
                }
                if !this.selecting && ev.pressed_button.is_none() {
                    this.mouse(GHOSTTY_MOUSE_ACTION_MOTION, None, ev.position, ev.modifiers);
                }
            }))
            .child(
                canvas(
                    move |bounds, window, _cx| {
                        let (cols, rows) = grid_size(bounds.size, cell);
                        let mut grid = grid.borrow_mut();
                        grid.fit(cols, rows, cell, window.scale_factor());
                        let foreign = grid.show_fit();
                        if show_fit != foreign {
                            let view = fit_view.clone();
                            window.on_next_frame(move |_, cx| {
                                let _ = view.update(cx, |_, cx| cx.notify());
                            });
                        }
                        let mut content = bounds;
                        if foreign {
                            let (pad_x, pad_y) = pad();
                            if grid.vt.cols < cols {
                                content.size.width = (cell.width * f32::from(grid.vt.cols) + px(2.0 * pad_x)).min(bounds.size.width);
                            }
                            if grid.vt.rows < rows {
                                content.size.height = (cell.height * f32::from(grid.vt.rows) + px(2.0 * pad_y)).min(bounds.size.height);
                            }
                        }
                        (grid.frame_for_padding(), content, foreign)
                    },
                    move |bounds, (frame, content, foreign), window, cx| {
                        window.with_content_mask(Some(ContentMask { bounds: content }), |window| {
                            paint_grid(content, &grid_paint, focused, frame, window, cx);
                        });
                        if foreign {
                            paint_size_hatch(bounds, content, window);
                        }
                        let view = selection_view.clone();
                        window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                            if phase == DispatchPhase::Capture {
                                let _ = view.update(cx, |this, cx| {
                                    if this.scrollbar_grab.is_some() {
                                        if ev.pressed_button != Some(MouseButton::Left) {
                                            this.scrollbar_grab = None;
                                            return;
                                        }
                                        let mut g = this.grid.borrow_mut();
                                        g.cancel_smooth_scroll();
                                        let sb = g.vt.scrollbar();
                                        let (track, min) = (f32::from(g.cell.height) * f32::from(g.vt.rows), f32::from(g.cell.height));
                                        let top = f32::from(ev.position.y - g.origin.y) - this.scrollbar_grab.unwrap_or(0.0);
                                        g.vt.scroll_to_row(scrollbar_row_at(sb.total, sb.len, track, min, top));
                                        drop(g);
                                        this.publish_scroll_if_changed(cx);
                                        cx.notify();
                                        return;
                                    }
                                    if !this.selecting && ev.pressed_button.is_some() && !this.grid.borrow().buttons_down.is_empty() {
                                        this.mouse(GHOSTTY_MOUSE_ACTION_MOTION, ev.pressed_button, ev.position, ev.modifiers);
                                    }
                                    if this.selecting {
                                        this.selection_pointer = ev.position;
                                        if ev.pressed_button == Some(MouseButton::Left) {
                                            this.select(Select::Drag, ev.position, cx);
                                        } else {
                                            this.selection_scroll = None;
                                            this.finish_selection(Some(ev.position), cx);
                                        }
                                    }
                                });
                            }
                        });
                        window.on_mouse_event(move |ev: &MouseUpEvent, phase, _, cx| {
                            if phase == DispatchPhase::Capture {
                                let _ = selection_view.update(cx, |this, cx| {
                                    if this.scrollbar_grab.is_some() {
                                        if ev.button == MouseButton::Left {
                                            this.scrollbar_grab = None;
                                            cx.stop_propagation();
                                        }
                                        return;
                                    }
                                    if (!this.selecting || ev.button != MouseButton::Left) && this.grid.borrow().buttons_down.contains(&ev.button) {
                                        this.mouse(GHOSTTY_MOUSE_ACTION_RELEASE, Some(ev.button), ev.position, ev.modifiers);
                                    }
                                    if this.selecting && ev.button == MouseButton::Left {
                                        this.selection_scroll = None;
                                        this.finish_selection(Some(ev.position), cx);
                                        cx.stop_propagation();
                                    }
                                });
                            }
                        });
                        // While focused, the OS input methods (Pinyin, Japanese,
                        // dead keys) type into this terminal.
                        if terminal_focused {
                            window.handle_input(&input_focus, ElementInputHandler::new(bounds, input_view), cx);
                        }
                    },
                )
                .size_full(),
            )
            .when(show_fit, |d| {
                use crate::settings::color;
                d.child(
                    div()
                        .absolute()
                        .top(if search_input.is_some() { px(52.0) } else { px(8.0) })
                        .left_2()
                        .right_2()
                        .flex()
                        .justify_end()
                        .child(
                            div()
                                .flex()
                                .min_w_0()
                                .items_center()
                                .gap_2()
                                .rounded_full()
                                .py_1()
                                .pl_2()
                                .pr_1()
                                .border_1()
                                .border_color(color("border"))
                                .bg(color("popover"))
                                .shadow_md()
                                .text_xs()
                                .text_color(color("foreground"))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .child(div().flex_none().size(px(6.0)).rounded_full().bg(color("accent")))
                                .child(div().min_w_0().truncate().child("Terminal size differs from this pane"))
                                .child(
                                    div()
                                        .id("fit-terminal")
                                        .flex_none()
                                        .rounded_full()
                                        .px_2()
                                        .bg(color("raised"))
                                        .hover(|d| d.bg(color("hover")))
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.focus.focus(window, cx);
                                            this.grid.borrow().request_fit();
                                        }))
                                        .child("Click to fit"),
                                ),
                        ),
                )
            })
            .when_some(search_input, |d, input| {
                d.child(
                    div()
                        .flex()
                        .id(SharedString::from(format!("find-bar-{address}")))
                        .debug_selector(|| "find-bar".to_owned())
                        .absolute()
                        .top_2()
                        .left_0()
                        .right_0()
                        .ml_auto()
                        .mr_2()
                        .max_w(px(460.0))
                        .min_h(px(38.0))
                        .items_center()
                        .justify_end()
                        .overflow_hidden()
                        .px_1()
                        .rounded_md()
                        .border_1()
                        .border_color(crate::settings::color("border"))
                        .bg(crate::settings::color("popover"))
                        .shadow_md()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(div().flex_1().min_w(px(48.0)).self_stretch().child(Input::new(&input)))
                        .when(!search_label.is_empty(), |bar| {
                            bar.child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_initial()
                                    .min_w_0()
                                    .overflow_hidden()
                                    // Keep the preferred slot and its gap shrinkable together.
                                    .child(div().ml_1().w(px(58.0)).h_0())
                                    .child(
                                        div()
                                            .pl_1()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .text_xs()
                                            .text_color(crate::settings::color("muted"))
                                            .child(search_label),
                                    ),
                            )
                        })
                        .child(
                            div()
                                .id(SharedString::from(format!("find-next-{address}")))
                                .debug_selector(|| "find-up".to_owned())
                                .flex_none()
                                .ml_1()
                                .w(px(26.0))
                                .h(px(26.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded_sm()
                                .hover(|d| d.bg(crate::settings::color("hover")))
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.queue_search_navigation(false, cx);
                                    this.focus_search_input(window, cx);
                                }))
                                .child("↑"),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("find-prev-{address}")))
                                .debug_selector(|| "find-down".to_owned())
                                .flex_none()
                                .ml_1()
                                .w(px(26.0))
                                .h(px(26.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded_sm()
                                .hover(|d| d.bg(crate::settings::color("hover")))
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.queue_search_navigation(true, cx);
                                    this.focus_search_input(window, cx);
                                }))
                                .child("↓"),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("find-close-{address}")))
                                .flex_none()
                                .ml_1()
                                .w(px(26.0))
                                .h(px(26.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded_sm()
                                .hover(|d| d.bg(crate::settings::color("hover")))
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, window, cx| this.close_search(window, cx)))
                                .child("×"),
                        ),
                )
            })
            .when_some(ended, |d, why| {
                d.child(
                    div()
                        .absolute()
                        .bottom_2()
                        .right_3()
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .bg(crate::settings::color("raised"))
                        .text_color(hsla(vt::theme().fg))
                        .text_xs()
                        .child(format!("[{why}]")),
                )
            })
            .when_some(self.sending.last(), |d, (_, label)| {
                d.child(
                    div()
                        .absolute()
                        .bottom_2()
                        .left_3()
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .bg(crate::settings::color("raised"))
                        .text_color(hsla(vt::theme().fg))
                        .text_xs()
                        .child(*label),
                )
            })
    }
}

impl Focusable for TerminalView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::{ScrollTarget, pages_to_lines, scroll_target, scroll_state_changed};
    use serde_json::{Value, json};

    #[test]
    fn scroll_refreshes_only_when_leaving_or_reaching_end_or_alternate_screen() {
        for (previous, current, changed) in [
            (Some(0), Some(10), true),
            (Some(10), Some(0), true),
            (Some(10), Some(20), false),
            (Some(20), Some(10), false),
            (Some(0), Some(0), false),
            (Some(10), Some(10), false),
            (Some(0), None, true),
            (Some(10), None, true),
            (None, Some(0), true),
            (None, Some(10), true),
            (None, None, false),
        ] {
            assert_eq!(scroll_state_changed(previous, current), changed, "{previous:?} -> {current:?}");
        }
    }

    #[test]
    fn output_turns_preserve_bytes_budget_and_close_order() {
        use crate::hc::Stream;
        use std::time::Duration;

        let (tx, rx) = async_channel::unbounded();
        let payload: Vec<u8> = (0..50_000).map(|n| n as u8).collect();
        for (i, chunk) in payload.chunks(997).enumerate() {
            if i == 1 {
                tx.try_send(Stream::SizeControl { cols: 90, rows: 24, leads: true }).unwrap();
            }
            tx.try_send(Stream::Data(chunk.to_vec())).unwrap();
        }
        tx.try_send(Stream::Closed(json!({"reason": "exited"}))).unwrap();
        drop(tx);
        let first = rx.try_recv().unwrap();
        let mut turn = super::output_turn(first, &rx, Duration::ZERO);
        let Some(Stream::Data(first)) = turn.next() else { panic!("missing first frame") };
        assert!(turn.next().is_none(), "an expired turn must leave queued data for later");
        let mut received = first;
        let mut ended = false;
        while let Ok(first) = rx.try_recv() {
            for item in super::output_turn(first, &rx, Duration::from_secs(1)) {
                match item {
                    Stream::Data(bytes) => {
                        assert!(!ended, "data overtook the close event");
                        received.extend_from_slice(&bytes);
                    }
                    Stream::Closed(why) => {
                        assert_eq!(why["reason"], "exited");
                        assert_eq!(received, payload);
                        ended = true;
                    }
                    Stream::SizeControl { cols: 90, rows: 24, leads: true } => assert_eq!(received.len(), 997),
                    Stream::SizeControl { .. } => panic!("unexpected geometry"),
                    Stream::Lost => panic!("unexpected lost connection"),
                }
            }
        }
        assert!(ended);
        assert!(rx.is_closed() && rx.is_empty());
    }

    #[gpui::test]
    fn terminal_link_scans_keep_peeks_and_verified_joins_ahead_of_missing_paths(cx: &mut gpui::TestAppContext) {
        use super::{LinkTarget, TerminalView};
        use crate::{links, mods};
        use gpui::*;

        let cwd = std::env::temp_dir().join(format!("herdr-terminal-link-scan-{}", std::process::id()));
        let joined = cwd.join("./abc/defg/x.png");
        std::fs::create_dir_all(joined.parent().unwrap()).unwrap();
        std::fs::write(&joined, "").unwrap();
        let view = cx.new(|cx| TerminalView::attach(crate::hc::offline(), "t1".into(), (18, 5), cx));
        view.update(cx, |view, _| {
            view.cwd = Some(cwd.clone());
            view.grid.borrow_mut().vt.write(b"./gone.png\r\npeer.test/t7\r\n  see ./abc/de\r\n  fg/x.png ok");
            let hit = |view: &TerminalView, col: f32, row: f32| {
                view.link_at_with(point(px(9.0 * col + 1.0), px(18.0 * row + 1.0)), |path| Some(links::resolve(path, view.cwd.as_deref(), view.address.contains('/'))))
                    .map(|(target, _)| target)
            };
            assert!(hit(view, 6.0, 0.0).is_none());

            let rules: Vec<links::Rule> = serde_json::from_value(json!([{"kind":"file","pattern":"."}])).unwrap();
            view.link_handlers.borrow_mut().push(("viewer".into(), rules.into()));
            let pos = point(px(9.0 * 6.0 + 1.0), px(1.0));
            let (pending, query) = view.link_query(pos);
            assert!(pending.is_none(), "unverified candidates are not yet actionable");
            let resolved = query.resolve(|| true);
            let Some((LinkTarget::External(missing), _)) = view.link_at_with(pos, |path| resolved.get(path).cloned()) else {
                panic!("missing link handler after resolution");
            };
            assert_eq!(missing.handlers[0].1, json!({"kind":"file", "raw":"./gone.png", "path":null}));
            assert!(missing.native.is_none());

            mods::publish_terminals(json!([{"address":"peer.test/t7"}]));
            assert!(matches!(hit(view, 7.0, 1.0), Some(LinkTarget::Terminal(address)) if address == "peer.test/t7"));
            mods::publish_terminals(json!([]));

            let Some(LinkTarget::External(file)) = hit(view, 5.0, 3.0) else { panic!("missing joined link") };
            assert_eq!(file.handlers[0].1["raw"], "./abc/defg/x.png");
            assert_eq!(file.native, Some(links::Target::File(joined)));
        });
        std::fs::remove_dir_all(cwd).unwrap();
    }

    #[gpui::test]
    fn attach_errors_do_not_announce_a_terminal_exit(cx: &mut gpui::TestAppContext) {
        use gpui::*;
        let view = cx.new(|cx| super::TerminalView::attach(crate::hc::offline(), "remote/t1".into(), (40, 5), cx));
        let ends = cx.new(|cx| {
            cx.subscribe(&view, |count: &mut usize, _, event: &super::TerminalEvent, _| {
                if matches!(event, super::TerminalEvent::Ended) {
                    *count += 1;
                }
            }).detach();
            0usize
        });
        cx.run_until_parked();
        for kind in ["not_found", "unavailable", "permission_denied"] {
            view.update(cx, |view, cx| {
                let error = crate::hc::RpcError(json!({ "message": "attach failed", "data": { "kind": kind } }));
                view.attached(Err(error.into()), (40, 5), cx);
            });
            cx.run_until_parked();
            assert_eq!(ends.read_with(cx, |count, _| *count), 0, "{kind}");
        }
        view.update(cx, |view, cx| {
            let error = crate::hc::RpcError(json!({ "message": "program finished", "data": { "kind": "finished" } }));
            view.attached(Err(error.into()), (40, 5), cx);
        });
        cx.run_until_parked();
        assert_eq!(ends.read_with(cx, |count, _| *count), 1);
    }

    #[gpui::test]
    fn terminal_attaches_only_after_its_first_fit(cx: &mut gpui::TestAppContext) {
        use gpui::*;

        let terminal = cx.new(|cx| super::TerminalView::attach(crate::hc::offline(), "t1".into(), (120, 40), cx));
        cx.run_until_parked();
        terminal.read_with(cx, |terminal, _| assert!(!terminal.lost, "must not contact the core before layout"));
        terminal.update(cx, |terminal, _| terminal.fit(114, 30, size(px(8.), px(18.)), 1.));
        cx.run_until_parked();
        terminal.read_with(cx, |terminal, _| {
            assert!(terminal.lost, "the fitted pane must attempt to attach");
            assert_eq!(terminal.dimensions(), (114, 30));
        });
    }

    #[gpui::test]
    fn an_unpainted_terminal_attaches_at_its_creation_deadline(cx: &mut gpui::TestAppContext) {
        use gpui::*;

        let terminal = cx.new(|cx| super::TerminalView::attach(crate::hc::offline(), "t1".into(), (120, 40), cx));
        cx.run_until_parked();
        cx.executor().advance_clock(std::time::Duration::from_millis(99));
        cx.run_until_parked();
        terminal.read_with(cx, |terminal, _| assert!(!terminal.lost));
        cx.executor().advance_clock(std::time::Duration::from_millis(1));
        cx.run_until_parked();
        terminal.read_with(cx, |terminal, _| {
            assert!(terminal.lost, "an unpainted view must not wait forever");
            assert_eq!(terminal.dimensions(), (120, 40));
        });
    }

    #[gpui::test]
    fn fit_and_claim_keep_the_stream_grid_until_the_core_confirms(cx: &mut gpui::TestAppContext) {
        use gpui::*;
        use super::TerminalView;

        let terminal = cx.new(|cx| TerminalView::attach(crate::hc::offline(), "t1".into(), (120, 40), cx));
        let (_tx, stream) = async_channel::unbounded();
        terminal.update(cx, |terminal, cx| {
            terminal.fit(114, 30, size(px(8.), px(18.)), 1.);
            let attached = crate::hc::Attached { channel: 7, stream, terminal: Value::Null, size_control: true };
            assert!(terminal.attached(Ok(attached), (120, 40), cx).is_some());

            terminal.ingest([super::Stream::SizeControl { cols: 88, rows: 24, leads: false }], cx);
            assert!(terminal.grid.borrow().show_fit());
            terminal.fit(110, 30, size(px(8.), px(18.)), 1.5);
            terminal.grid.borrow().request_fit();
            assert_eq!(terminal.dimensions(), (88, 24));
            assert_eq!(terminal.grid.borrow().vt_cell, (12, 27));
            assert!(terminal.grid.borrow().show_fit());

            terminal.ingest([super::Stream::SizeControl { cols: 88, rows: 24, leads: true }], cx);
            assert_eq!(terminal.dimensions(), (88, 24));
            assert!(!terminal.grid.borrow().show_fit());
            terminal.ingest([super::Stream::SizeControl { cols: 110, rows: 30, leads: true }], cx);
            assert_eq!(terminal.dimensions(), (110, 30));
        });
    }

    #[gpui::test]
    fn terminal_discards_replay_for_an_outdated_pane_size(cx: &mut gpui::TestAppContext) {
        use gpui::*;

        let terminal = cx.new(|cx| super::TerminalView::attach(crate::hc::offline(), "t1".into(), (120, 40), cx));
        let (tx, rx) = async_channel::unbounded();
        terminal.update(cx, |terminal, cx| {
            terminal.fit(114, 30, size(px(8.), px(18.)), 1.);
            let attached = crate::hc::Attached { channel: 7, stream: rx, terminal: json!({"title": "outdated replay"}), size_control: false };
            assert!(terminal.attached(Ok(attached), (120, 40), cx).is_none());
            assert!(terminal.grid.borrow().channel.is_none());
            assert_ne!(terminal.title, "outdated replay");
            assert!(tx.is_closed(), "the wrong-sized replay must not be consumed");
        });
    }

    #[gpui::test]
    fn terminal_release_ends_window_text_selection(cx: &mut gpui::TestAppContext) {
        use gpui::*;
        use gpui_base::{TextSelectionLayer, TextView, TextViewState};

        struct Root {
            terminal: Entity<super::TerminalView>,
            text: Entity<TextViewState>,
        }
        impl Render for Root {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().flex().flex_col().w(px(400.)).child(TextSelectionLayer)
                    .child(div().w_full().h(px(100.)).child(self.terminal.clone()))
                    // Separate mod roots install layers on both sides of the terminal.
                    .child(TextSelectionLayer)
                    .child(TextView::new(&self.text).scrollable(false).selectable(true))
                    .child(TextSelectionLayer)
            }
        }
        cx.update(gpui_base::init);
        let (root, cx) = cx.add_window_view(|_, cx| Root {
            terminal: cx.new(|cx| super::TerminalView::attach(crate::hc::offline(), "t1".into(), (40, 5), cx)),
            text: cx.new(|cx| TextViewState::markdown("Move the pointer over this selectable text.", cx)),
        });
        cx.run_until_parked();
        let terminal = point(px(50.), px(50.));
        let (start, end) = root.read_with(cx, |root, cx| {
            let bounds = root.text.read(cx).bounds();
            assert!(bounds.size.height > px(0.));
            (point(bounds.left() + px(2.), bounds.top() + px(10.)),
             point(bounds.left() + px(150.), bounds.top() + px(10.)))
        });
        for _ in 0..2 {
            cx.simulate_mouse_down(terminal, MouseButton::Left, Modifiers::default());
            cx.simulate_mouse_up(terminal, MouseButton::Left, Modifiers::default());
            cx.simulate_mouse_move(start, None, Modifiers::default());
            cx.simulate_mouse_move(end, None, Modifiers::default());
            assert!(root.read_with(cx, |root, cx| root.text.read(cx).selected_text()).is_empty());

            cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
            cx.simulate_mouse_move(end, Some(MouseButton::Left), Modifiers::default());
            cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
            assert!(!root.read_with(cx, |root, cx| root.text.read(cx).selected_text()).is_empty());
        }
    }

    #[gpui::test]
    fn shift_click_extends_a_mouse_selection(cx: &mut gpui::TestAppContext) {
        use gpui::*;

        struct Root(Entity<super::TerminalView>);
        impl Render for Root {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().size_full().child(self.0.clone())
            }
        }
        cx.update(gpui_base::init);
        let (root, cx) = cx.add_window_view(|_, cx| Root(cx.new(|cx| {
            let terminal = super::TerminalView::attach(crate::hc::offline(), "t1".into(), (40, 5), cx);
            terminal.grid.borrow_mut().vt.write(b"alpha beta gamma\r\nsecond row here\r\nthird row");
            terminal
        })));
        cx.run_until_parked();
        let at = |cx: &mut gpui::VisualTestContext, col: f32, row: f32| root.read_with(cx, |root, cx| {
            let g = root.0.read(cx).grid.borrow();
            point(g.origin.x + g.cell.width * (col + 0.25), g.origin.y + g.cell.height * (row + 0.5))
        });
        let selected = |cx: &mut gpui::VisualTestContext| root.read_with(cx, |root, cx| {
            root.0.read(cx).grid.borrow().vt.selection_text()
        });
        let shift = Modifiers { shift: true, ..Default::default() };

        // A drag takes a cell once the pointer passes its middle.
        let (from, to) = (at(cx, 6., 0.), at(cx, 9.5, 0.));
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(to, Some(MouseButton::Left), Modifiers::default());
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
        assert_eq!(selected(cx).as_deref(), Some("beta"));

        let far = at(cx, 5., 1.);
        cx.simulate_mouse_down(far, MouseButton::Left, shift);
        cx.simulate_mouse_up(far, MouseButton::Left, shift);
        assert_eq!(selected(cx).as_deref(), Some("beta gamma\nsecond"), "Shift+click keeps the start and moves the end");

        // In a program that tracks the mouse, Shift keeps the click Herdr's and still extends.
        root.update(cx, |root, cx| root.0.update(cx, |t, _| t.grid.borrow_mut().vt.write(b"\x1b[?1000h\x1b[?1006h")));
        let back = at(cx, 0., 0.);
        cx.simulate_mouse_down(back, MouseButton::Left, shift);
        cx.simulate_mouse_up(back, MouseButton::Left, shift);
        assert_eq!(selected(cx).as_deref(), Some("alpha b"), "clicking before the start reverses it");

        // A plain click still starts over.
        root.update(cx, |root, cx| root.0.update(cx, |t, _| t.grid.borrow_mut().vt.write(b"\x1b[?1000l\x1b[?1006l")));
        cx.simulate_mouse_down(far, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(far, MouseButton::Left, Modifiers::default());
        assert_eq!(selected(cx), None);

        let click = |cx: &mut gpui::VisualTestContext, pos, modifiers| {
            cx.simulate_mouse_down(pos, MouseButton::Left, modifiers);
            cx.simulate_mouse_up(pos, MouseButton::Left, modifiers);
        };
        click(cx, from, Modifiers::default());
        click(cx, from, Modifiers::default());
        assert_eq!(selected(cx).as_deref(), Some("beta"));
        click(cx, far, shift);
        assert_eq!(selected(cx).as_deref(), Some("beta gamma\nsecond"));
        click(cx, from, Modifiers::default());
        assert_eq!(selected(cx), None, "the Shift+click ended the earlier click sequence");

        root.update(cx, |root, cx| root.0.update(cx, |t, _| t.grid.borrow_mut().vt.write(b"\x1b[?1000h\x1b[?1006h")));
        for (click_count, expected) in [(1, None), (2, Some("gamma")), (3, Some("alpha beta gamma"))] {
            let position = at(cx, 13., 0.);
            cx.simulate_event(MouseDownEvent { button: MouseButton::Left, position, modifiers: shift, click_count, first_mouse: false });
            cx.simulate_event(MouseUpEvent { button: MouseButton::Left, position, modifiers: shift, click_count });
            assert_eq!(selected(cx).as_deref(), expected, "Shift+click count {click_count} with mouse tracking");
        }
    }

    #[gpui::test]
    fn each_terminal_keeps_its_find_bar_inside_its_own_pane(cx: &mut gpui::TestAppContext) {
        use gpui::*;

        struct Root {
            first: Entity<super::TerminalView>,
            second: Entity<super::TerminalView>,
        }
        impl Render for Root {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().flex().size_full()
                    .child(div().w(px(320.0)).h(px(150.0)).child(self.first.clone()))
                    .child(div().w(px(320.0)).h(px(150.0)).child(self.second.clone()))
            }
        }

        cx.update(gpui_base::init);
        let (root, cx) = cx.add_window_view(|_, cx| Root {
            first: cx.new(|cx| {
                let terminal = super::TerminalView::attach(crate::hc::offline(), "t1".into(), (32, 6), cx);
                terminal.grid.borrow_mut().vt.write(b"alpha result");
                terminal
            }),
            second: cx.new(|cx| {
                let terminal = super::TerminalView::attach(crate::hc::offline(), "t2".into(), (32, 6), cx);
                terminal.grid.borrow_mut().vt.write(b"beta result");
                terminal
            }),
        });
        cx.run_until_parked();

        cx.update(|window, app| {
            root.update(app, |root, app| {
                root.first.update(app, |terminal, cx| terminal.open_search(window, cx));
            });
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("a l p h a");
        cx.run_until_parked();
        assert!(cx.debug_bounds("find-bar").is_some());
        root.read_with(cx, |root, cx| {
            assert!(root.first.read(cx).search_open);
            assert!(!root.second.read(cx).search_open);
            assert_eq!(root.first.read(cx).search_query, "alpha");
        });

        cx.update(|window, app| {
            root.update(app, |root, app| {
                root.second.update(app, |terminal, cx| terminal.open_search(window, cx));
            });
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("b e t a");
        cx.run_until_parked();
        assert!(cx.debug_bounds("find-bar").is_some());
        root.read_with(cx, |root, cx| {
            assert!(root.first.read(cx).search_open);
            assert!(root.second.read(cx).search_open);
            assert_eq!(root.first.read(cx).search_query, "alpha");
            assert_eq!(root.second.read(cx).search_query, "beta");
        });
    }

    #[gpui::test]
    fn find_input_does_not_type_into_terminal_and_escape_closes_it(cx: &mut gpui::TestAppContext) {
        use gpui::*;

        struct Root(Entity<super::TerminalView>);
        impl Render for Root {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().size_full().child(self.0.clone())
            }
        }

        cx.update(gpui_base::init);
        let (root, cx) = cx.add_window_view(|_, cx| Root(cx.new(|cx| {
            let terminal = super::TerminalView::attach(crate::hc::offline(), "t1".into(), (40, 6), cx);
            terminal.grid.borrow_mut().vt.write(b"needle appears here");
            terminal
        })));
        cx.run_until_parked();

        cx.update(|window, app| {
            root.update(app, |root, app| {
                root.0.update(app, |terminal, cx| terminal.open_search(window, cx));
            });
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("n e e d l e enter");
        cx.run_until_parked();
        root.read_with(cx, |root, cx| {
            let terminal = root.0.read(cx);
            assert_eq!(terminal.search_query, "needle");
            let frame = terminal.grid.borrow_mut().vt.frame();
            let text: String = frame.rows[0].iter().map(|cell| cell.text.as_str()).collect();
            assert!(text.starts_with("needle appears here"), "search input leaked into the shell: {text:?}");
        });

        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        root.read_with(cx, |root, cx| assert!(!root.0.read(cx).search_open));
    }

    #[gpui::test]
    fn reconnect_keeps_find_searching_the_new_terminal(cx: &mut gpui::TestAppContext) {
        use gpui::*;

        cx.update(gpui_base::init);
        let terminal = cx.new(|cx| super::TerminalView::attach(crate::hc::offline(), "t1".into(), (40, 6), cx));
        let (_, cx) = cx.add_window_view(|_, _| gpui::Empty);
        cx.update(|window, app| terminal.update(app, |terminal, cx| {
            terminal.open_search(window, cx);
            terminal.search_query = "needle".into();
            terminal.reattach(crate::hc::offline(), cx);
            let mut grid = terminal.grid.borrow_mut();
            grid.vt.write(b"replayed needle\r\n");
            for _ in 0..1000 {
                grid.vt.progress_search();
                if grid.vt.search_progress().complete { break; }
            }
            assert!(grid.vt.search_progress().complete);
            assert_eq!(grid.vt.search_progress().total, 1);
            assert_eq!(grid.vt.frame().search_spans.len(), 1);
            grid.vt.set_search_needle("replayed");
            for _ in 0..1000 {
                grid.vt.progress_search();
                if grid.vt.search_progress().complete { break; }
            }
            assert_eq!(grid.vt.search_progress().total, 1, "query edits must keep working after reconnect");
        }));
    }

    #[gpui::test]
    fn keyboard_selection_copies_through_the_existing_clipboard(cx: &mut gpui::TestAppContext) {
        use gpui::*;
        let terminal = cx.new(|cx| super::TerminalView::attach(crate::hc::offline(), "t1".into(), (20, 3), cx));
        terminal.update(cx, |terminal, cx| {
            terminal.grid.borrow_mut().vt.write(b"hello world\r\nsecond line");
            cx.write_to_clipboard(ClipboardItem::new_string("untouched".into()));
            terminal.selection_command("terminal.select", &serde_json::json!({"at": {"row": 0, "col": 1}, "mode": "line"}), cx).unwrap();
            assert_eq!(cx.read_from_clipboard().unwrap().text().as_deref(), Some("untouched"));
            #[cfg(target_os = "linux")]
            assert_eq!(cx.read_from_primary().unwrap().text().as_deref(), Some("hello world"));
            assert!(terminal.copy(cx));
            assert_eq!(cx.read_from_clipboard().unwrap().text().as_deref(), Some("hello world"));
            terminal.selection_command("terminal.clear_selection", &serde_json::json!({}), cx).unwrap();
            assert!(!terminal.copy(cx));
            assert!(terminal.selection_command("terminal.adjust_selection", &serde_json::json!({"direction": "left"}), cx).is_err());
            for at in [serde_json::json!({"row": -1, "col": 0}), serde_json::json!({"row": 0.5, "col": 0}), serde_json::json!("viewport")] {
                assert!(terminal.selection_command("terminal.select", &serde_json::json!({"at": at}), cx).is_err());
            }
            terminal.selection_command("terminal.select", &serde_json::json!({"at": "cursor"}), cx).unwrap();
            let selection = terminal.selection().unwrap();
            assert_eq!(selection.start, crate::vt::CellPosition { row: 1, col: 11 });
            assert_eq!(selection.end, selection.start);

            let at = serde_json::json!({"row": 0, "col": 6});
            let to = serde_json::json!({"row": 1, "col": 5});
            terminal.selection_command("terminal.select", &serde_json::json!({"at": at, "to": to}), cx).unwrap();
            let expected = crate::vt::SelectionPositions {
                start: crate::vt::CellPosition { row: 0, col: 6 },
                end: crate::vt::CellPosition { row: 1, col: 5 },
            };
            assert_eq!(terminal.selection(), Some(expected));
            for to in [serde_json::json!({"row": -1, "col": 0}), serde_json::json!({"row": 0.5, "col": 0}), serde_json::json!("cursor")] {
                assert!(terminal.selection_command("terminal.select", &serde_json::json!({"to": to}), cx).is_err());
                assert_eq!(terminal.selection(), Some(expected));
            }
            assert!(terminal.copy(cx));
            assert_eq!(cx.read_from_clipboard().unwrap().text().as_deref(), Some("world\nsecond"));
        });
    }

    #[gpui::test]
    fn select_all_waits_for_copy_and_typing_clears_it(cx: &mut gpui::TestAppContext) {
        use gpui::*;

        let terminal = cx.new(|cx| super::TerminalView::attach(crate::hc::offline(), "t1".into(), (20, 3), cx));
        let (_, cx) = cx.add_window_view(|_, _| gpui::Empty);
        cx.update(|window, app| {
            app.write_to_clipboard(ClipboardItem::new_string("untouched".into()));
            terminal.update(app, |terminal, cx| {
                terminal.grid.borrow_mut().vt.write(b"history\r\nscreen");
                terminal.select_all(cx);
                assert_eq!(cx.read_from_clipboard().unwrap().text().as_deref(), Some("untouched"));
                assert!(terminal.copy(cx));
                assert_eq!(cx.read_from_clipboard().unwrap().text().as_deref(), Some("history\nscreen"));
                terminal.clear_selection(cx);
                assert!(!terminal.copy(cx));
                terminal.select_all(cx);
                terminal.key_down(&KeyDownEvent {
                    keystroke: Keystroke::parse("x").unwrap(),
                    is_held: false,
                    prefer_character_input: false,
                }, window, cx);
                assert_eq!(terminal.grid.borrow().vt.selection_text(), None);
            });
        });
    }

    #[gpui::test]
    fn macos_edit_menu_follows_keyboard_focus(cx: &mut gpui::TestAppContext) {
        use gpui::*;
        use gpui_base::input::{Input, InputState};
        use herdr_shell::action::ShellAction;

        struct Root {
            terminal: Entity<super::TerminalView>,
            input: Entity<InputState>,
            plain: FocusHandle,
        }
        impl Render for Root {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                div().size_full()
                    .on_action(cx.listener(|this, action: &ShellAction, window, cx| {
                        if crate::macos::dispatch_edit(action, this.terminal.read(cx).owns_keyboard_focus(window, cx), window, cx) {
                            return;
                        }
                        this.terminal.update(cx, |terminal, cx| match action.id() {
                            "terminal.copy" => { terminal.copy(cx); }
                            "terminal.paste" => terminal.paste(cx),
                            _ => cx.propagate(),
                        });
                    }))
                    .child(Input::new(&self.input))
                    .child(div().track_focus(&self.plain).h(px(30.)).child("sidebar"))
                    .child(div().h(px(150.)).child(self.terminal.clone()))
            }
        }

        let menu_action = |title: &str| {
            crate::macos::menus(&[], None).into_iter()
                .find(|menu| menu.name == "Edit").unwrap().items.into_iter()
                .find_map(|item| match item {
                    MenuItem::Action { name, action, .. } if name == title => Some(action.as_any().downcast_ref::<ShellAction>().unwrap().clone()),
                    _ => None,
                }).unwrap()
        };
        cx.update(gpui_base::init);
        cx.update(|app| app.bind_keys([
            KeyBinding::new("cmd-v", ShellAction::new("terminal.paste"), None),
            KeyBinding::new("cmd-c", ShellAction::new("terminal.copy"), None),
        ]));
        let (root, cx) = cx.add_window_view(|window, cx| Root {
            terminal: cx.new(|cx| {
                let terminal = super::TerminalView::attach(crate::hc::offline(), "t1".into(), (40, 6), cx);
                terminal.grid.borrow_mut().vt.write(b"terminal selection");
                terminal
            }),
            input: cx.new(|cx| InputState::new(window, cx).default_value("field selection")),
            plain: cx.focus_handle(),
        });
        cx.run_until_parked();
        cx.update(|window, app| root.update(app, |root, app| {
            root.terminal.update(app, |terminal, cx| {
                terminal.selection_command("terminal.select", &serde_json::json!({"at": {"row": 0, "col": 0}, "mode": "line"}), cx).unwrap();
            });
            root.input.update(app, |input, cx| {
                input.focus(window, cx);
                input.select_all(window, cx);
            });
        }));
        cx.run_until_parked();

        cx.dispatch_action(menu_action("Copy"));
        cx.run_until_parked();
        cx.update(|_, app| assert_eq!(app.read_from_clipboard().unwrap().text().as_deref(), Some("field selection")));
        cx.update(|_, app| app.write_to_clipboard(ClipboardItem::new_string("pasted\ntext".into())));
        cx.dispatch_action(menu_action("Paste"));
        cx.run_until_parked();
        root.read_with(cx, |root, app| {
            assert_eq!(root.input.read(app).value().as_str(), "pastedtext");
            assert!(root.terminal.read(app).typed_at.get().is_none(), "paste reached the terminal behind the field");
        });

        for from_menu in [true, false] {
            cx.update(|window, app| root.update(app, |root, app| {
                root.plain.focus(window, app);
                root.terminal.update(app, |terminal, _| terminal.typed_at.set(None));
                app.write_to_clipboard(ClipboardItem::new_string("plain focus paste".into()));
            }));
            cx.run_until_parked();
            if from_menu {
                cx.dispatch_action(menu_action("Paste"));
            } else {
                cx.simulate_keystrokes("cmd-v");
            }
            cx.run_until_parked();
            root.read_with(cx, |root, app| {
                assert!(root.terminal.read(app).typed_at.get().is_some(), "plain focus swallowed paste (menu={from_menu})");
                assert_eq!(root.input.read(app).value().as_str(), "pastedtext");
            });
            if from_menu {
                cx.dispatch_action(menu_action("Copy"));
            } else {
                cx.simulate_keystrokes("cmd-c");
            }
            cx.run_until_parked();
            cx.update(|_, app| assert_eq!(app.read_from_clipboard().unwrap().text().as_deref(), Some("terminal selection")));
        }

        cx.update(|window, app| root.read_with(app, |root, _| root.terminal.clone()).update(app, |terminal, cx| {
            terminal.focus_handle().focus(window, cx);
        }));
        cx.run_until_parked();
        cx.dispatch_action(menu_action("Copy"));
        cx.run_until_parked();
        cx.update(|_, app| assert_eq!(app.read_from_clipboard().unwrap().text().as_deref(), Some("terminal selection")));
        cx.dispatch_action(menu_action("Paste"));
        cx.run_until_parked();
        root.read_with(cx, |root, app| {
            assert!(root.terminal.read(app).typed_at.get().is_some(), "focused terminal did not receive paste");
            assert_eq!(root.input.read(app).value().as_str(), "pastedtext");
        });

        cx.update(|window, app| root.read_with(app, |root, _| root.terminal.clone()).update(app, |terminal, cx| {
            terminal.typed_at.set(None);
            terminal.open_search(window, cx);
        }));
        cx.run_until_parked();
        cx.update(|_, app| app.write_to_clipboard(ClipboardItem::new_string("find needle".into())));
        cx.dispatch_action(menu_action("Paste"));
        cx.run_until_parked();
        root.read_with(cx, |root, app| {
            let terminal = root.terminal.read(app);
            assert_eq!(terminal.search_query, "find needle");
            assert!(terminal.typed_at.get().is_none(), "Find paste reached the terminal");
        });
        cx.update(|window, app| root.read_with(app, |root, _| root.terminal.clone()).update(app, |terminal, cx| {
            terminal.search_input.as_ref().unwrap().update(cx, |input, cx| input.select_all(window, cx));
        }));
        cx.dispatch_action(menu_action("Copy"));
        cx.run_until_parked();
        cx.update(|_, app| assert_eq!(app.read_from_clipboard().unwrap().text().as_deref(), Some("find needle")));
    }

    #[gpui::test]
    fn shipped_clipboard_aliases_edit_find_without_terminal_input(cx: &mut gpui::TestAppContext) {
        use gpui::*;

        struct Root(Entity<super::TerminalView>);
        impl Render for Root {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                div().key_context("Herdr").size_full()
                    .on_action(cx.listener(|this, action: &herdr_shell::action::ShellAction, _, cx| {
                        match action.id() {
                            "terminal.paste" => this.0.update(cx, |terminal, cx| terminal.paste(cx)),
                            "terminal.copy" => { this.0.update(cx, |terminal, cx| terminal.copy(cx)); }
                            _ => cx.propagate(),
                        }
                    }))
                    .child(self.0.clone())
            }
        }

        cx.update(gpui_base::init);
        let bindings = cx.read(|app| crate::keys::parse(crate::keys::DEFAULTS, app)).expect("shipped keys parse");
        cx.update(|app| crate::keys::install(bindings, app));
        let (root, cx) = cx.add_window_view(|_, cx| {
            Root(cx.new(|cx| super::TerminalView::attach(crate::hc::offline(), "t1".into(), (40, 6), cx)))
        });
        cx.run_until_parked();
        let aliases: &[(&str, &str)] = if cfg!(target_os = "macos") {
            &[("cmd-v", "cmd-c")]
        } else {
            &[("ctrl-shift-v", "ctrl-shift-c"), ("shift-insert", "ctrl-insert")]
        };
        let custom = r#"{"terminal":{"f2":{"command":"terminal.paste"},"f3":{"command":"terminal.copy","args":{}}}}"#;
        cx.update(|_, app| app.bind_keys(crate::keys::parse(custom, app).unwrap()));
        for (paste, copy) in aliases.iter().copied().chain([("f2", "f3")]) {
            let needle = format!("needle-{paste}");
            cx.update(|window, app| {
                root.update(app, |root, app| {
                    root.0.update(app, |terminal, cx| terminal.open_search(window, cx));
                });
                app.write_to_clipboard(ClipboardItem::new_string(needle.clone()));
            });
            cx.run_until_parked();
            cx.simulate_keystrokes(paste);
            cx.run_until_parked();
            root.read_with(cx, |root, cx| {
                let terminal = root.0.read(cx);
                assert_eq!(terminal.search_query, needle, "{paste}");
                assert!(terminal.typed_at.get().is_none(), "{paste} sent terminal input");
            });
            cx.simulate_keystrokes(if cfg!(target_os = "macos") { "cmd-a" } else { "ctrl-a" });
            cx.update(|_, app| app.write_to_clipboard(ClipboardItem::new_string("unchanged".into())));
            cx.simulate_keystrokes(copy);
            cx.run_until_parked();
            cx.update(|_, app| assert_eq!(app.read_from_clipboard().unwrap().text().as_deref(), Some(needle.as_str()), "{copy}"));
            root.read_with(cx, |root, cx| assert!(root.0.read(cx).typed_at.get().is_none(), "{copy} sent terminal input"));
        }
    }

    #[gpui::test]
    fn reopening_the_find_bar_selects_the_kept_query(cx: &mut gpui::TestAppContext) {
        use gpui::*;

        struct Root(Entity<super::TerminalView>);
        impl Render for Root {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().size_full().child(self.0.clone())
            }
        }

        cx.update(gpui_base::init);
        let (root, cx) = cx.add_window_view(|_, cx| Root(cx.new(|cx| {
            let terminal = super::TerminalView::attach(crate::hc::offline(), "t1".into(), (40, 6), cx);
            terminal.grid.borrow_mut().vt.write(b"needle appears here");
            terminal
        })));
        cx.run_until_parked();

        cx.update(|window, app| {
            root.update(app, |root, app| {
                root.0.update(app, |terminal, cx| terminal.open_search(window, cx));
            });
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("n e e d l e");
        cx.run_until_parked();
        root.read_with(cx, |root, cx| assert_eq!(root.0.read(cx).search_query, "needle"));

        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        root.read_with(cx, |root, cx| assert!(!root.0.read(cx).search_open));

        // The kept query comes back selected, so typing replaces it instead
        // of appending to the stale needle.
        cx.update(|window, app| {
            root.update(app, |root, app| {
                root.0.update(app, |terminal, cx| terminal.open_search(window, cx));
            });
        });
        cx.run_until_parked();
        root.read_with(cx, |root, cx| {
            let terminal = root.0.read(cx);
            assert!(terminal.search_open);
            assert_eq!(terminal.search_query, "needle");
            let input = terminal.search_input.as_ref().unwrap().read(cx);
            assert_eq!(input.selected_range(), 0.."needle".len());
        });
        cx.simulate_keystrokes("x y z");
        cx.run_until_parked();
        root.read_with(cx, |root, cx| assert_eq!(root.0.read(cx).search_query, "xyz"));
    }

    #[gpui::test]
    fn find_bar_chevrons_step_older_up_and_newer_down(cx: &mut gpui::TestAppContext) {
        use gpui::*;

        struct Root(Entity<super::TerminalView>);
        impl Render for Root {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().size_full().child(self.0.clone())
            }
        }

        cx.update(gpui_base::init);
        let (root, cx) = cx.add_window_view(|_, cx| Root(cx.new(|cx| {
            let terminal = super::TerminalView::attach(crate::hc::offline(), "t1".into(), (40, 5), cx);
            terminal.grid.borrow_mut().vt.write(b"old alpha\r\nbetween\r\nnew alpha");
            terminal
        })));
        cx.run_until_parked();

        cx.update(|window, app| {
            root.update(app, |root, app| {
                root.0.update(app, |terminal, cx| terminal.open_search(window, cx));
            });
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("a l p h a");
        cx.run_until_parked();

        let click = |cx: &mut gpui::VisualTestContext, selector: &'static str| {
            let at = cx.debug_bounds(selector).unwrap_or_else(|| panic!("{selector} is laid out")).center();
            cx.simulate_mouse_move(at, None, Modifiers::default());
            cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
            cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
            cx.run_until_parked();
        };
        let selected_row = |cx: &mut gpui::VisualTestContext| {
            root.read_with(cx, |root, cx| {
                root.0.read(cx).grid.borrow_mut().vt.frame()
                    .search_spans.iter()
                    .filter(|span| span.selected)
                    .map(|span| span.row)
                    .collect::<Vec<_>>()
            })
        };

        click(cx, "find-up");
        assert_eq!(selected_row(cx), vec![2], "the newest match, at the bottom, is selected first");
        click(cx, "find-up");
        assert_eq!(selected_row(cx), vec![0], "the second press up is the older match");
        click(cx, "find-down");
        assert_eq!(selected_row(cx), vec![2]);

        let keys = r#"{"terminal":{"enter":"terminal.copy"}}"#;
        cx.update(|_, app| app.bind_keys(crate::keys::parse(keys, app).unwrap()));
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert_eq!(selected_row(cx), vec![0], "Enter still navigates matches in the field");
    }

    #[gpui::test]
    fn input_methods_follow_keyboard_focus_while_the_find_bar_is_open(cx: &mut gpui::TestAppContext) {
        use gpui::*;

        struct Root(Entity<super::TerminalView>);
        impl Render for Root {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().size_full().child(self.0.clone())
            }
        }

        cx.update(gpui_base::init);
        let (root, cx) = cx.add_window_view(|_, cx| Root(cx.new(|cx| {
            super::TerminalView::attach(crate::hc::offline(), "t1".into(), (40, 6), cx)
        })));
        cx.run_until_parked();

        cx.update(|window, app| {
            root.update(app, |root, app| {
                root.0.update(app, |terminal, cx| {
                    terminal.open_search(window, cx);
                    gpui::EntityInputHandler::replace_text_in_range(terminal, None, "leak", window, cx);
                    gpui::EntityInputHandler::replace_and_mark_text_in_range(terminal, None, "leak", None, window, cx);
                });
            });
        });
        root.read_with(cx, |root, cx| {
            let terminal = root.0.read(cx);
            assert!(terminal.typed_at.get().is_none(), "text reached the program while the find field held the keys");
            assert!(terminal.grid.borrow().marked.is_none(), "composition previewed while the find field held the keys");
        });

        // The terminal canvas was clicked: the terminal root (not the find
        // field) owns keyboard focus, so text input methods reach the program
        // while the bar stays open.
        cx.update(|window, app| {
            root.update(app, |root, app| {
                root.0.update(app, |terminal, cx| {
                    terminal.focus.focus(window, cx);
                    gpui::EntityInputHandler::replace_text_in_range(terminal, None, "typed", window, cx);
                });
            });
        });
        root.read_with(cx, |root, cx| {
            let terminal = root.0.read(cx);
            assert!(terminal.search_open);
            assert!(terminal.typed_at.get().is_some(), "text did not reach the program once the terminal held the keys");
        });
    }

    #[gpui::test]
    fn typing_reaches_the_program_while_the_find_bar_is_open(cx: &mut gpui::TestAppContext) {
        use gpui::*;

        struct Root(Entity<super::TerminalView>);
        impl Render for Root {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().size_full().child(self.0.clone())
            }
        }

        cx.update(gpui_base::init);
        let (root, cx) = cx.add_window_view(|_, cx| Root(cx.new(|cx| {
            super::TerminalView::attach(crate::hc::offline(), "t1".into(), (40, 6), cx)
        })));
        cx.run_until_parked();

        cx.update(|window, app| {
            root.update(app, |root, app| {
                root.0.update(app, |terminal, cx| terminal.open_search(window, cx));
            });
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("l s");
        cx.run_until_parked();
        root.read_with(cx, |root, cx| {
            let terminal = root.0.read(cx);
            assert_eq!(terminal.search_query, "ls");
            assert!(terminal.typed_at.get().is_none(), "keystrokes reached the program while the find field held the keys");
        });

        cx.update(|window, app| {
            root.update(app, |root, app| {
                root.0.update(app, |terminal, cx| terminal.focus.focus(window, cx));
            });
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("l s");
        cx.run_until_parked();
        root.read_with(cx, |root, cx| {
            let terminal = root.0.read(cx);
            assert!(terminal.search_open);
            assert!(terminal.typed_at.get().is_some(), "keystrokes did not reach the program once the terminal held the keys");
        });

        cx.update(|_, app| root.update(app, |root, app| {
            root.0.update(app, |terminal, _| terminal.typed_at.set(None));
        }));
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        root.read_with(cx, |root, cx| {
            let terminal = root.0.read(cx);
            assert!(terminal.search_open, "terminal Escape must not close Find");
            assert!(terminal.typed_at.get().is_some(), "Escape must reach the program");
        });
    }

    #[gpui::test]
    fn shipped_find_binding_opens_search_but_ctrl_f_reaches_the_program(cx: &mut gpui::TestAppContext) {
        use gpui::*;

        struct Root(Entity<super::TerminalView>);
        impl Render for Root {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                div()
                    .key_context("Herdr")
                    .size_full()
                    .on_action(cx.listener(|this, action: &herdr_shell::action::ShellAction, window, cx| {
                        if action.id() == "terminal.search" {
                            this.0.update(cx, |terminal, cx| terminal.open_search(window, cx));
                        } else {
                            cx.propagate();
                        }
                    }))
                    .child(self.0.clone())
            }
        }

        cx.update(gpui_base::init);
        let bindings = cx.read(|app| crate::keys::parse(crate::keys::DEFAULTS, app)).expect("shipped keys parse");
        cx.update(|app| crate::keys::install(bindings, app));
        let (root, cx) = cx.add_window_view(|_, cx| {
            Root(cx.new(|cx| super::TerminalView::attach(crate::hc::offline(), "t1".into(), (40, 6), cx)))
        });
        cx.run_until_parked();
        cx.update(|window, app| {
            root.update(app, |root, app| {
                root.0.update(app, |terminal, cx| terminal.focus.focus(window, cx));
            });
        });

        cx.simulate_keystrokes("ctrl-f");
        cx.run_until_parked();
        root.read_with(cx, |root, cx| {
            let terminal = root.0.read(cx);
            assert!(!terminal.search_open);
            assert!(terminal.typed_at.get().is_some(), "Ctrl+F must reach the program");
        });
        cx.simulate_keystrokes(if cfg!(target_os = "macos") { "cmd-f" } else { "ctrl-shift-f" });
        cx.run_until_parked();
        root.read_with(cx, |root, cx| assert!(root.0.read(cx).search_open));
        assert!(cx.debug_bounds("find-bar").is_some());
    }

    #[test]
    fn link_cache_never_applies_another_hover_or_folder_result() {
        use super::*;
        let first = LinkQuery { cwd: Some("/first".into()), paths: vec!["src/main.rs".into()] };
        let second = LinkQuery { cwd: Some("/second".into()), paths: first.paths.clone() };
        let mut cache = LinkCache::default();
        assert!(first.resolve(|| false).is_empty(), "a stale hover must not start filesystem checks");
        assert!(cache.request(Some(first.clone())));
        assert!(cache.resolved.is_none());
        assert!(cache.request(Some(second.clone())));
        assert!(!cache.complete(&first, HashMap::new()));
        assert!(cache.resolved.is_none());
        assert!(cache.complete(&second, HashMap::new()));
        assert!(!cache.request(Some(second)));
        assert!(cache.request(None));
        assert!(cache.resolved.is_none());
    }

    #[test]
    fn application_scroll_compares_visible_cells_without_blank_foreground_noise() {
        use super::*;
        let cell = vt::Cell { text: String::new(), fg: vt::Rgb(255, 0, 0), bold: true, ..Default::default() };
        let a = ApplicationRow(Rc::new(vec![cell.clone()]));
        let b = ApplicationRow(Rc::new(vec![vt::Cell { text: " ".into(), fg: vt::Rgb(0, 0, 255), ..Default::default() }]));
        assert!(a == b);
        let background = ApplicationRow(Rc::new(vec![vt::Cell { bg: Some(vt::Rgb(50, 50, 50)), ..cell.clone() }]));
        assert!(a != background);
        let underline = ApplicationRow(Rc::new(vec![vt::Cell { text: " ".into(), underline: Some(vt::Underline::Single), ..cell.clone() }]));
        assert!(a != underline);
        let text = ApplicationRow(Rc::new(vec![vt::Cell { text: "x".into(), ..cell }]));
        assert!(a != text);
        let a = ApplicationRow(Rc::new(vec![text.0[0].clone(), a.0[0].clone()]));
        let b = ApplicationRow(Rc::new(vec![text.0[0].clone(), b.0[0].clone()]));
        assert!(a == b);
        assert_eq!(application_row_anchor(&a), application_row_anchor(&b));
    }

    #[test]
    fn application_overlay_requires_a_visible_background_for_changed_cells() {
        use super::*;
        let cell = vt::Cell { text: "a".into(), fg: vt::Rgb(200, 200, 200), ..Default::default() };
        let base = ApplicationRow(Rc::new(vec![cell.clone()]));
        let text = ApplicationRow(Rc::new(vec![vt::Cell { text: "b".into(), ..cell.clone() }]));
        let button = ApplicationRow(Rc::new(vec![vt::Cell { text: "b".into(), bg: Some(vt::Rgb(50, 50, 50)), ..cell }]));
        assert!(!application_overlay_row(&base, &text));
        assert!(application_overlay_row(&base, &button));
        // Editing text in an existing colored code block is content, not a HUD.
        let colored = ApplicationRow(Rc::new(vec![vt::Cell { text: "a".into(), ..button.0[0].clone() }]));
        assert!(!application_overlay_row(&colored, &button));
    }

    fn redraw_chat(vt: &mut super::vt::Vt, first: usize) {
        let mut bytes = String::from("\x1b[?2026h\x1b[1;1Hheader\x1b[K");
        for i in 0..12 { bytes.push_str(&format!("\x1b[{};1Hchat row {}\x1b[K", i+2, first+i)); }
        bytes.push_str("\x1b[14;1Hseparator\x1b[K\x1b[15;1Hcomposer\x1b[K\x1b[16;1Hstatus\x1b[K\x1b[15;10H\x1b[?2026l");
        vt.write(bytes.as_bytes());
    }

    #[test]
    fn application_scroll_uses_real_ghostty_rows_and_preserves_mouse_encoding() {
        use super::*;
        let mut vt = Vt::new(60, 16);
        vt.write(b"\x1b[?1049h\x1b[?1000h\x1b[?1006h\x1b[?25l");
        redraw_chat(&mut vt, 100);
        let mut motion = ApplicationScroll::default();
        motion.update(&vt.frame().rows.into_iter().map(ApplicationRow).collect::<Vec<_>>(), Duration::ZERO, application_row_anchor);
        motion.wheel(3, Duration::from_millis(1));
        let encoded = scroll_mouse_bytes(&mut vt, point(0, 3), Modifiers::default(), 15.0, 25.0, (60, 16, 10.0, 20.0));
        assert_eq!(encoded, b"\x1b[<64;2;2M".repeat(3));
        redraw_chat(&mut vt, 97);
        let frame = vt.frame();
        motion.update(&frame.rows.iter().cloned().map(ApplicationRow).collect::<Vec<_>>(), Duration::from_millis(2), application_row_anchor);
        let layer = motion.layer(Duration::from_millis(2)).unwrap();
        assert_eq!(layer.region, 1..13);
        assert_eq!(layer.offset_rows, -3.0);
        assert!(!layer.region.contains(&(frame.cursor_cell.unwrap().1 as usize)));
        assert!(vt.mouse_tracking() && vt.alt_screen());
    }

    #[test]
    fn uncovering_a_row_removes_only_a_small_background_overlay() {
        use super::*;
        let row = |s: &str| {
            let mut vt = Vt::new(40, 1);
            vt.write(s.as_bytes());
            ApplicationRow(vt.frame().rows[0].clone())
        };
        let button = "\x1b[1;25H\x1b[44m Jump down \x1b[0m";
        let covered = row(&format!("line 7{button}"));
        assert!(uncover_application_row(&covered, &row("line 7"), &row(&format!("line 8{button}"))).unwrap().0 == row("line 8"));
        assert!(uncover_application_row(&covered, &row("line 7"), &row("line 8")).unwrap().0 == row("line 8"));
        assert!(uncover_application_row(&covered, &row("line 6"), &covered).is_none());
        assert!(uncover_application_row(&row("line 7"), &row("line 7"), &covered).is_none());
        assert!(uncover_application_row(&row("\x1b[44m\x1b[2K status"), &row(""), &covered).is_none());

        // The same button without a background.
        let button = "\x1b[1;25H\x1b[34mJump to end\x1b[0m";
        let covered = row(&format!("line 7{button}"));
        let (clean, sure) = uncover_application_row(&covered, &row("line 7"), &row(&format!("line 8{button}"))).unwrap();
        assert!(sure && clean == row("line 8"));
        assert!(uncover_application_row(&covered, &row("line 6"), &covered).is_none());
        assert!(uncover_application_row(&row("line 7"), &row("line 6"), &covered).is_none());
        assert!(!uncover_application_row(&row(button), &row(""), &covered).unwrap().1);
    }

    #[test]
    fn only_a_full_height_side_panel_is_hidden() {
        use super::*;
        let rows = |from: usize, height: usize, title: &str| -> Vec<ApplicationRow> {
            let mut vt = Vt::new(60, 8);
            for y in 0..8 {
                vt.write(format!("\x1b[{};1H\x1b[40mline {y}\x1b[K", y + 1).as_bytes());
                if y < height { vt.write(format!("\x1b[{};{}H\x1b[44m{title}\x1b[K", y + 1, from + 1).as_bytes()); }
            }
            vt.frame().rows.into_iter().map(ApplicationRow).collect()
        };
        let hidden = |mut a: Vec<ApplicationRow>, mut b: Vec<ApplicationRow>| {
            hide_fixed_columns(&mut a);
            hide_fixed_columns(&mut b);
            assert!(a[0].0[0].text == "l" && a[0].0[59].bg.is_some());
            a.iter().zip(&b).all(|(a, b)| a == b)
        };
        assert!(hidden(rows(40, 8, "one"), rows(40, 8, "two")));
        assert!(!hidden(rows(40, 7, "one"), rows(40, 7, "two")));
        assert!(!hidden(rows(20, 8, "one"), rows(20, 8, "two")));
        assert!(!hidden(rows(54, 8, "one"), rows(54, 8, "two")));
    }

    #[test]
    fn only_a_scrollbar_is_hidden_from_the_last_column() {
        use super::*;
        let rows = |thumb: Option<usize>, height: usize| -> Vec<ApplicationRow> {
            let mut vt = Vt::new(20, 8);
            for y in 0..height {
                vt.write(format!("\x1b[{};1Hline {y}\x1b[{};20H{}", y + 1, y + 1, if thumb == Some(y) { "┃" } else { "│" }).as_bytes());
            }
            vt.frame().rows.into_iter().map(ApplicationRow).collect()
        };
        let hidden = |mut r: Vec<ApplicationRow>| { hide_application_scrollbar(&mut r); r.iter().all(|r| r.0[19].text.is_empty()) };
        assert!(hidden(rows(Some(2), 8)));
        assert!(!hidden(rows(None, 8)));
        assert!(!hidden(rows(Some(2), 4)));
        let (mut a, mut b) = (rows(Some(2), 8), rows(Some(3), 8));
        assert!(a[2] != b[2]);
        hide_application_scrollbar(&mut a);
        hide_application_scrollbar(&mut b);
        assert!(a.iter().zip(&b).all(|(a, b)| a == b));
    }

    #[gpui::test]
    fn application_motion_is_clipped_and_stops_on_input(cx: &mut gpui::TestAppContext) {
        use super::*;
        let original = crate::settings::get();
        let mut settings = (*original).clone();
        settings.smooth_scrolling = true;
        crate::settings::set(settings);
        cx.update(gpui_base::init);
        let (terminal, cx) = cx.add_window_view(|_, cx| TerminalView::attach(crate::hc::offline(), "t1".into(), (60, 16), cx));
        cx.run_until_parked();
        terminal.update(cx, |t, cx| {
            let mut g = t.grid.borrow_mut();
            g.vt.write(b"\x1b[?1049h\x1b[?1000h\x1b[?1006h");
            redraw_chat(&mut g.vt, 100);
            cx.notify();
        });
        cx.run_until_parked();
        let position = terminal.read_with(cx, |t, _| t.grid.borrow().origin + point(px(10.), px(40.)));
        for first in [97, 94] {
            cx.simulate_event(ScrollEvent {
                position, delta: ScrollDelta::Lines(point(0., 1.)), touch_phase: TouchPhase::Moved, ..Default::default()
            });
            terminal.update(cx, |t, cx| {
                redraw_chat(&mut t.grid.borrow_mut().vt, first);
                cx.notify();
            });
            cx.run_until_parked();
            terminal.update(cx, |t, _| {
                let mut g = t.grid.borrow_mut();
                let layer = g.application_scroll.layer(Duration::ZERO).unwrap();
                assert_eq!(layer.region, 1..13);
                assert_eq!(layer.offset_rows, -3.);
            });
            cx.simulate_mouse_move(position + point(px(20.), px(0.)), None, Modifiers::default());
            terminal.update(cx, |t, _| assert!(t.grid.borrow_mut().application_scroll.layer(Duration::ZERO).is_some()));
            if first == 97 {
                terminal.update(cx, |t, cx| { t.send_key_event(&synthetic_key("x").unwrap(), false, cx); });
            } else {
                cx.simulate_mouse_down(position, MouseButton::Left, Modifiers::default());
                cx.simulate_mouse_up(position, MouseButton::Left, Modifiers::default());
            }
            terminal.update(cx, |t, _| assert!(t.grid.borrow_mut().application_scroll.layer(Duration::ZERO).is_none()));
        }
        crate::settings::set((*original).clone());
    }

    #[gpui::test]
    fn smooth_scrolling_paints_subrow_input_and_yields_to_mouse_apps(cx: &mut gpui::TestAppContext) {
        use super::*;
        let original = crate::settings::get();
        let mut settings = (*original).clone();
        settings.smooth_scrolling = true;
        settings.pane_scrollbars = true;
        settings.terminal_scroll_speed = 0.5;
        crate::settings::set(settings);
        cx.update(gpui_base::init);
        let (terminal, cx) = cx.add_window_view(|_, cx| TerminalView::attach(crate::hc::offline(), "t1".into(), (40, 5), cx));
        cx.run_until_parked();
        terminal.update(cx, |terminal, cx| {
            let mut g = terminal.grid.borrow_mut();
            for n in 0..1000 { g.vt.write(format!("row {n}\r\n").as_bytes()); }
            cx.notify();
        });
        cx.run_until_parked();
        let (position, height) = terminal.read_with(cx, |terminal, _| {
            let g = terminal.grid.borrow();
            (g.origin + point(px(10.), px(10.)), f32::from(g.cell.height))
        });
        let delta = height / 2.0;
        cx.simulate_event(ScrollEvent { position, delta: ScrollDelta::Pixels(point(px(0.), px(delta))), modifiers: Modifiers::default(), touch_phase: TouchPhase::Moved, ..Default::default() });
        cx.run_until_parked();
        terminal.read_with(cx, |terminal, _| {
            let g = terminal.grid.borrow();
            assert_eq!(g.vt.scroll_metrics().1, 1);
            assert!((g.scroll_offset + height * 0.75).abs() < 0.001);
            let (track, thumb) = (g.track.unwrap(), g.thumb.unwrap());
            assert!((f32::from(track.origin.y + px(g.scroll_offset) - g.origin.y)).abs() < 0.001);
            let sb = g.vt.scrollbar();
            let travel = f32::from(track.size.height - thumb.size.height);
            let expected = ((sb.total - sb.len) as f64 - 0.25) / (sb.total - sb.len) as f64 * travel as f64;
            assert!((f32::from(thumb.origin.y - track.origin.y) as f64 - expected).abs() < 0.001);
        });
        if !cfg!(target_os = "macos") {
            cx.simulate_event(ScrollEvent { position, delta: ScrollDelta::Lines(point(0.0, 0.5)), modifiers: Modifiers::default(), touch_phase: TouchPhase::Moved, ..Default::default() });
            terminal.update(cx, |terminal, cx| {
                let mut g = terminal.grid.borrow_mut();
                let history = g.history_scroll.as_mut().unwrap();
                history.controller.advance(history.epoch.elapsed() + Duration::from_millis(160));
                let p = history.controller.presentation(height as f64).unwrap();
                assert!((p.translate_y_px + height as f64 * 0.5).abs() < 0.001);
                cx.notify();
            });
            cx.run_until_parked();
        }
        terminal.update(cx, |terminal, cx| {
            terminal.grid.borrow_mut().vt.write(b"\x1b[?1000h");
            cx.notify();
        });
        cx.run_until_parked();
        terminal.read_with(cx, |terminal, _| {
            let g = terminal.grid.borrow();
            assert!(g.history_scroll.is_none());
            assert_eq!(g.scroll_offset, 0.0);
        });
        crate::settings::set((*original).clone());
    }

    #[gpui::test]
    fn direct_history_actions_and_thumb_drag_cancel_smooth_motion(cx: &mut gpui::TestAppContext) {
        use super::*;
        let original = crate::settings::get();
        let mut settings = (*original).clone();
        settings.smooth_scrolling = true;
        settings.pane_scrollbars = true;
        crate::settings::set(settings);
        cx.update(gpui_base::init);
        let (terminal, cx) = cx.add_window_view(|_, cx| TerminalView::attach(crate::hc::offline(), "t1".into(), (40, 5), cx));
        terminal.update(cx, |terminal, cx| {
            for n in 0..1000 { terminal.grid.borrow_mut().vt.write(format!("row {n}\r\n").as_bytes()); }
            cx.notify();
        });
        cx.run_until_parked();
        let (position, height) = terminal.read_with(cx, |terminal, _| {
            let g = terminal.grid.borrow();
            (g.origin + point(px(10.), px(10.)), g.cell.height)
        });
        let fractional = ScrollEvent { position, delta: ScrollDelta::Pixels(point(px(0.), height / 4.0)), modifiers: Modifiers::default(), touch_phase: TouchPhase::Moved, ..Default::default() };
        cx.simulate_event(fractional.clone());
        cx.run_until_parked();
        terminal.update(cx, |terminal, cx| terminal.scroll_history(ScrollTarget::Bottom, cx));
        cx.run_until_parked();
        terminal.read_with(cx, |terminal, _| {
            let g = terminal.grid.borrow();
            assert_eq!(g.vt.scroll_metrics().1, 0);
            assert_eq!(g.scroll_offset, 0.0);
        });

        cx.simulate_event(fractional);
        cx.run_until_parked();
        let (thumb, track) = terminal.read_with(cx, |terminal, _| {
            let g = terminal.grid.borrow();
            (g.thumb.unwrap().center(), g.track.unwrap())
        });
        cx.simulate_mouse_down(thumb, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(point(thumb.x, track.top()), Some(MouseButton::Left), Modifiers::default());
        cx.simulate_mouse_up(point(thumb.x, track.top()), MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        terminal.read_with(cx, |terminal, _| {
            let g = terminal.grid.borrow();
            let (maximum, position) = g.vt.scroll_metrics();
            assert_eq!(position, maximum);
            assert_eq!(g.scroll_offset, 0.0);
            assert!(terminal.scrollbar_grab.is_none());
        });
        crate::settings::set((*original).clone());
    }

    #[gpui::test]
    fn terminal_pointer_input_prioritizes_wheel_and_button_responses(cx: &mut gpui::TestAppContext) {
        use super::*;

        cx.update(gpui_base::init);
        let (terminal, cx) = cx.add_window_view(|_, cx| TerminalView::attach(crate::hc::offline(), "t1".into(), (40, 20), cx));
        terminal.update_in(cx, |terminal, window, cx| {
            terminal.grid.borrow_mut().channel = Some(7);
            let pos = point(px(27.), px(27.));
            let wheel = ScrollEvent {
                position: pos,
                delta: ScrollDelta::Lines(point(0., 4.)),
                ..Default::default()
            };
            terminal.scroll(&wheel, window, cx);
            assert!(terminal.typed_at.get().is_none(), "scrollback is local to the app");

            terminal.grid.borrow_mut().vt.write(b"\x1b[?1049h");
            terminal.scroll(&wheel, window, cx);
            assert!(terminal.typed_at.replace(None).is_some(), "wheel sent arrow keys to the program");

            terminal.grid.borrow_mut().vt.write(b"\x1b[?1003h\x1b[?1006h");
            terminal.scroll(&wheel, window, cx);
            assert!(terminal.typed_at.replace(None).is_some(), "wheel sent mouse input to the program");

            let mods = Modifiers::default();
            let left = Some(MouseButton::Left);
            assert!(terminal.mouse(GHOSTTY_MOUSE_ACTION_MOTION, None, pos, mods));
            assert!(terminal.typed_at.get().is_none(), "hover should keep normal output pacing");
            assert!(terminal.mouse(GHOSTTY_MOUSE_ACTION_PRESS, left, pos, mods));
            assert!(terminal.typed_at.replace(None).is_some());
            let hover = point(px(36.), px(36.));
            assert!(terminal.mouse(GHOSTTY_MOUSE_ACTION_MOTION, None, hover, mods));
            assert!(terminal.typed_at.get().is_none(), "an earlier press should not turn hover into a drag");
            let drag = point(px(45.), px(45.));
            assert!(terminal.mouse(GHOSTTY_MOUSE_ACTION_MOTION, left, drag, mods));
            assert!(terminal.typed_at.replace(None).is_some());
            assert!(terminal.mouse(GHOSTTY_MOUSE_ACTION_RELEASE, left, drag, mods));
            assert!(terminal.typed_at.replace(None).is_some());

            terminal.grid.borrow_mut().channel = None;
            terminal.scroll(&wheel, window, cx);
            assert!(terminal.typed_at.get().is_none(), "a detached pane sends nothing");
        });
    }

    #[test]
    fn mouse_buttons_only_follow_the_pane_that_took_each_press() {
        use super::*;
        let mut buttons = Vec::new();
        let left = Some(MouseButton::Left);
        let right = Some(MouseButton::Right);
        assert!(track_mouse_button(&mut buttons, GHOSTTY_MOUSE_ACTION_MOTION, None));
        assert!(!track_mouse_button(&mut buttons, GHOSTTY_MOUSE_ACTION_MOTION, left));
        assert!(!track_mouse_button(&mut buttons, GHOSTTY_MOUSE_ACTION_RELEASE, left));
        assert!(track_mouse_button(&mut buttons, GHOSTTY_MOUSE_ACTION_PRESS, left));
        assert!(track_mouse_button(&mut buttons, GHOSTTY_MOUSE_ACTION_MOTION, left));
        assert!(!track_mouse_button(&mut buttons, GHOSTTY_MOUSE_ACTION_RELEASE, right));
        assert_eq!(buttons, vec![MouseButton::Left]);
        assert!(track_mouse_button(&mut buttons, GHOSTTY_MOUSE_ACTION_PRESS, right));
        assert!(track_mouse_button(&mut buttons, GHOSTTY_MOUSE_ACTION_RELEASE, right));
        assert_eq!(buttons, vec![MouseButton::Left]);
        assert!(!track_mouse_button(&mut buttons, GHOSTTY_MOUSE_ACTION_MOTION, right));
        assert!(track_mouse_button(&mut buttons, GHOSTTY_MOUSE_ACTION_RELEASE, left));
        assert!(buttons.is_empty());
        assert!(!track_mouse_button(&mut buttons, GHOSTTY_MOUSE_ACTION_MOTION, left));
        assert!(!track_mouse_button(&mut buttons, GHOSTTY_MOUSE_ACTION_RELEASE, left));
        assert!(track_mouse_button(&mut buttons, GHOSTTY_MOUSE_ACTION_MOTION, None));
    }

    #[test]
    fn selection_autoscroll_only_runs_outside_the_grid_and_caps_speed() {
        use super::selection_scroll_lines as lines;
        assert_eq!(lines(0.0, 20.0, 40), 0);
        assert_eq!(lines(799.0, 20.0, 40), 0);
        assert_eq!(lines(-1.0, 20.0, 40), -1);
        assert_eq!(lines(800.0, 20.0, 40), 1);
        assert_eq!(lines(-41.0, 20.0, 40), -3);
        assert_eq!(lines(841.0, 20.0, 40), 3);
        assert_eq!(lines(-10_000.0, 20.0, 40), -5);
        assert_eq!(lines(10_000.0, 20.0, 40), 5);
    }

    // The native macOS text system is private to GPUI; creating MacPlatform here
    // requires the main thread. Exercise real shaping directly on Linux instead.
    #[cfg(target_os = "linux")]
    #[test]
    fn ligatures_change_glyphs_without_moving_terminal_cells() {
        use super::*;
        use std::borrow::Cow;

        let system = Arc::new(TextSystem::new(Arc::new(gpui_wgpu::CosmicTextSystem::new_without_system_fonts(crate::settings::DEFAULT_FONT))));
        system.add_fonts(vec![Cow::Borrowed(include_bytes!("../assets/fonts/JetBrainsMono-Variable.ttf"))]).unwrap();
        let text_system = WindowTextSystem::new(system);
        let original = crate::settings::get();
        let mut settings = (*original).clone();
        settings.font_family = crate::settings::DEFAULT_FONT.into();
        for font_size in [px(10.0), px(14.0), px(24.0), px(36.0)] {
            for text in ["a=>b", "a!=b", "a===b", "a->b", "a<=b", "a>=b", "a|>b"] {
                let mut variants = Vec::new();
                for enabled in [false, true] {
                    settings.font_ligatures = enabled;
                    crate::settings::set(settings.clone());
                    let mut font = cell_font(false, false);
                    font.features = ligature_features(enabled);
                    let font_id = text_system.resolve_font(&font);
                    let width = text_system.advance(font_id, font_size, 'M').unwrap().width;
                    let run = TextRun { len: text.len(), font, ..Default::default() };
                    let line = text_system.shape_line(text.into(), font_size, std::slice::from_ref(&run), Some(width));

                    assert!(f32::from(line.width() - width * text.len() as f32).abs() < 0.1, "{text}: width drift");
                    let glyphs: Vec<_> = line.runs.iter().flat_map(|run| &run.glyphs).collect();
                    for glyph in &glyphs {
                        assert!(f32::from(glyph.position.x - width * glyph.index as f32).abs() < 0.1, "{text}: glyph drift");
                    }
                    variants.push(glyphs.iter().map(|glyph| glyph.id).collect::<Vec<_>>());
                    let cell = px(f32::from(width).round());
                    let positions: Vec<_> = (0..text.len()).map(|i| (i, cell * i as f32)).collect();
                    let aligned = text_system.shape_line(text.into(), font_size, &[run], None).with_cell_positions(&positions, cell * text.len() as f32);
                    for glyph in aligned.runs.iter().flat_map(|run| &run.glyphs) {
                        assert!((f32::from(glyph.position.x - cell * glyph.index as f32)).abs() < 0.1, "{text}: rounded grid drift");
                    }
                }
                assert_ne!(variants[0], variants[1], "{text}: ligatures must change the glyphs");
            }
        }
        crate::settings::set((*original).clone());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn ghostty_cells_and_clusters_at_fractional_scales() {
        use super::*;
        use std::borrow::Cow;
        let system = Arc::new(TextSystem::new(Arc::new(gpui_wgpu::CosmicTextSystem::new_without_system_fonts(crate::settings::DEFAULT_FONT))));
        system.add_fonts(vec![Cow::Borrowed(include_bytes!("../assets/fonts/JetBrainsMono-Variable.ttf"))]).unwrap();
        let ts = WindowTextSystem::new(system);
        let font = font(crate::settings::DEFAULT_FONT);
        let id = ts.resolve_font(&font);
        // Ghostty's font tables at 14/16px; zoom and display scaling use physical cells.
        for (fs, scale, width, height, baseline) in [
            (14., 1., 8., 18., 14.), (16., 1., 10., 21., 16.),
            (14., 1.25, 11., 24., 19.), (14., 1.5, 13., 28., 22.),
            (14., 2., 17., 37., 29.),
            (16., 0.9, 9., 18., 14.), (16., 1.1, 11., 24., 19.),
            (13.5, 1., 8., 18., 14.),
        ] {
            let metrics = font_cell_metrics(&ts, id, fs, scale, 1.0, 1.0);
            assert_eq!(metrics.size.map(|v| v * scale), size(px(width), px(height)));
            assert_eq!(metrics.baseline * scale, px(baseline));
            for multiplier in [0.8, 1.3, 2.0] {
                let adjusted = font_cell_metrics(&ts, id, fs, scale, multiplier, 1.0);
                assert_eq!(adjusted.size.width, metrics.size.width);
                assert_eq!(adjusted.size.height * scale, px((height * multiplier).round()));
                let shift = adjusted.baseline - metrics.baseline;
                let half = (f32::from(adjusted.size.height - metrics.size.height) * scale) / 2.0;
                let physical_shift = f32::from(shift) * scale;
                assert!((physical_shift - half.floor()).abs() < 1e-4 || (physical_shift - half.ceil()).abs() < 1e-4);
                assert!((f32::from(adjusted.underline - metrics.underline - shift)).abs() < 1e-4);
                assert!((f32::from(adjusted.strike - metrics.strike - shift)).abs() < 1e-4);
                assert_eq!(adjusted.underline_thickness, metrics.underline_thickness);
            }
            for multiplier in [0.8, 0.95, 1.3, 2.0] {
                let adjusted = font_cell_metrics(&ts, id, fs, scale, 1.0, multiplier);
                assert_eq!(adjusted.size.height, metrics.size.height);
                assert_eq!(adjusted.size.width * scale, px(adjusted_cell_width(width, multiplier)));
                assert_eq!((adjusted.baseline, adjusted.underline, adjusted.strike), (metrics.baseline, metrics.underline, metrics.strike));
            }
            let text = "H".repeat(60);
            let run = TextRun { len: text.len(), font: font.clone(), ..Default::default() };
            let positions: Vec<_> = (0..60).map(|i| (i, metrics.size.width * i as f32)).collect();
            let line = ts.shape_line(text.into(), px(fs), &[run], None).with_cell_positions(&positions, metrics.size.width * 60.);
            for glyph in line.runs.iter().flat_map(|r| &r.glyphs) {
                assert_eq!(glyph.position.x, metrics.size.width * glyph.index as f32);
            }
        }
        // Two code points in one terminal cell retain their shaped relative offset.
        let text = "x\u{301}b";
        let run = TextRun { len: text.len(), font, ..Default::default() };
        let line = ts.shape_line(text.into(), px(14.), &[run], None);
        let original: Vec<_> = line.runs.iter().flat_map(|r| &r.glyphs).map(|g| (g.index, g.position.x)).collect();
        assert!(original.iter().filter(|(index, _)| *index < 3).count() >= 2, "fixture must shape a separate combining mark");
        let aligned = line.with_cell_positions(&[(0, px(0.)), (3, px(8.))], px(16.));
        let glyphs: Vec<_> = aligned.runs.iter().flat_map(|r| &r.glyphs).collect();
        for ((index, x), glyph) in original.iter().zip(&glyphs) {
            if *index < 3 { assert_eq!(glyph.position.x - glyphs[0].position.x, *x - original[0].1); }
            else { assert_eq!(glyph.position.x, px(8.)); }
        }
    }

    /// Ghostty's `renderGlyph` move, in device pixels: half the cell's difference
    /// from the face; CoreText keeps only the part under a whole pixel when the cell
    /// is narrower, FreeType moves only into a wider cell, by whole pixels.
    #[test]
    fn glyph_x_recentres_glyphs_as_ghostty() {
        // (cell, face, CoreText, FreeType), device px
        for (cell, face, core_text, free_type) in [
            (7.0, 7.2, -0.1, 0.0),   // JetBrains Mono 12 pt at 1x
            (14.0, 14.4, -0.2, 0.0), // and at 2x
            (8.0, 8.0, 0.0, 0.0),
            (7.0, 9.6, -0.3, 0.0),   // -1.3: the whole pixel is dropped
            (8.0, 7.6, 0.2, 0.0),    // a wider cell: all the way, or the nearest whole pixel
            (9.0, 7.2, 0.9, 1.0),
        ] {
            let want = if cfg!(target_os = "macos") { core_text } else { free_type };
            let got = super::glyph_x(cell, face);
            assert!((got - want).abs() < 1e-5, "cell {cell}, face {face}: {got}, want {want}");
        }
    }

    /// Text painted on a cell starts `glyph_x` across from it, every glyph of the line
    /// with it (their cell positions come from `with_cell_positions`). gpui places a
    /// glyph on the nearest quarter device pixel, ties toward zero (`Window::paint_glyph`),
    /// so JetBrains Mono 12 pt's -0.1 px CoreText move disappears at 1x and is -0.25
    /// device px at 2x, as in Ghostty.
    #[test]
    fn cell_text_paints_glyph_x_across_from_its_cell() {
        use super::*;
        let quarter = |v: f32| (v.abs() * 4.0 - 0.5).ceil().copysign(v) / 4.0;
        let line = ShapedLine::default();
        for (scale, device) in [(1.0, 0.0), (2.0, -0.25)] {
            let metrics = CellMetrics {
                size: size(px(7.0), px(17.0)),
                glyph_x: px(glyph_x(7.0 * scale, 7.2 * scale) / scale),
                baseline: px(13.0),
                underline: px(15.0),
                underline_thickness: px(1.0),
                strike: px(9.0),
                strike_thickness: px(1.0),
            };
            for column in [0.0, 1.0, 5.0] {
                let cell = point(px(7.0 * column), px(34.0));
                let at = text_origin(&line, cell, metrics);
                assert!(f32::from(at.x - cell.x - metrics.glyph_x).abs() < 1e-4, "column {column} at {scale}x: {:?}", at.x);
                if cfg!(target_os = "macos") {
                    let placed = quarter(f32::from(at.x) * scale) - quarter(f32::from(cell.x) * scale);
                    assert_eq!(placed, device, "column {column} at {scale}x");
                } else {
                    assert_eq!(at.x, cell.x, "FreeType keeps glyphs on a cell narrower than the face");
                }
            }
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn kitty_images_stack_with_cell_backgrounds_and_glyphs_by_z() {
        use super::*;
        use base64::Engine as _;

        struct KittyGrid(Rc<RefCell<Grid>>);
        impl Render for KittyGrid {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let grid = self.0.clone();
                canvas(|_, _, _| {}, move |bounds, _, window, cx| {
                    paint_grid(bounds, &grid, false, None, window, cx);
                }).size_full()
            }
        }

        let platform = Arc::new(gpui_wgpu::CosmicTextSystem::new_without_system_fonts(crate::settings::DEFAULT_FONT));
        TextSystem::new(platform.clone()).add_fonts(vec![
            std::borrow::Cow::Borrowed(include_bytes!("../assets/fonts/JetBrainsMono-Variable.ttf")),
        ]).unwrap();
        let mut cx = HeadlessAppContext::with_platform(platform, Arc::new(()), gpui_platform::current_headless_renderer);
        let window = cx.open_window(size(px(160.), px(100.)), |window, cx| {
            let view = cx.new(|cx| TerminalView::attach(crate::hc::offline(), "t1".into(), (6, 3), cx));
            let grid = view.read(cx).grid.clone();
            {
                let mut grid = grid.borrow_mut();
                grid.fit(6, 3, size(px(9.), px(18.)), window.scale_factor());
                let solid = |rgb: [u8; 3]| base64::engine::general_purpose::STANDARD.encode(rgb.repeat(16));
                let blue = solid([0, 0, 255]);
                let green = solid([0, 255, 0]);
                for (id, col, rows, z, payload) in [
                    (1, 1, 3, -1073741825, &blue),
                    (2, 2, 2, i32::MIN / 2, &blue),
                    (3, 3, 3, -1, &blue),
                    (4, 3, 2, -2, &green),
                    (5, 4, 2, 0, &blue),
                ] {
                    grid.vt.write(format!("\x1b[1;{col}H\x1b_Ga=T,f=24,i={id},s=4,v=4,c=1,r={rows},C=1,z={z},q=2;{payload}\x1b\\").as_bytes());
                }
                grid.vt.write("\x1b[?25l\x1b[H\x1b[48;2;255;0;0m    \x1b[2;1H\x1b[38;2;255;255;255m████\x1b[0m\x1b[3;3H\x1b[38;2;255;255;255m▀".as_bytes());
                let mut theme = vt::theme();
                theme.selection_bg = vt::Rgb(255, 255, 0);
                grid.vt.set_theme(theme);
                grid.vt.select_at(Some(vt::CellPosition { row: 2, col: 2 }), None, "cell").unwrap();
            }
            cx.new(|_| KittyGrid(grid))
        }).unwrap();
        cx.update_window(window.into(), |view, window, cx| {
            let _ = window.draw(cx);
            let image = window.render_to_image().unwrap();
            let view = view.downcast::<KittyGrid>().unwrap();
            let grid = view.read(cx).0.borrow();
            let scale = window.scale_factor();
            let pixel = |col: f32, row: f32| {
                let x = f32::from(grid.origin.x + grid.cell.width * (col + 0.5)) * scale;
                let y = f32::from(grid.origin.y + grid.cell.height * (row + 0.5)) * scale;
                image.get_pixel(x as u32, y as u32).0
            };
            let blue = [0, 0, 255, 255];
            let white = [255, 255, 255, 255];
            assert_eq!(pixel(0., 0.), [255, 0, 0, 255], "deep negative image stays below the cell background");
            assert_eq!(pixel(0., 2.), blue, "deep negative image remains visible on the default background");
            assert_eq!(pixel(2., 2.25), [255, 255, 0, 255], "selection stays visible above the image at z=-1");
            assert_eq!(pixel(2., 1.75), white, "selected glyph stays above the selection background");
            assert_eq!(pixel(1., 0.), blue, "the cutoff itself is above the cell background");
            assert_eq!(pixel(2., 0.), blue, "the higher negative z wins over the overlapping image");
            assert_eq!(pixel(1., 1.), white, "glyph stays above the image at the cutoff");
            assert_eq!(pixel(2., 1.), white, "glyph stays above the image at z=-1");
            assert_eq!(pixel(3., 0.), blue, "image at z=0 covers the cell background");
            assert_eq!(pixel(3., 1.), blue, "image at z=0 covers the glyph");
        }).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn fallback_symbols_fit_their_terminal_cells_pixels() {
        use super::*;
        use std::borrow::Cow;

        struct Symbols;
        impl Render for Symbols {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().size_full().bg(rgb(0x000000)).child(canvas(
                    |_, _, _| {},
                    |_, _, window, cx| {
                        let cell = cell_size(window);
                        for (y, text) in ["🕹", "🖥", "🌡", "🕹\u{fe0f}", "🖥\u{fe0f}", "🌡\u{fe0f}", "M"].iter().enumerate() {
                            let wide = text.contains('\u{fe0f}');
                            let mut row = vec![vt::Cell { text: text.to_string(), wide, fg: vt::Rgb(255, 0, 0), ..Default::default() }];
                            if wide { row.push(vt::Cell::default()); }
                            row.push(vt::Cell { text: "a".into(), fg: vt::Rgb(255, 255, 255), ..Default::default() });
                            for op in row_ops(&row, cell, None, window) {
                                if let RowOp::Text { x, line } = op {
                                    line.paint(point(px(4.) + cell.width * x as f32, cell.height * y as f32), cell.height, TextAlign::Left, None, window, cx).unwrap();
                                }
                            }
                        }
                    },
                ).size_full())
            }
        }

        let platform = Arc::new(gpui_wgpu::CosmicTextSystem::new_without_system_fonts(crate::settings::DEFAULT_FONT));
        let system = TextSystem::new(platform.clone());
        system.add_fonts(vec![
            Cow::Borrowed(include_bytes!("../assets/fonts/JetBrainsMono-Variable.ttf")),
            Cow::Borrowed(include_bytes!("../vendor/ghostty/src/font/res/NotoEmoji-Regular.ttf")),
        ]).unwrap();
        let mut cx = HeadlessAppContext::with_platform(platform, Arc::new(()), gpui_platform::current_headless_renderer);
        let original = crate::settings::get();
        let mut settings = (*original).clone();
        settings.font_family = crate::settings::DEFAULT_FONT.into();
        settings.font_size = 24.;
        crate::settings::set(settings);
        let window = cx.open_window(size(px(120.), px(280.)), |_, cx| cx.new(|_| Symbols)).unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            let _ = window.draw(cx);
            let image = window.render_to_image().unwrap();
            let row: Vec<_> = ["a", "🕹", "a", "🖥", "a", "🌡", "a"].into_iter()
                .map(|text| vt::Cell { text: text.into(), ..Default::default() }).collect();
            let ops = row_ops(&row, cell_size(window), None, window);
            let text: Vec<_> = ops.iter().filter_map(|op| match op {
                RowOp::Text { x, line } => Some((*x, line.font_size)),
                _ => None,
            }).collect();
            assert_eq!(text.len(), 7, "oversized fallback must break a same-style run");
            for (x, size) in text {
                if x % 2 == 0 { assert_eq!(size, px(24.)); }
                else { assert!(size < px(24.)); }
            }
            for text in ["🕹\u{fe0f}", "🖥\u{fe0f}", "🌡\u{fe0f}"] {
                let row = [vt::Cell { text: text.into(), wide: true, ..Default::default() }];
                for op in row_ops(&row, cell_size(window), None, window) {
                    if let RowOp::Text { line, .. } = op { assert_eq!(line.font_size, px(24.)); }
                }
            }
            if let Ok(path) = std::env::var("HERDR_SYMBOL_PIXELS") { image.save(path).unwrap(); }
            let scale = window.scale_factor();
            let cell = cell_size(window);
            for (y, slots) in [1, 1, 1, 2, 2, 2, 1].into_iter().enumerate() {
                let mut inside = 0;
                let mut outside = 0;
                for (x, py, pixel) in image.enumerate_pixels() {
                    let logical_y = py as f32 / scale;
                    if logical_y < f32::from(cell.height) * y as f32 || logical_y >= f32::from(cell.height) * (y + 1) as f32 { continue; }
                    if pixel[0] > 80 && pixel[1] < 20 && pixel[2] < 20 {
                        if x as f32 / scale < 4. + f32::from(cell.width) * slots as f32 { inside += 1; } else { outside += 1; }
                    }
                }
                println!("symbol row {y}: inside={inside}, overflow={outside}");
                assert!(inside > 10, "fixture must draw row {y}");
                assert_eq!(outside, 0, "row {y} glyph must fit its {slots} cell(s)");
            }
        }).unwrap();
        crate::settings::set((*original).clone());
    }

    #[test]
    fn ordinary_output_does_not_enable_ligature_shaping() {
        use super::*;
        let font = font(crate::settings::DEFAULT_FONT);
        assert!(!needs_ligatures("hello world 123 www", &font));
        assert!(!needs_ligatures("a=b - c", &font));
        assert!(needs_ligatures("a=>b -> c", &font));
        assert!(needs_ligatures("界=>", &font));
        assert!(needs_ligatures("fi ->", &gpui::font("Fira Code")));
        assert!(needs_ligatures("fi", &gpui::font("Fira Code")));
    }

    #[gpui::test]
    fn unicode_spaces_are_shaped_but_blank_cells_are_skipped(cx: &mut gpui::TestAppContext) {
        use super::*;
        let window = cx.add_window(|_, _| Empty);
        window.update(cx, |_, window, _| {
            for (text, wide) in [("\u{3000}", true), ("\u{a0}", false), ("\u{2003}", false)] {
                let row = [vt::Cell { text: text.into(), wide, ..Default::default() }, vt::Cell::default()];
                let ops = row_ops(&row, size(px(8.), px(16.)), None, window);
                let runs: Vec<_> = ops.iter().filter_map(|op| match op {
                    RowOp::Text { x, line } => Some((*x, line.text.as_ref())),
                    _ => None,
                }).collect();
                assert_eq!(runs, vec![(0, text)]);
            }
            for text in ["", " ", "   "] {
                for (underline, strike) in [(false, false), (true, false), (false, true)] {
                    let row = [vt::Cell { text: text.into(), underline: underline.then_some(vt::Underline::Single), strike, ..Default::default() }];
                    let ops = row_ops(&row, size(px(8.), px(16.)), None, window);
                    assert_eq!(ops.iter().filter(|op| matches!(op, RowOp::Text { .. })).count(), usize::from(underline || strike));
                }
            }
        }).unwrap();
    }

    #[gpui::test]
    fn underlines_and_strikes_follow_the_cells_in_style_and_color(cx: &mut gpui::TestAppContext) {
        use super::*;
        use vt::{Rgb, Underline};
        let window = cx.add_window(|_, _| Empty);
        window.update(cx, |_, window, _| {
            let (fg, red, blue) = (Rgb(200, 200, 200), Rgb(255, 0, 0), Rgb(0, 0, 255));
            let cell = |text: &str, underline, underline_color| vt::Cell { text: text.into(), fg, underline, underline_color, ..Default::default() };
            let decorations = |row: &[vt::Cell], window: &mut Window| -> Vec<_> {
                row_ops(row, size(px(8.), px(16.)), None, window).iter().filter_map(|op| match op {
                    RowOp::Decoration { from, to, underline, strike } => Some((*from, *to, *underline, *strike)),
                    _ => None,
                }).collect()
            };
            // A tab of bufferline.nvim: a blank, a bar (a sprite), text, a wide character and its tail, a powerline icon.
            let mut row: Vec<_> = ["", "\u{258e}", "a", "\u{754c}", "", "\u{e0b0}"].iter().map(|t| cell(t, Some(Underline::Single), Some(red))).collect();
            row[3].wide = true;
            assert_eq!(decorations(&row, window), vec![(0, 6, Some((Underline::Single, hsla(red))), None)]);
            // A run ends where the style or the color changes; plain cells have none.
            let row = [cell("a", Some(Underline::Curly), Some(red)), cell("b", Some(Underline::Curly), None), cell("c", Some(Underline::Dashed), None), cell("d", None, None), cell("e", Some(Underline::Dashed), None)];
            assert_eq!(decorations(&row, window), vec![
                (0, 1, Some((Underline::Curly, hsla(red))), None),
                (1, 2, Some((Underline::Curly, hsla(fg))), None),
                (2, 3, Some((Underline::Dashed, hsla(fg))), None),
                (4, 5, Some((Underline::Dashed, hsla(fg))), None),
            ]);
            // Faint dims the underline with the text; a strikethrough is in the text's color.
            let struck = |c: vt::Cell| vt::Cell { strike: true, ..c };
            let faint = vt::Cell { faint: true, ..struck(cell("a", Some(Underline::Dotted), Some(red))) };
            assert_eq!(decorations(&[faint], window), vec![(0, 1, Some((Underline::Dotted, hsla(red).opacity(0.6))), Some(hsla(fg).opacity(0.6)))]);
            // Another text color joins an underline that has its own color, but not a strikethrough.
            let row = [cell("a", Some(Underline::Single), Some(red)), vt::Cell { fg: blue, ..cell("b", Some(Underline::Single), Some(red)) }];
            assert_eq!(decorations(&row, window), vec![(0, 2, Some((Underline::Single, hsla(red))), None)]);
            assert_eq!(decorations(&row.map(struck), window).len(), 2);
        }).unwrap();
    }

    #[gpui::test]
    fn ligatures_off_keeps_one_style_run_across_backgrounds(cx: &mut gpui::TestAppContext) {
        use super::*;
        let original = crate::settings::get();
        let mut settings = (*original).clone();
        settings.font_ligatures = false;
        crate::settings::set(settings);
        let mut row: Vec<_> = "a=>b 42".chars().map(|ch| vt::Cell { text: ch.to_string(), ..Default::default() }).collect();
        row[2].bg = Some(vt::Rgb(10, 20, 30));
        let window = cx.add_window(|_, _| Empty);
        window.update(cx, |_, window, _| {
            let ops = row_ops(&row, size(px(8.), px(16.)), None, window);
            let runs: Vec<_> = ops.iter().filter_map(|op| match op {
                RowOp::Text { x, line } => Some((*x, line.text.as_ref())),
                _ => None,
            }).collect();
            assert_eq!(runs, vec![(0, "a=>b 42")]);
        }).unwrap();
        crate::settings::set((*original).clone());
    }

    #[gpui::test]
    fn ligatures_break_at_the_cursor_cell(cx: &mut gpui::TestAppContext) {
        use super::*;
        let original = crate::settings::get();
        let mut settings = (*original).clone();
        settings.font_ligatures = true;
        crate::settings::set(settings);
        let row: Vec<_> = "a=>b".chars().map(|ch| vt::Cell { text: ch.to_string(), ..Default::default() }).collect();
        let window = cx.add_window(|_, _| Empty);

        window.update(cx, |_, window, _| {
            for (cursor, expected) in [
                (None, vec![(0, "a=>b")]),
                (Some(1), vec![(0, "a"), (1, "="), (2, ">b")]),
                (Some(2), vec![(0, "a="), (2, ">"), (3, "b")]),
            ] {
                let ops = row_ops(&row, size(px(8.), px(16.)), cursor, window);
                let runs: Vec<_> = ops.iter().filter_map(|op| match op {
                    RowOp::Text { x, line } => Some((*x, line.text.as_ref())),
                    _ => None,
                }).collect();
                assert_eq!(runs, expected, "cursor: {cursor:?}");
            }
        }).unwrap();
        crate::settings::set((*original).clone());
    }

    #[gpui::test]
    fn copy_on_select_can_be_turned_off(cx: &mut gpui::TestAppContext) {
        use gpui::*;

        struct Root(Entity<super::TerminalView>);
        impl Render for Root {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().w(px(400.)).h(px(100.)).child(self.0.clone())
            }
        }
        cx.update(gpui_base::init);
        let original = crate::settings::get();
        let (root, cx) = cx.add_window_view(|_, cx| {
            Root(cx.new(|cx| super::TerminalView::attach(crate::hc::offline(), "t1".into(), (40, 5), cx)))
        });
        cx.run_until_parked();

        let drag = |root: &Entity<Root>, cx: &mut VisualTestContext| {
            root.update(cx, |root, cx| {
                root.0.update(cx, |terminal, cx| {
                    #[cfg(target_os = "linux")]
                    let primary = cx.read_from_primary().and_then(|item| item.text());
                    terminal.select(super::Select::Press, point(px(1.), px(1.)), cx);
                    terminal.select(super::Select::Drag, point(px(16.), px(1.)), cx);
                    #[cfg(target_os = "linux")]
                    assert_eq!(cx.read_from_primary().and_then(|item| item.text()), primary);
                    terminal.select(super::Select::Release, point(px(31.), px(1.)), cx);
                });
            });
            cx.run_until_parked();
        };
        root.update(cx, |root, cx| {
            root.0.update(cx, |terminal, _| terminal.grid.borrow_mut().vt.write(b"hello"));
        });

        let mut settings = (*original).clone();
        settings.copy_on_select = false;
        crate::settings::set(settings);
        cx.update(|_, app| {
            app.write_to_clipboard(ClipboardItem::new_string("unchanged".into()));
            #[cfg(target_os = "linux")]
            app.write_to_primary(ClipboardItem::new_string("primary unchanged".into()));
        });
        drag(&root, cx);
        #[cfg(target_os = "linux")]
        let selected = root.read_with(cx, |root, cx| root.0.read_with(cx, |terminal, _| terminal.grid.borrow().vt.selection_text().unwrap()));
        cx.update(|_, app| {
            assert_eq!(app.read_from_clipboard().unwrap().text().as_deref(), Some("unchanged"));
            #[cfg(target_os = "linux")]
            assert_eq!(app.read_from_primary().unwrap().text().as_deref(), Some(selected.as_str()));
        });
        let selected = root.update(cx, |root, cx| {
            root.0.update(cx, |terminal, cx| {
                let selected = terminal.grid.borrow().vt.selection_text().unwrap();
                assert!(!selected.is_empty());
                assert!(terminal.copy(cx));
                selected
            })
        });
        cx.update(|_, app| {
            assert_eq!(app.read_from_clipboard().unwrap().text().as_deref(), Some(selected.as_str()));
            #[cfg(target_os = "linux")]
            assert_eq!(app.read_from_primary().unwrap().text().as_deref(), Some(selected.as_str()));
            app.write_to_clipboard(ClipboardItem::new_string("unchanged".into()));
        });

        let mut settings = (*original).clone();
        settings.copy_on_select = true;
        crate::settings::set(settings);
        drag(&root, cx);
        let selected = root.read_with(cx, |root, cx| root.0.read_with(cx, |terminal, _| terminal.grid.borrow().vt.selection_text().unwrap()));
        assert!(!selected.is_empty());
        cx.update(|_, app| {
            assert_eq!(app.read_from_clipboard().unwrap().text().as_deref(), Some(selected.as_str()));
        });
        crate::settings::set((*original).clone());
    }

    #[gpui::test]
    fn a_click_the_program_takes_ends_the_selection(cx: &mut gpui::TestAppContext) {
        use gpui::*;

        struct Root(Entity<super::TerminalView>);
        impl Render for Root {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().w(px(400.)).h(px(100.)).child(self.0.clone())
            }
        }
        cx.update(gpui_base::init);
        let (root, cx) = cx.add_window_view(|_, cx| {
            Root(cx.new(|cx| super::TerminalView::attach(crate::hc::offline(), "t1".into(), (40, 5), cx)))
        });
        cx.run_until_parked();
        let terminal = root.read_with(cx, |root, _| root.0.clone());
        terminal.update(cx, |t, _| {
            let mut g = t.grid.borrow_mut();
            // The program tracks the mouse, and a Shift+drag selected some text.
            g.vt.write(b"\x1b[?1000hold text");
            g.vt.select(super::Select::Press, 0, 0, 0., 5., 10., 60.);
            g.vt.select(super::Select::Drag, 2, 0, 25., 5., 10., 60.);
            g.vt.select(super::Select::Release, 2, 0, 25., 5., 10., 60.);
            assert!(g.vt.mouse_tracking());
            assert!(g.vt.selection_text().is_some());
        });
        cx.simulate_mouse_down(point(px(50.), px(50.)), MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(point(px(50.), px(50.)), MouseButton::Left, Modifiers::default());
        assert_eq!(terminal.read_with(cx, |t, _| t.grid.borrow().vt.selection_text()), None);
    }

    #[gpui::test]
    fn ligatures_break_at_selection_boundaries(cx: &mut gpui::TestAppContext) {
        use super::*;
        let original = crate::settings::get();
        let mut settings = (*original).clone();
        settings.font_ligatures = true;
        crate::settings::set(settings);
        let mut vt = Vt::new(30, 2);
        vt.write(b"a=>b");
        vt.select(Select::Press, 2, 0, 25., 5., 10., 60.);
        vt.select(Select::Drag, 3, 0, 30., 5., 10., 60.);
        vt.select(Select::Release, 3, 0, 30., 5., 10., 60.);
        assert_eq!(vt.selection_text().as_deref(), Some(">"));
        let window = cx.add_window(|_, _| Empty);

        window.update(cx, |_, window, _| {
            let ops = row_ops(&vt.frame().rows[0], size(px(8.), px(16.)), None, window);
            let runs: Vec<_> = ops.iter().filter_map(|op| match op {
                RowOp::Text { x, line } => Some((*x, line.text.as_ref())),
                _ => None,
            }).collect();
            assert_eq!(runs, vec![(0, "a="), (2, ">"), (3, "b")]);
        }).unwrap();
        crate::settings::set((*original).clone());
    }

    #[gpui::test]
    fn ligatures_keep_wide_neighbors_in_their_columns(cx: &mut gpui::TestAppContext) {
        use super::*;
        let original = crate::settings::get();
        let window = cx.add_window(|_, _| Empty);
        let mut vt = Vt::new(30, 2);
        vt.write("界->😀=>中!=x".as_bytes());
        window.update(cx, |_, window, _| {
            for (font_size, zoom) in [(10.0, 1.0), (18.0, 1.5), (24.0, 2.0)] {
                let mut settings = (*original).clone();
                settings.font_ligatures = true;
                settings.font_size = font_size;
                settings.zoom = zoom;
                crate::settings::set(settings);
                let ops = row_ops(&vt.frame().rows[0], size(px(8.), px(16.)), None, window);
                let runs: Vec<_> = ops.iter().filter_map(|op| match op {
                    RowOp::Text { x, line } => Some((*x, line.text.as_ref())),
                    _ => None,
                }).collect();
                assert_eq!(runs, vec![(0, "界"), (2, "->"), (4, "😀"), (6, "=>"), (8, "中"), (10, "!=x")]);
            }
        }).unwrap();
        crate::settings::set((*original).clone());
    }

    struct Empty;
    impl gpui::Render for Empty {
        fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl gpui::IntoElement {
            gpui::div()
        }
    }

    #[gpui::test]
    fn missing_icons_render_as_text_at_every_position(cx: &mut gpui::TestAppContext) {
        let window = cx.add_window(|_, _| Empty);
        window.update(cx, |_, window, _| {
            for missing in ['\u{f557}', '\u{f85a}'] {
                assert!(super::icon_glyph(missing).is_none());
                assert!(super::icon_glyph('\u{f10d}').is_some());
                for (underline, strike) in [(false, false), (true, false), (false, true), (true, true)] {
                    for text in [format!("{missing}a\u{f10d}"), format!("\u{f10d}{missing}a"), format!("a\u{f10d}{missing}")] {
                        let row: Vec<_> = text.chars().map(|c| crate::vt::Cell {
                            text: c.to_string(), underline: underline.then_some(crate::vt::Underline::Single), strike, ..Default::default()
                        }).collect();
                        let ops = super::row_ops(&row, gpui::size(gpui::px(8.0), gpui::px(16.0)), None, window);
                        let rendered: String = ops.iter().filter_map(|op| match op {
                            super::RowOp::Text { line, .. } => Some(line.text.as_ref()),
                            _ => None,
                        }).collect();
                        assert!(rendered.contains(missing), "{text:?}, underline={underline}, strike={strike}");
                        assert!(rendered.contains('\u{f10d}'));
                        assert!(!ops.iter().any(|op| matches!(op, super::RowOp::Icon { .. })));
                        let positions: Vec<_> = ops.iter().filter_map(|op| match op {
                            super::RowOp::Text { x, line } => { assert!(!line.text.is_empty()); Some(*x) }
                            super::RowOp::Icon { x, .. } => Some(*x),
                            _ => None,
                        }).collect();
                        assert!(positions.windows(2).all(|pair| pair[0] < pair[1]));
                    }
                }
            }
        }).unwrap();
    }

    #[gpui::test]
    fn icons_available_in_the_terminal_font_stay_in_one_text_run(cx: &mut gpui::TestAppContext) {
        let window = cx.add_window(|_, _| Empty);
        window.update(cx, |_, window, _| {
            // The test text system supplies every glyph in the requested font.
            for (bold, italic) in [(false, false), (true, false), (false, true)] {
                for text in ["\u{f1c0}\u{f0e7} 99.6%", "\u{f0e4} 54 t/s", "\u{f233} \u{f0e7}"] {
                    let row: Vec<_> = text.chars().map(|c| crate::vt::Cell {
                        text: c.to_string(), bold, italic, ..Default::default()
                    }).collect();
                    let ops = super::row_ops(&row, gpui::size(gpui::px(8.0), gpui::px(16.0)), None, window);
                    assert_eq!(ops.len(), 1, "{text:?}");
                    let super::RowOp::Text { x, line } = &ops[0] else { panic!("configured font was bypassed") };
                    assert_eq!(*x, 0);
                    assert_eq!(line.text.as_ref(), text);
                }
            }
        }).unwrap();
    }

    #[test]
    fn only_rows_that_changed_are_built_again() {
        use super::*;
        fn paint(last: Vec<PaintedRow>, vt: &mut Vt, ligatures: bool, built: &mut Vec<String>) -> Vec<PaintedRow> {
            let frame = vt.frame();
            let cursor = frame.cursor_cell.filter(|_| ligatures);
            keep_rows(last, &frame.rows, cursor, |row, _| {
                built.push(row.iter().map(|c| c.text.as_str()).collect());
                Vec::new()
            })
        }
        let mut vt = Vt::new(10, 4);
        let mut built = Vec::new();
        vt.write(b"a\r\nb\r\nc\r\nd");
        let painted = paint(Vec::new(), &mut vt, false, &mut built);
        assert_eq!(built, ["a", "b", "c", "d"]);

        built.clear();
        let painted = paint(painted, &mut vt, false, &mut built);
        assert!(built.is_empty(), "nothing changed: {built:?}");

        // Output scrolls the screen: every row moved, one is new.
        vt.write(b"\r\ne");
        let painted = paint(painted, &mut vt, false, &mut built);
        assert_eq!(built, ["e"]);

        built.clear();
        vt.write(b"\x1b[2;1HC\x1b[4;2H");
        let painted = paint(painted, &mut vt, false, &mut built);
        assert_eq!(built, ["C"]);

        // With ligatures the cursor's row is shaped around it: the row it
        // leaves and the row it enters are built again.
        let painted = paint(painted, &mut vt, true, &mut built);
        built.clear();
        vt.write(b"\r\nf");
        paint(painted, &mut vt, true, &mut built);
        assert_eq!(built, ["e", "f"]);
    }

    #[gpui::test]
    fn private_use_rows_always_advance(cx: &mut gpui::TestAppContext) {
        let window = cx.add_window(|_, _| Empty);
        window.update(cx, |_, window, _| {
            for code in (0xe000..=0xf8ff).chain(0xf0000..=0xf0fff) {
                let text = char::from_u32(code).unwrap().to_string();
                for decorated in [false, true] {
                    let row = [crate::vt::Cell { text: text.clone(), underline: decorated.then_some(crate::vt::Underline::Single), strike: decorated, ..Default::default() }];
                    let ops = super::row_ops(&row, gpui::size(gpui::px(8.0), gpui::px(16.0)), None, window);
                    assert_eq!(ops.iter().filter(|op| !matches!(op, super::RowOp::Decoration { .. })).count(), 1, "U+{code:X}");
                    match &ops[0] {
                        super::RowOp::Text { x, line } => { assert_eq!(*x, 0); assert_eq!(line.text.as_ref(), text); }
                        super::RowOp::Icon { x, .. } => assert_eq!(*x, 0),
                        super::RowOp::Sprite { x, text: rendered, .. } => { assert_eq!(*x, 0); assert_eq!(*rendered, text); }
                        _ => panic!("PUA cell was not rendered: U+{code:X}"),
                    }
                }
            }
        }).unwrap();
    }

    #[test]
    fn clipboard_tiff_and_bmp_become_png() {
        use super::{paste_image_bytes, ImageFormat};
        let original = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(2, 3, image::Rgba([12, 34, 56, 255])));
        for (source, format) in [(image::ImageFormat::Tiff, ImageFormat::Tiff), (image::ImageFormat::Bmp, ImageFormat::Bmp)] {
            let mut encoded = std::io::Cursor::new(Vec::new());
            original.write_to(&mut encoded, source).unwrap();
            let (format, bytes) = paste_image_bytes(format, encoded.get_ref()).unwrap();
            assert_eq!(format, ImageFormat::Png);
            assert_eq!(image::guess_format(&bytes).unwrap(), image::ImageFormat::Png);
            assert_eq!(image::load_from_memory(&bytes).unwrap().to_rgba8(), original.to_rgba8());
        }
        assert!(paste_image_bytes(ImageFormat::Tiff, b"broken").is_none());
        let (_, bytes) = paste_image_bytes(ImageFormat::Jpeg, b"unchanged").unwrap();
        assert!(matches!(bytes, std::borrow::Cow::Borrowed(_)));
        assert_eq!(&*bytes, b"unchanged");
    }

    #[test]
    fn a_titles_spinner_is_not_part_of_it() {
        use super::shown_title;
        assert_eq!(shown_title("\u{2733} Fix the tests"), "Fix the tests", "Claude Code's");
        assert_eq!(shown_title("\u{280b} working"), "working", "braille");
        assert_eq!(shown_title("\u{25d0} \u{2733}  two of them"), "two of them");
        assert_eq!(shown_title("~/Projects/herdr"), "~/Projects/herdr", "a folder keeps its ~");
        assert_eq!(shown_title("\u{03c0} - pi"), "\u{03c0} - pi", "a letter is no spinner");
        assert_eq!(shown_title("\u{2733}"), "\u{2733}", "nothing after it: kept");
        assert_eq!(shown_title("\u{2713} build"), "\u{2713} build", "a status icon stays");
        assert_eq!(shown_title("\u{2717} build"), "\u{2717} build");
    }

    #[test]
    fn a_spinner_after_a_short_prefix_is_not_part_of_it() {
        use super::shown_title;
        assert_eq!(shown_title("\u{03c0} \u{2839} fix the tests"), "\u{03c0} fix the tests", "omp's");
        assert_eq!(shown_title("\u{03c0} \u{2827} fix the tests"), "\u{03c0} fix the tests", "every frame alike");
        assert_eq!(shown_title("\u{03c0} \u{2839}"), "\u{03c0}", "nothing after it");
        assert_eq!(shown_title("\u{2839} fix the tests"), "fix the tests", "codex's, in front");
        assert_eq!(shown_title("\u{2733} Fix the tests"), "Fix the tests", "Claude Code's");
        assert_eq!(shown_title("repo \u{00b7} branch"), "repo \u{00b7} branch", "a middle dot between words stays");
        assert_eq!(shown_title("\u{03c0} \u{00b7} task"), "\u{03c0} \u{00b7} task", "only braille after a prefix");
        assert_eq!(shown_title("herdr \u{2839} task"), "herdr \u{2839} task", "a word is no prefix");
        assert_eq!(shown_title("\u{2839}"), "\u{2839}", "only a spinner: kept");
        assert_eq!(shown_title("\u{2839} \u{2838}"), "\u{2839} \u{2838}");
    }

    use super::key_bytes;
    use crate::vt::Vt;
    use gpui::{KeyDownEvent, Keystroke, Modifiers};

    #[test]
    fn mouse_modifiers_reach_clicks_drags_and_wheels_in_each_encoding() {
        use ghostty_sys::*;
        let size = (80, 24, 10.0, 20.0);
        for mode in [0, 1005, 1006, 1015, 1016] {
            for (mods, bits) in [
                (Modifiers::default(), 0),
                (Modifiers { shift: true, ..Modifiers::default() }, 4),
                (Modifiers { alt: true, ..Modifiers::default() }, 8),
                (Modifiers { control: true, ..Modifiers::default() }, 16),
                (Modifiers { shift: true, alt: true, control: true, ..Modifiers::default() }, 28),
            ] {
                let mut vt = Vt::new(80, 24);
                vt.write(b"\x1b[?1002h");
                if mode != 0 {
                    vt.write(format!("\x1b[?{mode}h").as_bytes());
                }
                let expected = |button: u8, release, x: u8| match mode {
                    1006 => format!("\x1b[<{};{};2{}", button + bits, x / 10 + 1, if release { 'm' } else { 'M' }).into_bytes(),
                    1016 => format!("\x1b[<{};{x};25{}", button + bits, if release { 'm' } else { 'M' }).into_bytes(),
                    1015 => format!("\x1b[{};{};2M", if release { 3 } else { button } + bits + 32, x / 10 + 1).into_bytes(),
                    _ => vec![0x1b, b'[', b'M', if release { 3 } else { button } + bits + 32, x / 10 + 33, 34],
                };
                for (action, button, release, x) in [
                    (GHOSTTY_MOUSE_ACTION_PRESS, 0, false, 15),
                    (GHOSTTY_MOUSE_ACTION_MOTION, 32, false, 25),
                    (GHOSTTY_MOUSE_ACTION_RELEASE, 0, true, 25),
                ] {
                    assert_eq!(
                        vt.encode_mouse(action, Some(GHOSTTY_MOUSE_BUTTON_LEFT), super::mouse_mods(mods), x as f32, 25.0, size, true),
                        expected(button, release, x),
                        "mode {mode}, modifiers {bits}, action {action}",
                    );
                }
                let wheels = super::scroll_mouse_bytes(&mut vt, gpui::point(1, 1), mods, 15.0, 25.0, size);
                assert_eq!(wheels, [expected(64, false, 15), expected(66, false, 15)].concat(), "mode {mode}, modifiers {bits}");
            }
        }
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn wheel_page_scroll_preserves_fractional_and_multiple_notches() {
        use gpui::{point, px, size, ScrollDelta, TouchPhase};
        let cell = size(px(10.), px(20.));
        for speed in [1., 2.] {
            for direction in [-1, 1] {
                for (ticks, events, pages) in [(30, 4, 1), (120, 1, 1), (240, 1, 2)] {
                    let lines = (direction * ticks) as f32 / 120. * u32::MAX as f32;
                    let delta = ScrollDelta::Lines(point(lines, lines));
                    let mut scrolled = point(0., 0.);
                    let mut total = point(0, 0);
                    for _ in 0..events {
                        total += super::scroll_delta_steps(&mut scrolled, delta, TouchPhase::Moved, cell, 83, 25, speed);
                    }
                    assert_eq!(total, point(direction * pages * 83, direction * pages * 25));
                }
            }
        }
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn wheel_page_scroll_bounds_mouse_reports_and_alternate_screen_arrows() {
        use gpui::{point, px, size, ScrollDelta, TouchPhase};
        let cell = size(px(10.), px(20.));
        let mut scrolled = point(0., 0.);
        let mut vt = Vt::new(80, 24);
        vt.write(b"\x1b[?1049h");
        let page = u32::MAX as f32;
        for (lines, speed, count) in [(3., 1., 3), (-3., 2., -6), (page, 0.1, 24), (-page, 5., -24)] {
            let steps = super::scroll_delta_steps(&mut scrolled, ScrollDelta::Lines(point(0., lines)), TouchPhase::Moved, cell, 80, 24, speed);
            assert_eq!(steps, point(0, count));
            let n = count.unsigned_abs() as usize;
            let arrow = if count > 0 { b"\x1b[A" } else { b"\x1b[B" };
            assert_eq!(super::scroll_arrow_bytes(&mut vt, steps.y), arrow.repeat(n));
            vt.write(b"\x1b[?1000h\x1b[?1006h");
            let report = if count > 0 { b"\x1b[<64;2;2M" } else { b"\x1b[<65;2;2M" };
            assert_eq!(super::scroll_mouse_bytes(&mut vt, steps, Modifiers::default(), 15., 25., (80, 24, 10., 20.)), report.repeat(n));
            vt.write(b"\x1b[?1000l");
        }
    }

    #[test]
    fn scroll_speed_accumulates_wheel_and_trackpad_remainders_in_mouse_reports() {
        use gpui::{point, px, size, ScrollDelta, TouchPhase};
        let cell = size(px(10.0), px(20.0));
        for (delta, expected) in [
            (ScrollDelta::Lines(point(0.0, 1.0)), if cfg!(target_os = "macos") { vec![1, 2, 1, 2] } else { vec![0, 1, 0, 1] }),
            (ScrollDelta::Pixels(point(px(0.0), px(10.0))), vec![0, 0, 0, 1]),
        ] {
            let mut scrolled = point(0.0, 0.0);
            let mut vt = Vt::new(80, 24);
            vt.write(b"\x1b[?1000h\x1b[?1006h");
            for count in expected {
                let steps = super::scroll_delta_steps(&mut scrolled, delta, TouchPhase::Moved, cell, 80, 24, 0.5);
                assert_eq!(steps, point(0, count));
                assert_eq!(super::scroll_mouse_bytes(&mut vt, steps, Modifiers::default(), 15.0, 25.0, (80, 24, 10.0, 20.0)),
                    b"\x1b[<64;2;2M".repeat(count as usize));
            }
        }
        // Ghostty's multiplier affects the vertical axis only.
        let mut scrolled = point(0.0, 0.0);
        assert_eq!(super::scroll_delta_steps(&mut scrolled, ScrollDelta::Lines(point(1.0, 0.0)), TouchPhase::Moved, cell, 80, 24, 0.5), point(1, 0));
        assert_eq!(super::scroll_delta_steps(&mut scrolled, ScrollDelta::Pixels(point(px(10.0), px(-40.0))), TouchPhase::Moved, cell, 80, 24, 0.5), point(1, -1));
    }

    #[test]
    fn adjusted_cell_width_rounds_half_pixels_like_ghostty() {
        for (width, multiplier, expected) in [
            (10.0, 0.95, 10.0), (14.0, 0.95, 13.0), (16.0, 0.95, 15.0), (10.0, 1.05, 11.0),
            (30.0, 1.05, 32.0), (50.0, 1.05, 53.0), (50.0, 1.15, 57.0), (45.0, 1.3, 59.0), (8.0, 1.0, 8.0),
        ] {
            assert_eq!(super::adjusted_cell_width(width, multiplier), expected, "{width} x {multiplier}");
        }
    }

    #[test]
    fn adjusted_rows_split_odd_pixels_like_ghostty() {
        assert_eq!(super::adjusted_cell_height(20.0, 20.0, 0.1, 1.3), (26.0, 3.0));
        assert_eq!(super::adjusted_cell_height(21.0, 21.0, 0.1, 2.0), (42.0, 11.0));
        assert_eq!(super::adjusted_cell_height(21.0, 21.0, -0.1, 2.0), (42.0, 10.0));
        assert_eq!(super::adjusted_cell_height(21.0, 21.0, 0.1, 0.8), (17.0, -2.0));
    }

    #[test]
    fn touchpad_moves_add_up_to_whole_lines() {
        use gpui::TouchPhase::*;
        let mut s = 0.0;
        assert_eq!(super::scroll_steps(&mut s, Started, 0.0, 40.0), 0);
        let total: i32 = (0..12).map(|_| super::scroll_steps(&mut s, Moved, 0.25, 40.0)).sum();
        assert_eq!(total, 3, "twelve quarter lines: not twelve lines");
        assert_eq!(super::scroll_steps(&mut s, Started, 0.0, 40.0), 0);
        assert_eq!(super::scroll_steps(&mut s, Moved, -0.5, 40.0), 0, "a new gesture forgets the last one's leftover");
        assert_eq!(super::scroll_steps(&mut s, Moved, -0.6, 40.0), -1);
    }

    #[test]
    fn horizontal_and_vertical_scroll_report_sgr_wheel_buttons() {
        use gpui::{point, px, size, ScrollDelta, TouchPhase};
        let mut vt = Vt::new(80, 24);
        vt.write(b"\x1b[?1000h\x1b[?1006h");
        let cell = size(px(10.0), px(20.0));
        let mut scrolled = point(0.0, 0.0);
        for (delta, expected) in [
            (point(10.0, 0.0), b"\x1b[<66;2;2M".as_slice()),
            (point(-10.0, 0.0), b"\x1b[<67;2;2M".as_slice()),
            (point(0.0, 20.0), b"\x1b[<64;2;2M".as_slice()),
            (point(0.0, -20.0), b"\x1b[<65;2;2M".as_slice()),
            (point(-10.0, 20.0), b"\x1b[<64;2;2M\x1b[<67;2;2M".as_slice()),
        ] {
            let steps = super::scroll_delta_steps(&mut scrolled, ScrollDelta::Pixels(point(px(delta.x), px(delta.y))), TouchPhase::Moved, cell, 80, 24, 1.0);
            assert_eq!(super::scroll_mouse_bytes(&mut vt, steps, Modifiers::default(), 15.0, 25.0, (80, 24, 10.0, 20.0)), expected);
        }
        let steps = super::scroll_delta_steps(&mut scrolled, ScrollDelta::Lines(point(1.0, -1.0)), TouchPhase::Moved, cell, 80, 24, 1.0);
        let count = if cfg!(target_os = "macos") { 3 } else { 1 };
        assert_eq!(steps, point(1, -count));
        assert_eq!(super::scroll_mouse_bytes(&mut vt, steps, Modifiers::default(), 15.0, 25.0, (80, 24, 10.0, 20.0)), [b"\x1b[<65;2;2M".repeat(count as usize), b"\x1b[<66;2;2M".to_vec()].concat());
    }

    #[test]
    fn scroll_axes_accumulate_independently_and_reset_together() {
        use gpui::{point, px, size, ScrollDelta, TouchPhase::*};
        let mut scrolled = point(0.0, 0.0);
        let mut steps = |phase, x, y| super::scroll_delta_steps(&mut scrolled, ScrollDelta::Pixels(point(px(x), px(y))), phase, size(px(10.0), px(20.0)), 80, 24, 1.0);
        assert_eq!(steps(Moved, 6.0, 8.0), point(0, 0));
        assert_eq!(steps(Moved, 5.0, 8.0), point(1, 0));
        assert_eq!(steps(Moved, 0.0, 8.0), point(0, 1));
        assert_eq!(steps(Started, 0.0, 0.0), point(0, 0));
        assert_eq!(steps(Moved, -9.0, -19.0), point(0, 0));
        assert_eq!(steps(Moved, -2.0, -2.0), point(-1, -1));
        assert_eq!(steps(Ended, 100.0, 100.0), point(0, 0));
    }

    #[test]
    fn macos_wheel_events_scroll_as_in_ghostty() {
        use super::macos_wheel_steps as steps;
        assert_eq!(steps(0.1), 3, "a slow notch");
        assert_eq!(steps(-0.1), -3);
        assert_eq!(steps(1.5), 4, "a fast spin's tick, its half line dropped");
        assert_eq!(steps(0.0), 0);
    }

    #[test]
    fn alternate_screen_padding_ignores_short_highlights_and_preserves_bands() {
        use super::*;
        use GridEdge::*;
        let mut vt = Vt::new(12, 10);
        let base = Rgb(24, 87, 149);
        let band = Rgb(65, 43, 21);
        let full = [(Top, 0..12, hsla(base)), (Bottom, 0..12, hsla(base)), (Left, 0..10, hsla(base)), (Right, 0..10, hsla(base))];
        let runs = |vt: &mut Vt| {
            let frame = vt.frame();
            let mut runs = Vec::new();
            if frame.alt_screen {
                padding_runs(&frame, padding_background(&frame, None).flatten(), |edge, cells, color| runs.push((edge, cells, color)));
            }
            runs
        };
        assert!(runs(&mut vt).is_empty());

        vt.write(b"\x1b[?1049h");
        let fill = |vt: &mut Vt| {
            for row in 1..=10 {
                vt.write(format!("\x1b[{row};1H\x1b[48;2;24;87;149m\x1b[2K").as_bytes());
            }
            vt.write(b"\x1b[0m");
        };
        for (row, col) in [(1, 1), (4, 1), (7, 1), (5, 12), (1, 8), (10, 8)] {
            fill(&mut vt);
            vt.write(format!("\x1b[{row};{col}H\x1b[38;2;65;43;21;7m \x1b[0m").as_bytes());
            assert_eq!(runs(&mut vt), full);
        }
        vt.write(b"\x1b[1;5H\x1b[48;2;65;43;21m   \x1b[0m");
        assert_eq!(runs(&mut vt), full);
        vt.select_at(Some(vt::CellPosition { row: 0, col: 0 }), None, "cell").unwrap();
        assert!(vt.frame().rows[0][0].selection_bg.is_some());
        assert_eq!(runs(&mut vt), full);

        fill(&mut vt);
        vt.write(b"\x1b[10;1H\x1b[48;2;65;43;21m\x1b[2K\x1b[0m");
        assert_eq!(runs(&mut vt), [
            (Top, 0..12, hsla(base)), (Bottom, 0..12, hsla(band)),
            (Left, 0..9, hsla(base)), (Left, 9..10, hsla(band)),
            (Right, 0..9, hsla(base)), (Right, 9..10, hsla(band)),
        ]);
        vt.write(b"\x1b[?1049l");
        assert!(runs(&mut vt).is_empty());
    }

    #[test]
    fn the_base_color_stays_through_small_changes_in_coverage() {
        use super::*;
        let mut vt = Vt::new(10, 10);
        let blue = Some(Rgb(24, 87, 149));
        vt.write(b"\x1b[?1049h");
        for row in 1..=7 {
            vt.write(format!("\x1b[{row};1H\x1b[48;2;24;87;149m\x1b[2K").as_bytes());
        }
        let mut base = padding_background(&vt.frame(), None);
        assert_eq!(base, None);
        vt.write(b"\x1b[8;1H\x1b[48;2;24;87;149m\x1b[2K");
        base = padding_background(&vt.frame(), base);
        assert_eq!(base, Some(blue));
        for _ in 0..3 {
            vt.write(b"\x1b[8;1H\x1b[49m\x1b[2K");
            base = padding_background(&vt.frame(), base);
            assert_eq!(base, Some(blue));
            vt.write(b"\x1b[8;1H\x1b[48;2;24;87;149m\x1b[2K");
            base = padding_background(&vt.frame(), base);
            assert_eq!(base, Some(blue));
        }
        vt.write(b"\x1b[7;1H\x1b[49m\x1b[2K\x1b[8;1H\x1b[2K");
        base = padding_background(&vt.frame(), base);
        assert_eq!(base, None);
        vt.write(b"\x1b[7;1H\x1b[48;2;24;87;149m\x1b[2K");
        assert_eq!(padding_background(&vt.frame(), base), None);
    }

    #[test]
    fn periodic_scrolling_rows_keep_the_majority_background() {
        use super::*;
        let mut vt = Vt::new(100, 80);
        vt.write(b"\x1b[?1049h");
        let draw_row = |vt: &mut Vt, row, logical_row| {
            let sgr = if logical_row % 5 == 3 { "173;55;79" } else { "24;87;149" };
            vt.write(format!("\x1b[{row};1H\x1b[48;2;{sgr}m\x1b[2K").as_bytes());
        };
        for row in 1..=80 {
            draw_row(&mut vt, row, row);
        }
        let blue = Some(Some(Rgb(24, 87, 149)));
        assert_eq!(padding_background(&vt.frame(), None), blue);
        for offset in 1..=5 {
            vt.write(b"\x1b[1S");
            draw_row(&mut vt, 80, 80 + offset);
            assert_eq!(padding_background(&vt.frame(), blue), blue);
            assert_eq!(padding_background(&vt.frame(), None), blue);
        }
    }

    #[test]
    fn a_centered_popup_keeps_the_color_around_it() {
        use super::*;
        let mut vt = Vt::new(100, 40);
        vt.write(b"\x1b[?1049h\x1b[48;2;24;87;149m\x1b[2J");
        let blue = Some(Some(Rgb(24, 87, 149)));
        let base = padding_background(&vt.frame(), None);
        assert_eq!(base, blue);
        let popup = " ".repeat(90);
        for row in 4..=37 {
            vt.write(format!("\x1b[{row};6H\x1b[48;2;173;55;79m{popup}").as_bytes());
        }
        let frame = vt.frame();
        assert_eq!(padding_background(&frame, None), None);
        assert_eq!(padding_background(&frame, base), blue);
    }

    #[test]
    fn a_tab_line_continues_around_short_accents_and_into_the_corner() {
        use super::*;
        use GridEdge::*;
        let mut vt = Vt::new(14, 8);
        vt.write(b"\x1b[?1049h\x1b[48;2;24;87;149m\x1b[2J\x1b[1;1H\x1b[48;2;173;55;79m\x1b[2K");
        vt.write(b"\x1b[1;7H\x1b[48;2;232;174;59m \x1b[1;14H\x1b[48;2;232;174;59mX");
        let frame = vt.frame();
        let blue = Rgb(24, 87, 149);
        let pink = hsla(Rgb(173, 55, 79));
        let mut runs = Vec::new();
        padding_runs(&frame, Some(blue), |edge, cells, color| runs.push((edge, cells, color)));
        assert_eq!(runs, [
            (Top, 0..14, pink), (Bottom, 0..14, hsla(blue)),
            (Left, 0..1, pink), (Left, 1..8, hsla(blue)),
            (Right, 0..1, pink), (Right, 1..8, hsla(blue)),
        ]);
    }

    #[test]
    fn a_mixed_screen_keeps_the_default_background() {
        use super::*;
        let mut vt = Vt::new(8, 6);
        vt.write(b"\x1b[?1049h\x1b[1;1H\x1b[42m\x1b[2K\x1b[6;1H\x1b[41m\x1b[2K\x1b[0m");
        let frame = vt.frame();
        assert_eq!(padding_background(&frame, None), None);
        let mut runs = Vec::new();
        padding_runs(&frame, None, |edge, cells, color| runs.push((edge, cells, color)));
        assert_eq!(runs, [
            (GridEdge::Top, 0..8, hsla(vt::theme().palette16[2])),
            (GridEdge::Bottom, 0..8, hsla(vt::theme().palette16[1])),
            (GridEdge::Left, 0..1, hsla(vt::theme().palette16[2])),
            (GridEdge::Left, 5..6, hsla(vt::theme().palette16[1])),
            (GridEdge::Right, 0..1, hsla(vt::theme().palette16[2])),
            (GridEdge::Right, 5..6, hsla(vt::theme().palette16[1])),
        ]);
    }

    #[test]
    fn the_scroll_thumb_maps_the_viewport_into_its_track() {
        use super::scrollbar_thumb as thumb;
        // No scrollback: no thumb.
        assert_eq!(thumb(40, 0, 40, 100.0, 4.0), None);
        // Half the scrollable area visible: a half-height thumb at the top.
        assert_eq!(thumb(80, 0, 40, 100.0, 4.0), Some((0.0, 50.0)));
        // At the bottom it reaches the track's end.
        assert_eq!(thumb(80, 40, 40, 100.0, 4.0), Some((50.0, 50.0)));
        // A huge scrollback still leaves a grabbable thumb.
        assert_eq!(thumb(10_000, 0, 40, 100.0, 4.0), Some((0.0, 4.0)));
    }

    #[test]
    fn scrollbar_lane_survives_zero_and_small_padding_without_resizing() {
        use gpui::{point, px, size, Bounds};
        let bounds = Bounds::new(point(px(20.0), px(30.0)), size(px(400.0), px(200.0)));
        for padding in [0.0, 1.0, 2.0, 14.0] {
            for remainder in [0.0, 0.5, 7.0] {
                let origin = bounds.origin + point(px(padding), px(padding));
                let width = px(400.0 - padding * 2.0 - remainder);
                let lane = super::scrollbar_lane(bounds, origin, width, px(160.0));
                assert!(lane.size.width >= px(8.0));
                assert_eq!(lane.origin.x + lane.size.width, px(420.0));
                assert_eq!(lane.origin.y, origin.y);
                assert_eq!(lane.size.height, px(160.0));
            }
        }
    }

    #[test]
    fn track_click_centers_the_thumb_and_preserves_a_thumb_grab() {
        use super::{scrollbar_grab_at as grab, scrollbar_row_at as row_at, scrollbar_thumb as thumb};
        let (top, len) = thumb(1000, 800, 40, 100.0, 4.0).unwrap();
        assert_eq!(grab(top, len, top + 1.0), 1.0);
        let offset = grab(top, len, 50.0);
        assert_eq!(offset, len / 2.0);
        assert_eq!(row_at(1000, 40, 100.0, 4.0, 50.0 - offset), 480);
        assert_eq!(row_at(1000, 40, 100.0, 4.0, -offset), 0);
        assert_eq!(row_at(1000, 40, 100.0, 4.0, 100.0 - offset), 960);
    }

    #[test]
    fn a_scroll_thumb_drag_round_trips_to_a_row() {
        use super::{scrollbar_row_at as row_at, scrollbar_thumb as thumb};
        let (track, min) = (100.0, 4.0);
        // The track's ends are the scrollback's ends.
        assert_eq!(row_at(80, 40, track, min, 0.0), 0);
        assert_eq!(row_at(80, 40, track, min, track), 40);
        // A thumb's painted top reads back as its own offset.
        let (top, _) = thumb(80, 25, 40, track, min).unwrap();
        assert_eq!(row_at(80, 40, track, min, top), 25);
    }

    #[test]
    fn a_file_the_core_refuses_is_named_with_its_reason() {
        use super::{put_answer, refusal_notice};
        assert_eq!(put_answer(br#"{"path":"/tmp/a b.png"}"#, b""), Ok("/tmp/a b.png".to_owned()));
        let big = br#"{"error":{"hint":"see `hc schema`","kind":"invalid_params","message":"too big to send to studio (16 MB at most)"}}"#;
        let why = put_answer(b"", big).unwrap_err();
        assert_eq!(why, "too big to send to studio (16 MB at most)");
        assert_eq!(put_answer(b"", b"no such machine\n"), Err("no such machine".to_owned()));
        assert_eq!(refusal_notice(&[]), None);
        assert_eq!(refusal_notice(&[("clip.mp4".into(), why.clone())]), Some(("Couldn't send clip.mp4".into(), why.clone())));
        let two = refusal_notice(&[("a.mp4".into(), why.clone()), ("b.mov".into(), why.clone())]).unwrap();
        assert_eq!(two.0, "Couldn't send 2 files");
        assert_eq!(two.1, why);
    }

    #[test]
    #[cfg(not(windows))]
    fn a_screenshot_thumbnail_is_staged_where_a_pane_can_read_it() {
        use super::{is_temporary_screenshot, stage_temporary_screenshot};
        let root = std::env::temp_dir().join(format!("herdr-drop-test-{}", std::process::id()));
        let thumbnail = root.join("T/TemporaryItems/NSIRD_screencaptureui_vKTdfp/Screenshot 2026-10-16 at 2.09.54 PM.png");
        std::fs::create_dir_all(thumbnail.parent().unwrap()).unwrap();
        std::fs::write(&thumbnail, b"\x89PNG\r\n\x1a\nrest").unwrap();
        assert!(is_temporary_screenshot(&thumbnail));
        let staged = stage_temporary_screenshot(std::slice::from_ref(&thumbnail)).expect("staged");
        assert_eq!(staged.len(), 1);
        assert!(staged[0].starts_with(std::env::temp_dir().join("herdr-drops")));
        assert_ne!(staged[0], thumbnail);
        assert_eq!(std::fs::read(&staged[0]).unwrap(), b"\x89PNG\r\n\x1a\nrest");
        std::fs::remove_dir_all(&root).ok();
        std::fs::remove_file(&staged[0]).ok();
    }

    #[test]
    #[cfg(not(windows))]
    fn other_drops_are_left_alone() {
        use super::{is_temporary_screenshot, stage_temporary_screenshot};
        // A saved screenshot is readable by the pane's processes.
        assert!(!is_temporary_screenshot(&std::path::PathBuf::from("/Users/me/Desktop/Screenshot.png")));
        // A look-alike directory, the wrong parent, and a relative path.
        assert!(!is_temporary_screenshot(&std::path::PathBuf::from("/T/TemporaryItems/NSIRDx/a.png")));
        assert!(!is_temporary_screenshot(&std::path::PathBuf::from("/T/Items/NSIRD_screencaptureui_x/a.png")));
        assert!(!is_temporary_screenshot(&std::path::PathBuf::from("TemporaryItems/NSIRD_x/a.png")));
        // One file at a time: a multi-file drop keeps its paths.
        let many = vec![std::path::PathBuf::from("/a.png"), std::path::PathBuf::from("/b.png")];
        assert!(stage_temporary_screenshot(&many).is_none());
        // A file that is not an image is not staged either.
        let notes = std::env::temp_dir().join("T/TemporaryItems/NSIRD_x/notes.txt");
        std::fs::create_dir_all(notes.parent().unwrap()).unwrap();
        std::fs::write(&notes, b"hello").unwrap();
        assert!(stage_temporary_screenshot(std::slice::from_ref(&notes)).is_none());
        std::fs::remove_dir_all(notes.parent().unwrap().parent().unwrap()).ok();
    }

    #[test]
    fn copied_files_paste_as_files_not_their_bare_path_text() {
        use gpui::{ClipboardEntry, ClipboardItem, ExternalPaths};
        let shot = std::path::PathBuf::from("/Users/me/Library/Application Support/clip/file-1.png");
        let item = ClipboardItem {
            entries: vec![
                ClipboardEntry::ExternalPaths(ExternalPaths(smallvec::smallvec![shot.clone()])),
                ClipboardItem::new_string(shot.to_string_lossy().into_owned()).entries.remove(0),
            ],
        };
        assert_eq!(super::copied_files(&item), Some(vec![shot]));
        assert_eq!(super::copied_files(&ClipboardItem::new_string("hello".into())), None);
    }

    /// A key as the OS hands it over: "shift-;" with what it typed (":"), as
    /// GPUI reports it on Linux and macOS.
    fn press(spec: &str, typed: Option<&str>) -> KeyDownEvent {
        let mut parts: Vec<&str> = spec.split('-').collect();
        let key = parts.pop().unwrap_or_default();
        let key = if key.is_empty() { "-" } else { key };
        let has = |m: &str| parts.contains(&m);
        KeyDownEvent {
            keystroke: Keystroke {
                modifiers: Modifiers { control: has("ctrl"), alt: has("alt"), shift: has("shift"), platform: has("cmd"), function: false },
                key: key.into(),
                key_char: typed.map(str::to_owned),
                #[cfg(target_os = "macos")]
                unshifted_key: None,
                #[cfg(target_os = "macos")]
                option_side: None,
            },
            is_held: false,
            prefer_character_input: false,
        }
    }

    #[test]
    fn synthetic_keys_follow_the_terminal_keyboard_mode() {
        for (setup, ctrl_b, shift_1, left) in [
            (b"".as_slice(), b"\x02".as_slice(), b"!".as_slice(), b"\x1b[D".as_slice()),
            (b"\x1b[>1u", b"\x1b[98;5u", b"!", b"\x1b[D"),
            (b"\x1b[>9u", b"\x1b[98;5u", b"\x1b[49;2u", b"\x1b[D"),
            (b"\x1b[?1h", b"\x02", b"!", b"\x1bOD"),
        ] {
            let mut vt = Vt::new(20, 3);
            vt.write(setup);
            for (spec, expected) in [("ctrl-b", ctrl_b), ("shift-1", shift_1), ("left", left)] {
                let event = super::synthetic_key(spec).unwrap();
                assert_eq!(super::key_bytes_with_alt_override(&mut vt, &event, true).as_deref(), Some(expected), "{spec}, setup={setup:?}");
            }
        }
        for spec in ["ctrl-frobnicate", "ctrl-b ctrl-b", "b->text", ""] {
            assert!(super::synthetic_key(spec).unwrap_err().contains("unknown terminal key"));
        }
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn synthetic_alt_keys_stay_alt_regardless_of_option_setting() {
        use gpui_macos::OptionAsAlt;
        use super::key_bytes_with_alt_override;
        let _guard = OPTION_AS_ALT_TEST_LOCK.lock().unwrap();
        let event = super::synthetic_key("alt-b").unwrap();
        for option in [OptionAsAlt::Left, OptionAsAlt::Right, OptionAsAlt::Both, OptionAsAlt::None] {
            gpui_macos::set_option_as_alt(Some(option));
            let mut vt = Vt::new(20, 3);
            assert_eq!(key_bytes_with_alt_override(&mut vt, &event, true).unwrap(), b"\x1bb", "{option:?}");
            vt.write(b"\x1b[>1u");
            assert_eq!(key_bytes_with_alt_override(&mut vt, &event, true).unwrap(), b"\x1b[98;3u", "{option:?}");
            if option == OptionAsAlt::None {
                assert_eq!(key_bytes(&mut vt, &press("alt-b", Some("∫"))).unwrap(), "∫".as_bytes());
            }
        }
    }

    #[test]
    fn synthetic_keys_follow_win32_input_mode() {
        let mut vt = Vt::new(20, 3);
        vt.write(b"\x1b[?9001h");
        let enter = super::synthetic_key("shift-enter").unwrap();
        assert_eq!(super::key_bytes_with_alt_override(&mut vt, &enter, true).unwrap(), b"\x1b[13;28;13;1;16;1_\x1b[13;28;13;0;16;1_");
        vt.write(b"\x1b[>1u");
        assert_eq!(super::key_bytes_with_alt_override(&mut vt, &enter, true).unwrap(), b"\x1b[13;2u");
    }

    #[test]
    fn ctrl_v_clipboard_text_follows_platform_paste_convention() {
        let mut vt = Vt::new(20, 3);
        assert_eq!(super::paste_image_fallback(&mut vt, None).unwrap(), b"\x16");
        for bracketed in [false, true] {
            vt.write(if bracketed { b"\x1b[?2004h" } else { b"\x1b[?2004l" });
            let bytes = super::paste_image_fallback(&mut vt, Some("paste-probe")).unwrap();
            let expected = if cfg!(windows) { vt.paste_bytes("paste-probe") } else { vec![0x16] };
            assert_eq!(bytes, expected);
        }
    }

    #[cfg(target_os = "macos")]
    static OPTION_AS_ALT_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    #[cfg(target_os = "macos")]
    fn option_as_alt_encodes_legacy_and_kitty_shortcuts() {
        let _guard = OPTION_AS_ALT_TEST_LOCK.lock().unwrap();
        gpui_macos::set_option_as_alt(Some(gpui_macos::OptionAsAlt::Both));
        let mut vt = Vt::new(20, 3);
        for (key, text, bytes) in [("alt-p", "p", b"\x1bp"), ("alt-e", "e", b"\x1be"), ("alt-b", "b", b"\x1bb")] {
            assert_eq!(key_bytes(&mut vt, &press(key, Some(text))).unwrap(), bytes);
        }
        vt.write(b"\x1b[>1u");
        assert_eq!(key_bytes(&mut vt, &press("alt-e", Some("e"))).unwrap(), b"\x1b[101;3u");
        vt.write(b"\x1b[<u");
        gpui_macos::set_option_as_alt(Some(gpui_macos::OptionAsAlt::None));
        assert_eq!(key_bytes(&mut vt, &press("alt-p", Some("π"))).unwrap(), "π".as_bytes());
        for setup in [b"".as_slice(), b"\x1b[>1u"] {
            let mut vt = Vt::new(20, 3);
            vt.write(setup);
            for (key, text) in [
                ("alt-shift-2", "@"), ("alt-l", "@"), ("alt-5", "["),
                ("alt-6", "]"), ("alt-7", "|"), ("alt-8", "{"),
                ("alt-9", "}"), ("alt-shift-7", "\\"), ("alt-n", "~"),
            ] {
                assert_eq!(key_bytes(&mut vt, &press(key, Some(text))).unwrap(), text.as_bytes(), "{key}, mode={setup:?}");
            }
            assert_eq!(key_bytes(&mut vt, &press("alt-left", None)).unwrap(), b"\x1b[1;3D");
        }
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn option_sides_encode_shortcuts_and_native_text() {
        use gpui::OptionSide;
        use gpui_macos::OptionAsAlt;
        let _guard = OPTION_AS_ALT_TEST_LOCK.lock().unwrap();
        for setting in [OptionAsAlt::Left, OptionAsAlt::Right] {
            gpui_macos::set_option_as_alt(Some(setting));
            for side in [OptionSide::Left, OptionSide::Right, OptionSide::Both] {
                let as_alt = side == OptionSide::Both || matches!((setting, side), (OptionAsAlt::Left, OptionSide::Left) | (OptionAsAlt::Right, OptionSide::Right));
                for kitty in [false, true] {
                    let mut vt = Vt::new(20, 3);
                    if kitty { vt.write(b"\x1b[>1u"); }
                    for native in ["π", "@"] {
                        let mut event = press("alt-p", Some(if as_alt { "p" } else { native }));
                        event.keystroke.option_side = Some(side);
                        let expected = if as_alt {
                            if kitty { b"\x1b[112;3u".as_slice() } else { b"\x1bp".as_slice() }
                        } else { native.as_bytes() };
                        assert_eq!(key_bytes(&mut vt, &event).unwrap(), expected);
                        // Shortcut-prefix replay must retain the original Option side.
                        let mut replay = event.clone();
                        replay.prefer_character_input = true;
                        assert_eq!(key_bytes(&mut vt, &replay).unwrap(), expected);
                    }
                    let mut arrow = press("alt-left", None);
                    arrow.keystroke.option_side = Some(side);
                    assert_eq!(key_bytes(&mut vt, &arrow).unwrap(), b"\x1b[1;3D");
                }
            }
        }
        gpui_macos::set_option_as_alt(Some(OptionAsAlt::None));
    }

    #[test]
    fn replayed_shortcut_prefixes_keep_terminal_encoding() {
        let modes: [(&[u8], &[u8], &[u8]); 6] = [
            (b"", b"\x0b", b"a"),
            (b"\x1b[>1u", b"\x1b[107;5u", b"a"),
            (b"\x1b[>9u", b"\x1b[107;5u", b"\x1b[97u"),
            (b"\x1b[?9001h", b"\x0b", b"a"),
            (b"\x1b[?9001h\x1b[>1u", b"\x1b[107;5u", b"a"),
            (b"\x1b[?9001h\x1b[>9u", b"\x1b[107;5u", b"\x1b[97u"),
        ];
        for (setup, control_k, letter_a) in modes {
            let mut vt = Vt::new(20, 3);
            vt.write(setup);
            // replay_pending_input clones the original keystroke and sets
            // prefer_character_input, even for non-character shortcuts.
            for (spec, text, expected) in [
                ("ctrl-k", None, control_k),
                ("ctrl-k", Some("k"), control_k),
                ("a", Some("a"), letter_a),
            ] {
                let mut replay = press(spec, text);
                replay.prefer_character_input = true;
                assert_eq!(key_bytes(&mut vt, &replay).as_deref(), Some(expected), "{spec}");
            }
        }
    }

    /// Every row is what Ghostty sends for that key in that mode. A change in
    /// how we describe keys to libghostty shows up here, not in someone's
    /// editor.
    #[test]
    fn keys_send_what_ghostty_sends() {
        #[cfg(target_os = "macos")]
        let _guard = OPTION_AS_ALT_TEST_LOCK.lock().unwrap();
        #[cfg(target_os = "macos")]
        gpui_macos::set_option_as_alt(Some(gpui_macos::OptionAsAlt::None));
        // Herdr keeps native Option text on macOS (libghostty's default
        // option-as-alt=false); other platforms prefix an unconsumed Alt.
        const ALT_B: &[u8] = if cfg!(target_os = "macos") { b"b" } else { b"\x1bb" };
        const KITTY_ALT_B: &[u8] = if cfg!(target_os = "macos") { b"b" } else { b"\x1b[98;3u" };
        const KEYS: &[(&str, Option<&str>, &[u8], &[u8], &[u8])] = &[
            // key, typed, plain, kitty disambiguate (>1u, Neovim), kitty report-all (>9u)
            ("a", Some("a"), b"a", b"a", b"\x1b[97u"),
            ("shift-a", Some("A"), b"A", b"A", b"\x1b[97;2u"),
            ("shift-;", Some(":"), b":", b":", b"\x1b[59;2u"),
            ("shift-:", Some(":"), b":", b":", b"\x1b[59;2u"),
            ("shift-1", Some("!"), b"!", b"!", b"\x1b[49;2u"),
            ("space", Some(" "), b" ", b" ", b"\x1b[32u"),
            ("ctrl-c", None, b"\x03", b"\x1b[99;5u", b"\x1b[99;5u"),
            ("ctrl-[", None, b"\x1b", b"\x1b[91;5u", b"\x1b[91;5u"),
            // GPUI strips Shift from punctuation; control text is absent.
            ("ctrl-_", None, b"\x1f", b"\x1b[45;6u", b"\x1b[45;6u"),
            ("ctrl--", None, b"\x1f", b"\x1b[45;5u", b"\x1b[45;5u"),
            // Also accept backends that retain the physical minus and Shift.
            ("ctrl-shift--", None, b"\x1f", b"\x1b[45;6u", b"\x1b[45;6u"),
            ("ctrl-/", None, b"\x1f", b"\x1b[47;5u", b"\x1b[47;5u"),
            ("ctrl-i", None, b"\t", b"\x1b[105;5u", b"\x1b[105;5u"),
            ("ctrl-m", None, b"\r", b"\x1b[109;5u", b"\x1b[109;5u"),
            ("ctrl-]", None, b"\x1d", b"\x1b[93;5u", b"\x1b[93;5u"),
            ("ctrl-\\", None, b"\x1c", b"\x1b[92;5u", b"\x1b[92;5u"),
            ("ctrl-space", None, b"\x00", b"\x1b[32;5u", b"\x1b[32;5u"),
            ("alt-b", Some("b"), ALT_B, KITTY_ALT_B, b"\x1b[98;3u"),
            ("alt-b", Some("∫"), "∫".as_bytes(), "∫".as_bytes(), b"\x1b[98;3u"),
            ("alt-s", Some("\u{df}"), "\u{df}".as_bytes(), "\u{df}".as_bytes(), b"\x1b[115;3u"),
            ("escape", None, b"\x1b", b"\x1b[27u", b"\x1b[27u"),
            ("enter", None, b"\r", b"\r", b"\x1b[13u"),
            ("shift-enter", None, b"\x1b[27;2;13~", b"\x1b[13;2u", b"\x1b[13;2u"),
            ("tab", None, b"\t", b"\t", b"\x1b[9u"),
            ("shift-tab", None, b"\x1b[Z", b"\x1b[9;2u", b"\x1b[9;2u"),
            ("backspace", None, b"\x7f", b"\x7f", b"\x1b[127u"),
            ("up", None, b"\x1b[A", b"\x1b[A", b"\x1b[A"),
            ("ctrl-left", None, b"\x1b[1;5D", b"\x1b[1;5D", b"\x1b[1;5D"),
            ("f1", None, b"\x1bOP", b"\x1b[P", b"\x1b[P"),
            ("f5", None, b"\x1b[15~", b"\x1b[15~", b"\x1b[15~"),
        ];
        let modes: [(&str, &[u8]); 3] = [("plain", b""), ("kitty >1u", b"\x1b[>1u"), ("kitty >9u", b"\x1b[>9u")];
        let mut wrong = Vec::new();
        for (m, (name, setup)) in modes.iter().enumerate() {
            for (spec, typed, plain, dis, all) in KEYS {
                let mut vt = Vt::new(20, 3);
                vt.write(setup);
                let want: &[u8] = [*plain, *dis, *all][m];
                let got = key_bytes(&mut vt, &press(spec, *typed)).unwrap_or_default();
                if got != want {
                    wrong.push(format!("{name:10} {spec:12} sent {:?}, Ghostty sends {:?}", String::from_utf8_lossy(&got), String::from_utf8_lossy(want)));
                }
            }
        }
        assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
    }

    #[test]
    fn minus_control_aliases_respect_modify_other_keys() {
        for (spec, typed, modified) in [
            ("ctrl--", None, b"\x1b[27;5;45~".as_slice()),
            ("ctrl--", Some("-"), b"\x1b[27;5;45~"),
            ("ctrl-_", None, b"\x1b[27;6;95~"),
            ("ctrl-_", Some("_"), b"\x1b[27;6;95~"),
            ("ctrl-shift--", None, b"\x1b[27;6;95~"),
            ("ctrl-shift--", Some("_"), b"\x1b[27;6;95~"),
        ] {
            for (setup, expected) in [
                (b"".as_slice(), b"\x1f".as_slice()),
                (b"\x1b[>4;1m", b"\x1f"),
                (b"\x1b[>4;2m", modified),
                (b"\x1b[>4;2m\x1b[>4;0m", b"\x1f"),
            ] {
                let mut vt = Vt::new(20, 3);
                vt.write(setup);
                assert_eq!(key_bytes(&mut vt, &press(spec, typed)).as_deref(), Some(expected), "{spec}, typed={typed:?}, setup={setup:?}");
            }
        }
    }

    #[test]
    fn control_aliases_respect_modify_other_keys() {
        for (setup, expected) in [
            (b"".as_slice(), [b"\x1b".as_slice(), b"\t", b"\r"]),
            (b"\x1b[>4;2m".as_slice(), [b"\x1b[27;5;91~".as_slice(), b"\x1b[27;5;105~", b"\x1b[27;5;109~"]),
            (b"\x1b[>4;2m\x1b[>4;0m".as_slice(), [b"\x1b".as_slice(), b"\t", b"\r"]),
            (b"\x1b[>4;1m".as_slice(), [b"\x1b".as_slice(), b"\t", b"\r"]),
            (b"\x1b[>1u".as_slice(), [b"\x1b[91;5u".as_slice(), b"\x1b[105;5u", b"\x1b[109;5u"]),
            (b"\x1b[>4;2m\x1b[>1u".as_slice(), [b"\x1b[91;5u".as_slice(), b"\x1b[105;5u", b"\x1b[109;5u"]),
        ] {
            let mut vt = Vt::new(20, 3);
            vt.write(setup);
            for (spec, want) in ["ctrl-[", "ctrl-i", "ctrl-m"].into_iter().zip(expected) {
                assert_eq!(key_bytes(&mut vt, &press(spec, None)).as_deref(), Some(want), "{spec}, setup={setup:?}");
            }
        }
    }

    /// Without Kitty, Windows' ConPTY drops Shift+Enter as Ghostty sends it;
    /// a win32-input-mode request (even split across reads) sends modified
    /// Enter as a native key event instead.
    #[test]
    fn enter_with_a_modifier_goes_as_a_windows_key_event_when_the_program_asks() {
        let mut vt = Vt::new(20, 3);
        let send = |vt: &mut Vt, spec| String::from_utf8(key_bytes(vt, &press(spec, None)).unwrap()).unwrap();
        assert_eq!(send(&mut vt, "shift-enter"), "\x1b[27;2;13~");
        vt.write(b"\x1b[?90");
        vt.write(b"01h");
        assert_eq!(send(&mut vt, "shift-enter"), "\x1b[13;28;13;1;16;1_\x1b[13;28;13;0;16;1_");
        assert_eq!(send(&mut vt, "ctrl-enter"), "\x1b[13;28;10;1;8;1_\x1b[13;28;10;0;8;1_");
        assert_eq!(send(&mut vt, "enter"), "\r");
        vt.write(b"\x1b[?9001l");
        assert_eq!(send(&mut vt, "shift-enter"), "\x1b[27;2;13~");
    }

    #[test]
    fn escape_keeps_the_next_key_separate_in_each_keyboard_mode() {
        for flags in [0, 1, 9] {
            for win32 in [false, true] {
                let mut vt = Vt::new(20, 3);
                if win32 { vt.write(b"\x1b[?9001h"); }
                vt.write(format!("\x1b[>{flags}u").as_bytes());
                let escape: &[u8] = if flags != 0 {
                    b"\x1b[27u".as_slice()
                } else if win32 {
                    b"\x1b[27;1;27;1;0;1_\x1b[27;1;27;0;0;1_"
                } else {
                    b"\x1b"
                };
                for (next, text, expected) in [
                    ("ctrl-c", None, if flags == 0 { b"\x03".as_slice() } else { b"\x1b[99;5u" }),
                    ("ctrl-c", Some("c"), if flags == 0 { b"\x03".as_slice() } else { b"\x1b[99;5u" }),
                    ("a", Some("a"), if flags & 8 == 0 { b"a".as_slice() } else { b"\x1b[97u" }),
                    ("space", Some(" "), if flags & 8 == 0 { b" ".as_slice() } else { b"\x1b[32u" }),
                    ("escape", None, escape),
                ] {
                    assert_eq!(key_bytes(&mut vt, &press("escape", None)).as_deref(), Some(escape), "flags={flags}, win32={win32}");
                    assert_eq!(key_bytes(&mut vt, &press(next, text)).as_deref(), Some(expected), "flags={flags}, win32={win32}, {next}");
                }
                vt.write(b"\x1b[<u");
                let restored = if win32 { b"\x1b[27;1;27;1;0;1_\x1b[27;1;27;0;0;1_".as_slice() } else { b"\x1b" };
                assert_eq!(key_bytes(&mut vt, &press("escape", None)).as_deref(), Some(restored));
                vt.write(b"\x1b[?9001l");
                assert_eq!(key_bytes(&mut vt, &press("escape", None)).unwrap(), b"\x1b");
            }
        }
        let mut vt = Vt::new(20, 3);
        vt.write(b"\x1b[?9001h");
        for (spec, held) in [("shift-escape", 16), ("ctrl-escape", 8), ("alt-escape", 2)] {
            let expected = format!("\x1b[27;1;27;1;{held};1_\x1b[27;1;27;0;{held};1_");
            assert_eq!(key_bytes(&mut vt, &press(spec, None)).unwrap(), expected.as_bytes());
        }
    }

    #[test]
    fn kitty_input_takes_precedence_over_win32() {
        for flags in 1..=31 {
            for win32_first in [false, true] {
                let mut vt = Vt::new(20, 3);
                if win32_first { vt.write(b"\x1b[?9001h"); }
                vt.write(format!("\x1b[>{flags}u").as_bytes());
                if !win32_first { vt.write(b"\x1b[?9001h"); }
                for (spec, expected) in [
                    ("escape", b"\x1b[27u".as_slice()),
                    ("shift-enter", b"\x1b[13;2u".as_slice()),
                    ("ctrl-enter", b"\x1b[13;5u"),
                    ("alt-enter", b"\x1b[13;3u"),
                ] {
                    assert_eq!(key_bytes(&mut vt, &press(spec, None)).as_deref(), Some(expected), "flags={flags}, win32_first={win32_first}, {spec}");
                }
            }
        }
    }

    #[test]
    fn kitty_input_tracks_terminal_mode_changes() {
        let mut vt = Vt::new(20, 3);
        vt.write(b"\x1b[?9001h");
        let win32 = b"\x1b[13;28;13;1;16;1_\x1b[13;28;13;0;16;1_".as_slice();
        let kitty = b"\x1b[13;2u".as_slice();
        for (output, expected) in [
            (b"\x1b[>5u".as_slice(), kitty),
            (b"\x1b[>0u", win32),
            (b"\x1b[<u", kitty),
            (b"\x1b[<u", win32),
            (b"\x1b[=0;1u\x1b[=5;1u\x1b[?9001h", kitty),
            (b"\x1b[?1049h", win32),
            (b"\x1b[?1049l", kitty),
            (b"\x1b[=0;1u", win32),
        ] {
            vt.write(output);
            assert_eq!(key_bytes(&mut vt, &press("shift-enter", None)).as_deref(), Some(expected), "output={output:?}");
        }
    }

    #[test]
    fn programs_are_told_the_cell_in_device_pixels() {
        let cell = gpui::size(gpui::px(8.4), gpui::px(21.5));
        assert_eq!(super::device_cell(cell, 1.0), (8, 22));
        assert_eq!(super::device_cell(cell, 2.0), (17, 43));
        assert_eq!(super::device_cell(gpui::size(gpui::px(0.0), gpui::px(0.0)), 2.0), (1, 1));
        assert_eq!(super::display_update(&mut None, &crate::vt::theme(), (17, 43)).unwrap()["cell"], serde_json::json!([17, 43]));
    }

    #[test]
    fn theme_changes_update_core_facts_without_resizing() {
        use crate::vt::{theme, Rgb};
        let mut theme = theme();
        let cell = (9, 18);
        let mut told = None;
        let first = super::display_update(&mut told, &theme, cell).unwrap();
        assert_eq!(first["cell"], serde_json::json!([9, 18]));
        assert!(super::display_update(&mut told, &theme, cell).is_none());

        for background in [Rgb(255, 255, 255), Rgb(23, 25, 29)] {
            theme.bg = background;
            let update = super::display_update(&mut told, &theme, cell)
                .expect("a theme-only change must reach the core");
            assert_eq!(update["bg"], format!("#{:02x}{:02x}{:02x}", background.0, background.1, background.2));
            assert_eq!(update["cell"], first["cell"]);
            assert!(super::display_update(&mut told, &theme, cell).is_none());
        }

        theme.fg = Rgb(1, 2, 3);
        assert_eq!(super::display_update(&mut told, &theme, cell).unwrap()["fg"], "#010203");
        theme.cursor = Rgb(4, 5, 6);
        assert_eq!(super::display_update(&mut told, &theme, cell).unwrap()["cursor"], "#040506");
        assert_eq!(super::display_update(&mut told, &theme, (17, 43)).unwrap()["cell"], serde_json::json!([17, 43]));
        theme.selection_bg = Rgb(7, 8, 9);
        assert!(super::display_update(&mut told, &theme, (17, 43)).is_none(), "local selection colors are not core display facts");
    }

    #[test]
    fn scroll_takes_exactly_one_of_lines_pages_or_to() {
        assert_eq!(scroll_target(&json!({ "lines": -5 })), Ok(ScrollTarget::Lines(-5)));
        assert_eq!(scroll_target(&json!({ "pages": -0.5 })), Ok(ScrollTarget::Pages(-0.5)));
        assert_eq!(scroll_target(&json!({ "to": "top" })), Ok(ScrollTarget::Top));
        assert_eq!(scroll_target(&json!({ "to": "bottom", "terminal": "t1" })), Ok(ScrollTarget::Bottom));
        assert_eq!(scroll_target(&json!({ "lines": null, "to": "top" })), Ok(ScrollTarget::Top), "null is omitted");
    }

    #[test]
    fn scroll_names_missing_and_repeated_targets() {
        let needs_one = "terminal.scroll needs one of lines, pages, to";
        assert_eq!(scroll_target(&json!({})), Err(needs_one.into()));
        assert_eq!(scroll_target(&json!({ "terminal": "t1", "lines": null })), Err(needs_one.into()));
        assert_eq!(scroll_target(&json!({ "lines": 1, "to": "top" })), Err("terminal.scroll takes one of lines, pages, to, not lines and to".into()));
        assert_eq!(scroll_target(&json!({ "lines": 1, "pages": 1, "to": "top" })), Err("terminal.scroll takes one of lines, pages, to, not lines and pages and to".into()));
    }

    #[test]
    fn scroll_rejects_values_the_target_does_not_take() {
        let error = |args: Value| scroll_target(&args).unwrap_err();
        assert_eq!(error(json!({ "lines": 1.5 })), "terminal.scroll lines is not a whole number: 1.5");
        assert_eq!(error(json!({ "lines": "5" })), "terminal.scroll lines is not a whole number: \"5\"");
        assert_eq!(error(json!({ "pages": "half" })), "terminal.scroll pages is not a finite number: \"half\"");
        assert_eq!(error(json!({ "to": "middle" })), "terminal.scroll to is \"top\" or \"bottom\", not \"middle\"");
        assert_eq!(error(json!({ "to": 5 })), "terminal.scroll to is \"top\" or \"bottom\", not 5");
    }

    #[test]
    fn pages_become_whole_lines_of_the_terminals_rows() {
        assert_eq!(pages_to_lines(1.0, 24), 24);
        assert_eq!(pages_to_lines(-1.0, 24), -24);
        assert_eq!(pages_to_lines(-0.5, 24), -12);
        assert_eq!(pages_to_lines(-0.5, 25), -13, "half of an odd row count rounds away from zero");
        assert_eq!(pages_to_lines(0.02, 24), 0);
    }

    #[gpui::test]
    fn flush_output_clock_notifies_pending_terminals_before_the_33ms_timer(cx: &mut gpui::TestAppContext) {
        use gpui::*;
        use std::cell::Cell;
        use std::rc::Rc;
        use std::time::Duration;

        let terminal = cx.new(|cx| super::TerminalView::attach(crate::hc::offline(), "t1".into(), (40, 5), cx));
        let notifies = Rc::new(Cell::new(0usize));
        let _sub = cx.update(|cx| {
            cx.observe(&terminal, {
                let notifies = notifies.clone();
                move |_, _| {
                    notifies.set(notifies.get() + 1);
                }
            })
        });
        cx.run_until_parked();
        notifies.set(0);

        terminal.update(cx, |terminal, cx| {
            terminal.mark_shown();
            assert!(terminal.ingest([crate::hc::Stream::Data(b"hello output\r\n".to_vec())], cx));
        });
        assert_eq!(notifies.get(), 0, "output clock batches notifications until 33ms elapses");

        cx.update(super::flush_output_clock);
        cx.run_until_parked();
        assert_eq!(notifies.get(), 1, "flushing output clock must notify immediately before 33ms");

        cx.executor().advance_clock(Duration::from_millis(33));
        cx.run_until_parked();
        assert_eq!(notifies.get(), 1, "subsequent 33ms tick must not emit a duplicate notification");
    }

    fn bidi_cell(text: &str) -> crate::vt::Cell {
        crate::vt::Cell { text: text.into(), ..Default::default() }
    }

    fn bidi_texts(cells: &[crate::vt::Cell]) -> Vec<String> {
        cells.iter().map(|c| c.text.clone()).collect()
    }

    #[test]
    fn bidi_row_reverses_pure_hebrew() {
        let row: Vec<_> = "שלום".chars().map(|c| bidi_cell(&c.to_string())).collect();
        let super::BidiRow { cells: out, map, .. } = super::bidi_row(&row).expect("a Hebrew row moves");
        assert_eq!(map, vec![3, 2, 1, 0]);
        assert_eq!(bidi_texts(&out), vec!["ם", "ו", "ל", "ש"]);
    }

    #[test]
    fn bidi_row_keeps_latin_and_digits_left_to_right_around_hebrew() {
        let row: Vec<_> = "abc שלום 12".chars().map(|c| bidi_cell(&c.to_string())).collect();
        let super::BidiRow { cells: out, map, .. } = super::bidi_row(&row).expect("mixed row moves its Hebrew run");
        // The space and the digits after Hebrew resolve to the right-to-left run (UAX#9 N1),
        // so "שלום 12" displays as "12 םולש".
        assert_eq!(map, vec![0, 1, 2, 3, 9, 10, 8, 7, 6, 5, 4]);
        assert_eq!(bidi_texts(&out), vec!["a", "b", "c", " ", "1", "2", " ", "ם", "ו", "ל", "ש"]);
    }

    #[test]
    fn bidi_row_never_moves_box_drawing_cells() {
        let row: Vec<_> = "שלום│ab".chars().map(|c| bidi_cell(&c.to_string())).collect();
        let super::BidiRow { cells: out, map, .. } = super::bidi_row(&row).expect("the Hebrew paragraph moves");
        assert_eq!(map, vec![3, 2, 1, 0, 4, 5, 6], "the box cell keeps its column and the Latin paragraph stays");
        assert_eq!(bidi_texts(&out), vec!["ם", "ו", "ל", "ש", "│", "a", "b"]);
    }

    #[test]
    fn bidi_row_mirrors_brackets_between_right_to_left_letters() {
        let row: Vec<_> = "א(ב)ג".chars().map(|c| bidi_cell(&c.to_string())).collect();
        let super::BidiRow { cells: out, map, .. } = super::bidi_row(&row).expect("a Hebrew row moves");
        assert_eq!(map, vec![4, 3, 2, 1, 0]);
        assert_eq!(bidi_texts(&out), vec!["ג", "(", "ב", ")", "א"], "brackets in a right-to-left run are mirrored");
    }

    #[test]
    fn bidi_row_moves_a_wide_cell_with_its_tail() {
        let mut wide = bidi_cell("（");
        wide.wide = true;
        let row = vec![bidi_cell("א"), wide, bidi_cell(""), bidi_cell("ב")];
        let super::BidiRow { cells: out, map, .. } = super::bidi_row(&row).expect("the right-to-left run moves");
        assert_eq!(map, vec![3, 1, 2, 0], "the wide head and its empty tail move together");
        assert_eq!(bidi_texts(&out), vec!["ב", "（", "", "א"]);
        assert!(out[1].wide, "the head keeps its wide flag");
    }

    #[test]
    fn bidi_row_returns_none_for_ascii_rows() {
        let row: Vec<_> = "abc 123".chars().map(|c| bidi_cell(&c.to_string())).collect();
        assert!(super::bidi_row(&row).is_none());
    }

    fn bidi_cells(text: &str) -> Vec<crate::vt::Cell> {
        text.chars().map(|c| bidi_cell(&c.to_string())).collect()
    }

    #[test]
    fn bidi_shift_x_maps_the_pointer_to_the_logical_cell() {
        // "אבגד" shows as "דגבא": visual column 0 holds logical column 3.
        let row = bidi_cells("אבגד");
        assert_eq!(super::bidi_shift_x(&row, 5.0, 10.0, false), 35.0);
        assert_eq!(super::bidi_shift_x(&row, 35.0, 10.0, false), 5.0);
        // The place inside the cell is kept, up to its last pixel (no clamping needed).
        assert_eq!(super::bidi_shift_x(&row, 9.75, 10.0, false), 39.75);
        assert_eq!(super::bidi_shift_x(&row, 39.75, 10.0, false), 9.75);
    }

    #[test]
    fn bidi_drag_includes_both_rtl_endpoints() {
        let mut vt = crate::vt::Vt::new(30, 1);
        vt.write("SEL: אבגדה וזחטי כלמנס".as_bytes());
        let row = vt.viewport_row(0).unwrap();
        for (step, x) in [(super::Select::Press, 208.0), (super::Select::Drag, 182.0)] {
            let x = super::bidi_shift_x(&row, x, 10.0, true);
            vt.select(step, (x / 10.0) as u16, 0, x, 5.0, 10.0, 10.0);
        }
        assert_eq!(vt.selection_text().as_deref(), Some("בגד"));

        // An RTL cell can keep its column and still have reversed edges.
        let row = bidi_cells("a א b");
        assert_eq!(super::bidi_shift_x(&row, 22.0, 10.0, true), 28.0);
        assert_eq!(super::bidi_shift_x(&row, 30.0, 10.0, true), 30.0);
        assert!(super::bidi_shift_x(&row, 20.0, 10.0, true) < 30.0);
    }

    #[test]
    fn bidi_shift_x_keeps_fractional_width_rtl_edges_in_the_logical_cell() {
        let row = bidi_cells("אבגדהוזחטי");
        let cell_w = 8.4_f32;
        // Visual column 5 holds logical column 4 at this exact pixel boundary.
        let x = super::bidi_shift_x(&row, 42.0, cell_w, true);
        assert_eq!((x / cell_w) as usize, 4);
    }

    #[test]
    fn bidi_shift_x_leaves_other_pointers_alone() {
        assert_eq!(super::bidi_shift_x(&bidi_cells("abcd"), 5.0, 10.0, false), 5.0);
        // Past the last cell of a Hebrew row (padding) nothing maps.
        assert_eq!(super::bidi_shift_x(&bidi_cells("אבגד"), 45.0, 10.0, false), 45.0);
        assert_eq!(super::bidi_shift_x(&bidi_cells("אבגד"), -1.0, 10.0, false), -1.0);
    }

    /// Lays out `input` (one cell per char) and returns the visual text, after
    /// checking the map is a permutation of the columns.
    fn bidi_visual(input: &str) -> String {
        let row = bidi_cells(input);
        match super::bidi_row(&row) {
            Some(super::BidiRow { cells: out, map, .. }) => {
                let mut sorted = map.clone();
                sorted.sort_unstable();
                assert!(sorted.iter().enumerate().all(|(i, &v)| i == v), "{input}: map is a permutation");
                bidi_texts(&out).concat()
            }
            None => input.to_string(),
        }
    }

    #[test]
    fn bidi_row_numbers_and_mixed_runs_follow_uax9() {
        assert_eq!(bidi_visual("abc אבג 123"), "abc 123 גבא");
        assert_eq!(bidi_visual("abc שלום 123 עולם xyz"), "abc םלוע 123 םולש xyz");
        assert_eq!(bidi_visual("קובץ config.toml לא נמצא"), "ץבוק config.toml אצמנ אל");
        assert_eq!(bidi_visual("אב 12"), "12 בא");
        assert_eq!(bidi_visual("שלום     "), "םולש     ");
        assert_eq!(bidi_visual("א 12 ב"), "ב 12 א");
        assert_eq!(bidi_visual("س ١٢"), "١٢ س");
    }

    #[test]
    fn bidi_row_keeps_combining_marks_on_their_base_cell() {
        let row: Vec<_> = ["a", " ", "שָׁ", "לוֹ", "ם"].iter().map(|t| bidi_cell(t)).collect();
        let super::BidiRow { cells: out, .. } = super::bidi_row(&row).expect("hebrew moves");
        assert_eq!(bidi_texts(&out), vec!["a", " ", "ם", "לוֹ", "שָׁ"]);
        let row: Vec<_> = ["x", " ", "بِ", "سْ", "م"].iter().map(|t| bidi_cell(t)).collect();
        let super::BidiRow { cells: out, .. } = super::bidi_row(&row).expect("arabic moves");
        assert_eq!(bidi_texts(&out), vec!["x", " ", "م", "سْ", "بِ"]);
    }

    #[test]
    fn bidi_row_wide_graphemes_keep_head_then_tail() {
        let mut emoji = bidi_cell("😀");
        emoji.wide = true;
        let row = vec![bidi_cell("א"), emoji, bidi_cell(""), bidi_cell("ב")];
        let super::BidiRow { cells: out, map, .. } = super::bidi_row(&row).expect("reordered");
        assert_eq!(bidi_texts(&out), vec!["ב", "😀", "", "א"]);
        assert_eq!(map, vec![3, 1, 2, 0]);

        let mut cjk = bidi_cell("中");
        cjk.wide = true;
        let row = vec![cjk, bidi_cell(""), bidi_cell(" "), bidi_cell("א"), bidi_cell("ב")];
        let super::BidiRow { cells: out, .. } = super::bidi_row(&row).expect("reordered");
        assert_eq!(bidi_texts(&out), vec!["中", "", " ", "ב", "א"]);
    }

    #[test]
    fn bidi_row_mirrors_more_brackets_and_splits_at_box_frames() {
        assert_eq!(bidi_visual("(שלום)"), "(םולש)");
        assert_eq!(bidi_visual("א (ב) ג"), "ג (ב) א");
        assert_eq!(bidi_visual("א «ב» ג"), "ג «ב» א");
        assert_eq!(bidi_visual("│ שלום │ עולם │"), "│ םולש │ םלוע │");
        assert_eq!(bidi_visual("─אב─גד─"), "─בא─דג─");
    }

    #[test]
    fn bidi_row_leaves_rows_without_rtl_text_untouched() {
        for input in ["abc 123 xyz", "中文 テスト", "┌──┐ │ab│ └──┘", "café ñ"] {
            assert!(super::bidi_row(&bidi_cells(input)).is_none(), "{input}");
        }
    }

    #[test]
    fn bidi_row_explicit_formatting_characters_follow_uax9() {
        assert_eq!(bidi_visual("x\u{202E}ab\u{202C}y"), "x\u{202E}\u{202C}bay");
        assert_eq!(bidi_visual("a \u{2067}אב\u{2069} c"), "a \u{2067}בא\u{2069} c");
        assert_eq!(bidi_visual("ab\u{200F}cd"), "ab\u{200F}cd");
    }

    #[test]
    fn bidi_row_keeps_a_leading_orphan_tail_cell() {
        let row = vec![bidi_cell(""), bidi_cell("א"), bidi_cell("ב")];
        let super::BidiRow { cells: out, .. } = super::bidi_row(&row).expect("reordered");
        assert_eq!(bidi_texts(&out), vec!["", "ב", "א"]);
    }

    #[test]
    fn bidi_shift_x_keeps_a_wide_cell_whole() {
        let mut wide = bidi_cell("（");
        wide.wide = true;
        let row = vec![bidi_cell("א"), wide, bidi_cell(""), bidi_cell("ב")];
        // Visual order is ב, wide head, wide tail, א: the tail stays right of its head.
        assert_eq!(super::bidi_shift_x(&row, 15.0, 10.0, false), 15.0, "the wide head");
        assert_eq!(super::bidi_shift_x(&row, 25.0, 10.0, false), 25.0, "the wide tail");
        assert_eq!(super::bidi_shift_x(&row, 5.0, 10.0, false), 35.0);
        assert_eq!(super::bidi_shift_x(&row, 35.0, 10.0, false), 5.0);
    }

    #[test]
    fn bidi_visual_runs_follow_a_logical_range() {
        let row = bidi_cells("abc שלום 12");
        let super::BidiRow { map, .. } = super::bidi_row(&row).unwrap();
        // Logical 4..=7 ("שלום") shows reversed in one run; logical 3..=5 splits around it.
        assert_eq!(super::bidi_visual_runs(&map, 4, 7), vec![(7, 10)]);
        assert_eq!(super::bidi_visual_runs(&map, 3, 5), vec![(3, 3), (9, 10)]);
    }

    #[test]
    fn bidi_shaping_order_puts_arabic_letters_in_reading_order() {
        let row = bidi_cells("سلام");
        let super::BidiRow { cells: visual, map, .. } = super::bidi_row(&row).unwrap();
        // The cells show reversed; the shaper still gets the word as typed, so letters join.
        let order = super::bidi_shaping_order(&visual, 0..4, Some(&map));
        assert_eq!(order, vec![3, 2, 1, 0]);
        let shaped: String = order.iter().map(|&i| visual[i].text.as_str()).collect();
        assert_eq!(shaped, "سلام");
    }

    #[test]
    fn bidi_shaping_order_stops_at_neutral_and_left_to_right_cells() {
        let row = bidi_cells("سلام (دنیا) ab");
        let super::BidiRow { cells: visual, map, .. } = super::bidi_row(&row).unwrap();
        let order = super::bidi_shaping_order(&visual, 0..visual.len(), Some(&map));
        let shaped: String = order.iter().map(|&i| visual[i].text.as_str()).collect();
        // The brackets keep the visual order (and their mirrored form); only letter stretches turn.
        assert!(shaped.contains("سلام"), "{shaped}");
        assert!(shaped.contains("دنیا"), "{shaped}");
        assert_eq!(order.len(), visual.len());
        let mut sorted = order.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, (0..visual.len()).collect::<Vec<_>>(), "every cell goes to the shaper once");
        assert_eq!(super::bidi_shaping_order(&visual, 2..4, None), vec![2, 3]);
    }

    #[test]
    fn bidi_viewport_row_reads_cells_for_the_pointer_map() {
        let mut vt = crate::vt::Vt::new(10, 2);
        vt.write("\r\nאבגד".as_bytes());
        let row = vt.viewport_row(1).expect("row 1 exists");
        assert_eq!(row.len(), 10);
        assert_eq!(bidi_texts(&row[..4]), vec!["א", "ב", "ג", "ד"]);
        assert_eq!(super::bidi_shift_x(&row, 5.0, 10.0, false), 35.0, "column 0 of the bottom row is logical column 3");
        assert_eq!(super::bidi_shift_x(&vt.viewport_row(0).unwrap(), 5.0, 10.0, false), 5.0, "a blank row is unchanged");
        assert!(vt.viewport_row(2).is_none());
    }
}
