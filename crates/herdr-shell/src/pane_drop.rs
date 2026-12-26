//! HERDR: places a mod offers for a dragged pane.
//!
//! A mod marks an element with `.pane_drop(...)`. The host owns the drag, its
//! highlight and the move. This only answers which marked element the pointer
//! was over at the last mouse move.

use gpui::{Bounds, Pixels, WindowId};
use serde::Deserialize;
use std::{cell::RefCell, rc::Rc};

/// What a mod asks for a pane dropped on its element.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct PaneDrop {
    /// The space the pane's new tab goes to. None: the pane's own space.
    pub space: Option<String>,
}

thread_local! {
    static UNDER: RefCell<Option<(WindowId, Rc<PaneDrop>, Bounds<Pixels>)>> = const { RefCell::new(None) };
}

/// The marked element under the pointer in `window` as of the last mouse
/// move, and the part of the window it covers. Of nested ones, the innermost.
pub fn pane_drop_under(window: WindowId) -> Option<(Rc<PaneDrop>, Bounds<Pixels>)> {
    UNDER.with_borrow(|under| under.as_ref().filter(|(w, ..)| *w == window).map(|(_, target, bounds)| (target.clone(), *bounds)))
}

/// Forgets it. The host calls this from its capture handler for a mouse
/// move, which runs before the marked elements see that move, so an element
/// that is gone or no longer under the pointer never lingers.
pub fn forget_pane_drop() {
    UNDER.set(None);
}

/// A marked element saw the pointer move over it. Elements see a move in paint order, so the last one to say so is on top.
pub(crate) fn pointer_over(window: WindowId, target: Rc<PaneDrop>, bounds: Bounds<Pixels>) {
    UNDER.set(Some((window, target, bounds)));
}
