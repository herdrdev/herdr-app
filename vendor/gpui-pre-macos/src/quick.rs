// HERDR: Herdr's quick terminal. A system-wide key (Carbon hot keys need no
// Accessibility permission) and the window as a drop-down panel. Call these
// from a foreground task, never inside a window update: a frame change or
// makeKey re-enters GPUI.

use objc2::{
    class, msg_send,
    runtime::{AnyObject, Bool},
    sel,
};
use objc2_foundation::{NSEdgeInsets, NSInteger, NSOperatingSystemVersion, NSPoint, NSRect, NSSize};
use raw_window_handle as rwh;
use std::{cell::Cell, ffi::c_void, ptr::null_mut};

type Id = *mut AnyObject;
const NIL: Id = null_mut();

/// NSWindowStyleMaskNonactivatingPanel alone: no border, and showing it leaves
/// the frontmost app frontmost, so hiding it gives that app the keys back.
const NONACTIVATING_BORDERLESS: u64 = 1 << 7;
/// NSWindowStyleMaskResizable: its edges drag to resize, even without a border.
const RESIZABLE: u64 = 1 << 3;
/// The smallest share of the screen it can be dragged to (settings.rs checks 0.1..1).
const MIN_SHARE: f64 = 0.1;
/// NSPopUpMenuWindowLevel: above the menu bar and the Dock, and the only level AppKit lets slide in from off screen.
/// It also covers Spotlight and input method popups, so a panel that's down and not full screen drops to `FLOATING`, like Ghostty's quick terminal.
const POP_UP: NSInteger = 101;
/// NSFloatingWindowLevel: above other apps' windows, below Spotlight.
const FLOATING: NSInteger = 3;

/// NSEventMaskLeftMouseDown | NSEventMaskRightMouseDown | NSEventMaskOtherMouseDown.
const MOUSE_DOWNS: u64 = (1 << 1) | (1 << 3) | (1 << 25);

thread_local! {
    /// How long the panel slides, in seconds.
    static SLIDE: Cell<f64> = const { Cell::new(0.15) };
    /// Bumped by every show and hide, so a slide that ended after the next one began leaves the level alone.
    static MOVES: Cell<u64> = const { Cell::new(0) };
    /// The panel a click in another app puts away, and whether it slides; None: clicks elsewhere leave it.
    static ELSEWHERE: Cell<Option<(QuickPanel, bool)>> = const { Cell::new(None) };
    static WATCHING_CLICKS: Cell<bool> = const { Cell::new(false) };
}

type OSStatus = i32;
type EventRef = *mut c_void;
type EventHandlerUPP = extern "C" fn(*mut c_void, EventRef, *mut c_void) -> OSStatus;

#[repr(C)]
struct EventTypeSpec {
    event_class: u32,
    event_kind: u32,
}

#[repr(C)]
struct EventHotKeyID {
    signature: u32,
    id: u32,
}

const EVENT_CLASS_KEYBOARD: u32 = u32::from_be_bytes(*b"keyb");
const EVENT_HOT_KEY_PRESSED: u32 = 5;
const HOT_KEY_EXISTS: OSStatus = -9878;

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn GetApplicationEventTarget() -> *mut c_void;
    fn InstallEventHandler(
        target: *mut c_void,
        handler: EventHandlerUPP,
        num_types: u32,
        list: *const EventTypeSpec,
        user_data: *mut c_void,
        out_ref: *mut *mut c_void,
    ) -> OSStatus;
    fn RegisterEventHotKey(
        key_code: u32,
        modifiers: u32,
        id: EventHotKeyID,
        target: *mut c_void,
        options: u32,
        out_ref: *mut *mut c_void,
    ) -> OSStatus;
    fn UnregisterEventHotKey(hot_key: *mut c_void) -> OSStatus;
}

thread_local! {
    static HOT_KEY: Cell<*mut c_void> = const { Cell::new(null_mut()) };
    static ON_PRESS: Cell<Option<fn()>> = const { Cell::new(None) };
}

