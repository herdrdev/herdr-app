//! A native `WKWebView` overlaid on the GPUI content view (macOS).
//!
//! GPUI renders everything into one Metal-backed `NSView` (`GPUIView`) inside
//! the window's `contentView`. A real web page can't be drawn by GPUI or a mod,
//! so we add a `WKWebView` as a sibling subview *above* that Metal view and move
//! it to the pane's rect every frame. The pane's rect is already captured each
//! paint into `AppWindow::bounds` by the `canvas(...)` element in `window.rs`;
//! this module only owns the native view and keeps its frame in sync.
//!
//! Phase 1 scope: create one web view, load a URL, track a rect, hide/show,
//! tear down. One `WebView` per web pane comes in Phase 2.
//!
//! Written against objc2 0.6 / objc2-app-kit 0.3 / objc2-web-kit 0.3.
//! Everything here must run on the main thread.

use gpui::{Bounds, Pixels, Window};
use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSResponder, NSView, NSWindow};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString, NSURL, NSURLRequest};
use objc2_web_kit::{WKWebView, WKWebViewConfiguration};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

/// A native web view pinned over the GPUI content view. Dropping it removes the
/// view from the window.
pub struct WebView {
    webview: Retained<WKWebView>,
    /// The window's content view, for flipping GPUI's top-left rect into
    /// AppKit's bottom-left coordinates.
    content: Retained<NSView>,
    /// GPUI's own view and its window: where the keyboard goes back to when the
    /// page that had it is hidden or closed (`return_keyboard`).
    gpui_view: Retained<NSView>,
    window: Retained<NSWindow>,
    /// Last rect we applied, to skip redundant `setFrame:` churn each paint.
    last: Option<Bounds<Pixels>>,
}

impl WebView {
    /// Create a web view as a subview of `window`'s content view and load `url`.
    /// Returns `None` if the window's native view, window, or content view is
    /// unavailable, or we're off the main thread.
    pub fn new(window: &Window, url: &str) -> Option<Self> {
        let mtm = MainThreadMarker::new()?;

        // GPUI's native handle points at the GPUIView NSView, not the NSWindow.
        // Disambiguate to the `HasWindowHandle` trait method: GPUI's inherent
        // `window_handle()` returns an unrelated `AnyWindowHandle`.
        let raw = HasWindowHandle::window_handle(window).ok()?;
        let RawWindowHandle::AppKit(handle) = raw.as_raw() else {
            return None;
        };
        // SAFETY: GPUI keeps the GPUIView alive for the window's lifetime; we
        // retain it to reach its window and content view, and to hand the
        // keyboard back to it.
        let gpui_view: Retained<NSView> =
            unsafe { Retained::retain(handle.ns_view.as_ptr().cast())? };
        let window: Retained<NSWindow> = gpui_view.window()?;
        let content: Retained<NSView> = window.contentView()?;

        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(0.0, 0.0));
        // SAFETY: main thread; standard WKWebView construction.
        let webview = unsafe {
            let config = WKWebViewConfiguration::new(mtm);
            WKWebView::initWithFrame_configuration(WKWebView::alloc(mtm), frame, &config)
        };
        // Start hidden; the first `sync` reveals it at the real rect.
        webview.setHidden(true);
        content.addSubview(&webview);

        let view = WebView { webview, content, gpui_view, window, last: None };
        view.load(url);
        Some(view)
    }

    /// Navigate to `url`.
    pub fn load(&self, url: &str) {
        let s = NSString::from_str(url);
        // SAFETY: main thread; URL may be rejected (returns None) for bad input.
        unsafe {
            if let Some(nsurl) = NSURL::URLWithString(&s) {
                let req = NSURLRequest::requestWithURL(&nsurl);
                let _ = self.webview.loadRequest(&req);
            }
        }
    }

    /// Place the view at `bounds` (GPUI logical pixels, top-left origin) and show
    /// it. Call every paint with the pane's captured rect.
    pub fn sync(&mut self, bounds: Bounds<Pixels>) {
        if self.last == Some(bounds) {
            self.webview.setHidden(false);
            return;
        }
        let x = f64::from(bounds.origin.x);
        let y = f64::from(bounds.origin.y);
        let w = f64::from(bounds.size.width);
        let h = f64::from(bounds.size.height);
        // AppKit's content view is not flipped: y grows upward from the bottom.
        let content_h = self.content.frame().size.height;
        let frame = NSRect::new(NSPoint::new(x, content_h - (y + h)), NSSize::new(w, h));
        self.webview.setFrame(frame);
        self.webview.setHidden(false);
        self.last = Some(bounds);
    }

    /// Hide the view without destroying it (pane zoomed away, tab not shown).
    pub fn hide(&mut self) {
        if !self.webview.isHidden() {
            self.webview.setHidden(true);
            self.return_keyboard();
        }
        self.last = None;
    }

    /// Gives the keyboard back to GPUI's view when the page had it.
    ///
    /// A click in the page makes the web view first responder. When that view is
    /// hidden or removed, AppKit leaves first responder with the window itself,
    /// not GPUI's view. Plain keys still reach GPUI through the window, but
    /// composed text (Korean, Japanese, Chinese input) only goes to the first
    /// responder, so it stops reaching terminals.
    fn return_keyboard(&self) {
        let window: &NSResponder = &self.window;
        let stranded = match self.window.firstResponder() {
            None => true,
            Some(responder) => {
                std::ptr::eq::<NSResponder>(&*responder, window)
                    || responder.downcast_ref::<NSView>().is_some_and(|view| view.isDescendantOf(&self.webview))
            }
        };
        if stranded {
            let gpui_view: &NSResponder = &self.gpui_view;
            self.window.makeFirstResponder(Some(gpui_view));
        }
    }
}

impl Drop for WebView {
    fn drop(&mut self) {
        // Main thread; removing a subview is safe even if already gone.
        self.webview.removeFromSuperview();
        self.return_keyboard();
    }
}
