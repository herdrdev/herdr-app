//! The badge on the app's icon (the Dock on macOS), which mods set with
//! `setBadge`: only the app's own process can draw it. Other platforms keep
//! no badge for now; the call is accepted and does nothing there.

use std::cell::{Cell, RefCell};

thread_local! {
    static SHOWN: RefCell<Option<String>> = const { RefCell::new(None) };
    /// Whether the badge shows the needs-you count (the `badge` setting is on).
    static COUNTING: Cell<bool> = const { Cell::new(false) };
}

/// The `badge` setting: `Some(n)` shows how many agents need the person (none:
/// no badge); `None` (setting off) clears it only if the count put it there,
/// so a mod's `setBadge` is left alone. Runs on the UI thread.
pub fn needs_you(count: Option<usize>) {
    match count {
        Some(n) => {
            COUNTING.set(true);
            set((n > 0).then(|| n.to_string()).as_deref());
        }
        None => {
            if COUNTING.replace(false) {
                set(None);
            }
        }
    }
}

/// Shows `text` on the app icon; `None` or blank clears it. Runs on the UI thread.
pub fn set(text: Option<&str>) {
    let text = text.map(str::trim).filter(|t| !t.is_empty()).map(str::to_owned);
    let changed = SHOWN.with_borrow_mut(|shown| {
        if *shown == text {
            return false;
        }
        shown.clone_from(&text);
        true
    });
    if changed {
        platform::set(text.as_deref());
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSApplication;
    use objc2_foundation::NSString;

    pub fn set(text: Option<&str>) {
        let Some(mtm) = MainThreadMarker::new() else {
            tracing::warn!("setBadge off the main thread");
            return;
        };
        let tile = NSApplication::sharedApplication(mtm).dockTile();
        tile.setBadgeLabel(text.map(NSString::from_str).as_deref());
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    pub fn set(_text: Option<&str>) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown() -> Option<String> {
        SHOWN.with_borrow(Clone::clone)
    }

    #[test]
    fn the_count_owns_the_badge_only_while_on() {
        needs_you(Some(2));
        assert_eq!(shown().as_deref(), Some("2"));
        needs_you(Some(0));
        assert_eq!(shown(), None, "nothing needs you: no badge");
        needs_you(Some(1));
        needs_you(None);
        assert_eq!(shown(), None, "turning it off clears the count");
        set(Some("mod"));
        needs_you(None);
        assert_eq!(shown().as_deref(), Some("mod"), "off leaves a mod's badge alone");
        set(None);
    }
}