extern "C" fn pressed(_: *mut c_void, _: EventRef, _: *mut c_void) -> OSStatus {
    if let Some(on_press) = ON_PRESS.get() {
        on_press();
    }
    0
}

/// Registers the one system-wide key (a virtual key code and Carbon modifier
/// bits) in place of the last; `None` removes it.
pub fn set_hotkey(key: Option<(u32, u32)>, on_press: fn()) -> Result<(), String> {
    unsafe {
        let old = HOT_KEY.replace(null_mut());
        if !old.is_null() {
            UnregisterEventHotKey(old);
        }
        let Some((code, modifiers)) = key else {
            return Ok(());
        };
        if ON_PRESS.replace(Some(on_press)).is_none() {
            let spec = EventTypeSpec { event_class: EVENT_CLASS_KEYBOARD, event_kind: EVENT_HOT_KEY_PRESSED };
            let status = InstallEventHandler(GetApplicationEventTarget(), pressed, 1, &spec, null_mut(), null_mut());
            if status != 0 {
                ON_PRESS.set(None);
                return Err(format!("cannot listen for the key (error {status})"));
            }
        }
        let id = EventHotKeyID { signature: u32::from_be_bytes(*b"hrdr"), id: 1 };
        let mut hot_key = null_mut();
        match RegisterEventHotKey(code, modifiers, id, GetApplicationEventTarget(), 0, &mut hot_key) {
            0 => {
                HOT_KEY.set(hot_key);
                Ok(())
            }
            HOT_KEY_EXISTS => Err("another app already uses this key".into()),
            status => Err(format!("cannot use this key (error {status})")),
        }
    }
}

/// What `listen` reports from every app: the modifier flags after a modifier went down or up, or that a key was pressed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Input {
    Modifiers(u64),
    Key,
}

type CGEventTapCallBack = extern "C" fn(*mut c_void, u32, *mut c_void, *mut c_void) -> *mut c_void;

const KEY_DOWN: u32 = 10;
const FLAGS_CHANGED: u32 = 12;
const TAP_DISABLED_BY_TIMEOUT: u32 = 0xFFFF_FFFE;
const TAP_DISABLED_BY_USER_INPUT: u32 = 0xFFFF_FFFF;

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventTapCreate(tap: u32, place: u32, options: u32, mask: u64, callback: CGEventTapCallBack, user_info: *mut c_void) -> *mut c_void;
    fn CGEventTapEnable(tap: *mut c_void, enable: bool);
    fn CGEventGetFlags(event: *mut c_void) -> u64;
    fn CGRequestListenEventAccess() -> bool;
    fn CGPreflightListenEventAccess() -> bool;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFRunLoopCommonModes: *const c_void;
    fn CFMachPortCreateRunLoopSource(allocator: *const c_void, port: *mut c_void, order: isize) -> *mut c_void;
    fn CFMachPortInvalidate(port: *mut c_void);
    fn CFRunLoopGetMain() -> *mut c_void;
    fn CFRunLoopAddSource(run_loop: *mut c_void, source: *mut c_void, mode: *const c_void);
    fn CFRunLoopRemoveSource(run_loop: *mut c_void, source: *mut c_void, mode: *const c_void);
    fn CFRelease(cf: *const c_void);
}

thread_local! {
    static TAP: Cell<(*mut c_void, *mut c_void)> = const { Cell::new((null_mut(), null_mut())) };
    static ON_INPUT: Cell<Option<fn(Input)>> = const { Cell::new(None) };
}

extern "C" fn tapped(_: *mut c_void, kind: u32, event: *mut c_void, _: *mut c_void) -> *mut c_void {
    let input = match kind {
        FLAGS_CHANGED => Input::Modifiers(unsafe { CGEventGetFlags(event) }),
        KEY_DOWN => Input::Key,
        // macOS switches a slow tap off; switch it back on.
        TAP_DISABLED_BY_TIMEOUT | TAP_DISABLED_BY_USER_INPUT => {
            let (tap, _) = TAP.get();
            if !tap.is_null() {
                unsafe { CGEventTapEnable(tap, true) };
            }
            return event;
        }
        _ => return event,
    };
    if let Some(on_input) = ON_INPUT.get() {
        on_input(input);
    }
    event
}

/// Watches modifier and key presses in every app, without changing them, on the main run loop; `None` stops.
/// Seeing other apps' keys takes the Input Monitoring permission: without it this asks macOS to list Herdr there.
pub fn listen(on_input: Option<fn(Input)>) -> Result<(), String> {
    unsafe {
        let (tap, source) = TAP.replace((null_mut(), null_mut()));
        if !tap.is_null() {
            CGEventTapEnable(tap, false);
            CFRunLoopRemoveSource(CFRunLoopGetMain(), source, kCFRunLoopCommonModes);
            CFMachPortInvalidate(tap);
            CFRelease(source);
            CFRelease(tap);
        }
        ON_INPUT.set(on_input);
        if on_input.is_none() {
            return Ok(());
        }
        // Without the grant (an ad-hoc signed rebuild voids it while its checkbox stays on) the tap still opens but only sees Herdr's own keys.
        if !CGPreflightListenEventAccess() {
            CGRequestListenEventAccess();
            return Err("allow Herdr in System Settings > Privacy & Security > Input Monitoring (remove and add it again after a rebuild), then reopen Herdr".into());
        }
        // The session tap, at its head, listening only.
        let mask = (1 << KEY_DOWN) | (1 << FLAGS_CHANGED);
        let tap = CGEventTapCreate(1, 0, 1, mask, tapped, null_mut());
        if tap.is_null() {
            CGRequestListenEventAccess();
            return Err("allow Herdr in System Settings > Privacy & Security > Input Monitoring, then reopen Herdr".into());
        }
        let source = CFMachPortCreateRunLoopSource(std::ptr::null(), tap, 0);
        CFRunLoopAddSource(CFRunLoopGetMain(), source, kCFRunLoopCommonModes);
        TAP.set((tap, source));
        Ok(())
    }
}

/// The window as a drop-down: opened as a `WindowKind::PopUp`, a nonactivating
/// NSPanel on every Space, also over full screen apps.
#[derive(Clone, Copy)]
pub struct QuickPanel {
    window: Id,
    view: Id,
}

impl QuickPanel {
    pub fn new(window: &gpui::Window) -> Option<Self> {
        let handle = rwh::HasWindowHandle::window_handle(window).ok()?;
        let rwh::RawWindowHandle::AppKit(h) = handle.as_raw() else {
            return None;
        };
        let view = h.ns_view.as_ptr() as Id;
        let window: Id = unsafe { msg_send![view, window] };
        (!window.is_null()).then_some(QuickPanel { window, view })
    }

    /// No border, can't be dragged, and stays up when Herdr isn't the active app.
    /// Its edges resize it; `fit` keeps that to the height.
    pub fn style(self) {
        unsafe {
            let () = msg_send![self.window, setStyleMask: NONACTIVATING_BORDERLESS | RESIZABLE];
            let () = msg_send![self.window, setHidesOnDeactivate: Bool::NO];
            let () = msg_send![self.window, setMovable: Bool::NO];
            let _: Bool = msg_send![self.window, makeFirstResponder: self.view];
        }
    }

    /// Stays out of the app's hiding (Cmd-H), so showing it doesn't unhide
    /// Herdr's other windows: for a panel beside the main window.
    pub fn apart_from_app(self) {
        unsafe {
            let () = msg_send![self.window, setCanHide: Bool::NO];
        }
    }

    /// How far, in px, the window server blurs the desktop behind a blurred
    /// window (macOS 26 and later; earlier, the system's blur view stays).
    pub fn blur(self, radius: i64) {
        if !crate::window::is_macos_version_at_least(NSOperatingSystemVersion { majorVersion: 26, minorVersion: 0, patchVersion: 0 }) {
            return;
        }
        unsafe {
            let number: NSInteger = msg_send![self.window, windowNumber];
            CGSSetWindowBackgroundBlurRadius(CGSMainConnectionID(), number, radius);
        }
    }

    /// On screen.
    pub fn shown(self) -> bool {
        unsafe {
            let visible: Bool = msg_send![self.window, isVisible];
            visible.as_bool()
        }
    }

    /// On screen and taking the keys.
    pub fn shown_and_key(self) -> bool {
        unsafe {
            let visible: Bool = msg_send![self.window, isVisible];
            let key: Bool = msg_send![self.window, isKeyWindow];
            visible.as_bool() && key.as_bool()
        }
    }

    /// Drops down from the top of the screen under the pointer, `height` of
    /// it tall, and takes the keys. `full`: the whole screen, over the menu
    /// bar and the Dock (a pop-up panel sits above both). `animate`: slides
    /// down, else just appears.
    pub fn show(self, height: f64, full: bool, animate: bool) {
        unsafe {
            let app: Id = msg_send![class!(NSApplication), sharedApplication];
            let () = msg_send![class!(NSObject), cancelPreviousPerformRequestsWithTarget: self.window, selector: sel!(orderOut:), object: NIL];
            let () = msg_send![class!(NSObject), cancelPreviousPerformRequestsWithTarget: self.window, selector: sel!(makeKeyAndOrderFront:), object: NIL];
            let () = msg_send![class!(NSObject), cancelPreviousPerformRequestsWithTarget: app, selector: sel!(hide:), object: NIL];
            let can_hide: Bool = msg_send![self.window, canHide];
            if can_hide.as_bool() {
                let () = msg_send![app, unhideWithoutActivation];
            }
            let to = self.fit(screen_under_pointer(full), height, full);
            let h = to.size.height;
            let visible: Bool = msg_send![self.window, isVisible];
            let settled = if full { POP_UP } else { FLOATING };
            if !animate {
                MOVES.with(|m| m.set(m.get() + 1));
                let () = msg_send![self.window, setAlphaValue: 1.0f64];
                let () = msg_send![self.window, setLevel: settled];
                let () = msg_send![self.window, setFrame: to, display: Bool::YES];
            } else if !visible.as_bool() {
                // Only a pop-up level may sit above the screen's top; at `FLOATING` AppKit
                // would pull it back on screen, and it would flash there before sliding.
                let () = msg_send![self.window, setLevel: POP_UP];
                // A point still on the screen: off every screen, AppKit doesn't animate it.
                let above = NSRect::new(NSPoint::new(to.origin.x, to.origin.y + h - 1.0), to.size);
                let () = msg_send![self.window, setFrame: above, display: Bool::NO];
                let () = msg_send![self.window, setAlphaValue: 0.0f64];
            }
            let _: Bool = msg_send![self.window, makeFirstResponder: self.view];
            if animate {
                // Sliding before it's on screen, then ordered in on the next turn of the
                // run loop (as Ghostty does): its first frame is the slide's, not the end's.
                slide(self.window, to, 1.0, Some(settled));
                let () = msg_send![self.window, performSelector: sel!(makeKeyAndOrderFront:), withObject: NIL, afterDelay: 0.0f64];
            } else {
                let () = msg_send![self.window, makeKeyAndOrderFront: NIL];
            }
        }
    }

    /// The frame at the top of `area`, `height` of it tall (all of it when `full`).
    /// Dragging an edge can change only the height, down to `MIN_SHARE`; full screen can't be resized.
    unsafe fn fit(self, area: NSRect, height: f64, full: bool) -> NSRect {
        let h = if full { area.size.height } else { (area.size.height * height).round() };
        let lowest = if full { h } else { (area.size.height * MIN_SHARE).round() };
        unsafe {
            let () = msg_send![self.window, setMinSize: NSSize::new(area.size.width, lowest)];
            let () = msg_send![self.window, setMaxSize: NSSize::new(area.size.width, area.size.height)];
        }
        NSRect::new(NSPoint::new(area.origin.x, area.origin.y + area.size.height - h), NSSize::new(area.size.width, h))
    }

    /// Down already: to `height` on the screen it's on, at once (settings.json changed, or a drag ended).
    /// Away, it waits for the next `show`.
    pub fn refit(self, height: f64, full: bool) {
        unsafe {
            let Some(screen) = self.screen() else { return };
            let to = self.fit(area(screen, full), height, full);
            let () = msg_send![self.window, setFrame: to, display: Bool::YES];
        }
    }

    /// Its height as a share of the screen it's down on.
    /// None while it's away or covering the whole screen.
    pub fn height_share(self) -> Option<f64> {
        unsafe {
            let screen = self.screen()?;
            let visible: NSRect = msg_send![screen, visibleFrame];
            let frame: NSRect = msg_send![self.window, frame];
            (frame.size.height <= visible.size.height + 0.5).then(|| frame.size.height / visible.size.height)
        }
    }

    /// Whether an edge is being dragged right now.
    pub fn resizing(self) -> bool {
        unsafe {
            let resizing: Bool = msg_send![self.window, inLiveResize];
            resizing.as_bool()
        }
    }

    /// The screen it's down on; None while it's away (above the top display it has none).
    unsafe fn screen(self) -> Option<Id> {
        unsafe {
            let visible: Bool = msg_send![self.window, isVisible];
            let screen: Id = msg_send![self.window, screen];
            (visible.as_bool() && !screen.is_null()).then_some(screen)
        }
    }

    /// A click in another app or the Dock puts it away (sliding when `Some(true)`); `None` turns that off.
    /// Losing the keys can't tell: the panel takes them without activating Herdr, so clicking the app that was already in front changes no app's focus.
    /// A global monitor sees other apps' clicks without the Accessibility permission, which only its key events need.
    pub fn hide_on_click_elsewhere(self, slide: Option<bool>) {
        ELSEWHERE.with(|e| e.set(slide.map(|animate| (self, animate))));
        if slide.is_none() || WATCHING_CLICKS.with(|w| w.replace(true)) {
            return;
        }
        let clicked = block2::RcBlock::new(|_: *mut c_void| {
            if let Some((panel, animate)) = ELSEWHERE.with(Cell::get) {
                panel.hide(animate);
            }
        });
        unsafe {
            let monitor: Id = msg_send![class!(NSEvent), addGlobalMonitorForEventsMatchingMask: MOUSE_DOWNS, handler: &*clicked];
            let _: Id = msg_send![monitor, retain];
        }
    }

    /// Goes at once, leaving the app as it is: for handing the keys to another Herdr window.
    pub fn put_away(self) {
        unsafe {
            let () = msg_send![class!(NSObject), cancelPreviousPerformRequestsWithTarget: self.window, selector: sel!(makeKeyAndOrderFront:), object: NIL];
            let () = msg_send![self.window, orderOut: NIL];
        }
    }

    /// Slides up and off the screen (or just goes, without `animate`); the
    /// app that was in front has the keys again.
    pub fn hide(self, animate: bool) {
        unsafe {
            let () = msg_send![class!(NSObject), cancelPreviousPerformRequestsWithTarget: self.window, selector: sel!(makeKeyAndOrderFront:), object: NIL];
            let visible: Bool = msg_send![self.window, isVisible];
            if !visible.as_bool() {
                return;
            }
            let delay = if animate {
                let frame: NSRect = msg_send![self.window, frame];
                slide(self.window, NSRect::new(NSPoint::new(frame.origin.x, frame.origin.y + frame.size.height), frame.size), 0.0, None);
                SLIDE.with(Cell::get)
            } else {
                0.0
            };
            let () = msg_send![self.window, performSelector: sel!(orderOut:), withObject: NIL, afterDelay: delay];
            // Herdr came to the front (the Dock, Cmd-Tab): hiding the app hands
            // the keys to the app before it, not to a Herdr with no window.
            // With another Herdr window on screen, that window takes them.
            if frontmost() && !self.others_shown() {
                let app: Id = msg_send![class!(NSApplication), sharedApplication];
                let () = msg_send![app, performSelector: sel!(hide:), withObject: NIL, afterDelay: delay];
            }
        }
    }
}

impl QuickPanel {
    /// Whether another of Herdr's windows is on screen.
    unsafe fn others_shown(self) -> bool {
        unsafe {
            let app: Id = msg_send![class!(NSApplication), sharedApplication];
            let windows: Id = msg_send![app, windows];
            let count: usize = msg_send![windows, count];
            (0..count).any(|i| {
                let window: Id = msg_send![windows, objectAtIndex: i];
                let visible: Bool = msg_send![window, isVisible];
                window != self.window && visible.as_bool()
            })
        }
    }
}

/// Shows Herdr's hidden windows again (after Cmd-H) and activates it.
pub fn unhide_app() {
    unsafe {
        let app: Id = msg_send![class!(NSApplication), sharedApplication];
        let () = msg_send![app, unhide: NIL];
    }
}

/// How long the panel takes to slide down or up, in seconds.
pub fn set_slide_duration(seconds: f64) {
    SLIDE.with(|s| s.set(seconds));
}

/// Whether Herdr is the app in front (`NSApp.isActive` also says yes while
/// only the nonactivating panel has the keys).
unsafe fn frontmost() -> bool {
    unsafe {
        let workspace: Id = msg_send![class!(NSWorkspace), sharedWorkspace];
        let front: Id = msg_send![workspace, frontmostApplication];
        if front.is_null() {
            return false;
        }
        let pid: i32 = msg_send![front, processIdentifier];
        pid as u32 == std::process::id()
    }
}

/// Slides at `POP_UP` to `to`, fading to `alpha`, then takes `then_level` once there, unless another slide began meanwhile.
/// The fade, as Ghostty's, hides a frame drawn before the window server catches up with the slide.
unsafe fn slide(window: Id, to: NSRect, alpha: f64, then_level: Option<NSInteger>) {
    unsafe {
        let mv = MOVES.with(|m| {
            m.set(m.get() + 1);
            m.get()
        });
        let () = msg_send![window, setLevel: POP_UP];
        let () = msg_send![class!(NSAnimationContext), beginGrouping];
        let context: Id = msg_send![class!(NSAnimationContext), currentContext];
        let () = msg_send![context, setDuration: SLIDE.with(Cell::get)];
        if let Some(level) = then_level {
            let done = block2::RcBlock::new(move || {
                if MOVES.with(Cell::get) == mv {
                    let () = msg_send![window, setLevel: level];
                }
            });
            let () = msg_send![context, setCompletionHandler: &*done];
        }
        let animator: Id = msg_send![window, animator];
        let () = msg_send![animator, setFrame: to, display: Bool::YES];
        let () = msg_send![animator, setAlphaValue: alpha];
        let () = msg_send![class!(NSAnimationContext), endGrouping];
    }
}

/// The screen the pointer is on: all of it (below the camera's notch), or the
/// part the menu bar and the Dock leave.
unsafe fn screen_under_pointer(full: bool) -> NSRect {
    unsafe {
        let at: NSPoint = msg_send![class!(NSEvent), mouseLocation];
        let screens: Id = msg_send![class!(NSScreen), screens];
        let count: usize = msg_send![screens, count];
        for i in 0..count {
            let screen: Id = msg_send![screens, objectAtIndex: i];
            let f: NSRect = msg_send![screen, frame];
            let inside = at.x >= f.origin.x
                && at.x <= f.origin.x + f.size.width
                && at.y >= f.origin.y
                && at.y <= f.origin.y + f.size.height;
            if inside {
                return area(screen, full);
            }
        }
        let main: Id = msg_send![class!(NSScreen), mainScreen];
        area(main, full)
    }
}

unsafe fn area(screen: Id, full: bool) -> NSRect {
    unsafe {
        if !full {
            return msg_send![screen, visibleFrame];
        }
        let mut f: NSRect = msg_send![screen, frame];
        // A MacBook's notch hides the top row; only it has a top safe area (macOS 12+).
        let knows: Bool = msg_send![screen, respondsToSelector: sel!(safeAreaInsets)];
        if knows.as_bool() {
            let insets: NSEdgeInsets = msg_send![screen, safeAreaInsets];
            f.size.height -= insets.top;
        }
        f
    }
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGSMainConnectionID() -> *mut c_void;
    fn CGSSetWindowBackgroundBlurRadius(connection_id: *mut c_void, window_id: NSInteger, radius: i64) -> i32;
}
