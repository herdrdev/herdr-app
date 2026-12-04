//! Native views as mod elements: macOS only, and off unless settings.json sets `native_views`.
//!
//! - `native_web(url)`: a system web view on an http(s) page.
//! - `native_surface(name)`: the frames another process hands over for `name`, as IOSurfaces.
//!
//! Both are [`gpui::NativeView`]s: platform views GPUI composites beneath its own drawing, so popups
//! and anything painted later cover them, and they move, clip and hide with their element. Their
//! pixels never pass through GPUI's renderer.
//!
//! A view belongs to the mod copies that show it and is detached when the last of them closes.
//!
//! Handing frames over: the app registers a mach service and writes its name to
//! `<app home>/native-surface.service`. A renderer sends it one message a frame: `msgh_id` 1, one
//! port descriptor holding the IOSurface's mach port (`IOSurfaceCreateMachPort`), then the
//! element's name as 64 NUL-padded bytes. The newest frame for a name is shown; a frame for a name
//! no mod shows is dropped.

use gpui::AnyElement;
use herdr_shell::{
    ArgumentDescriptor, ArgumentSchema, COMPONENT_REGISTRY_API_VERSION, ComponentArgument, ComponentDescriptor,
    ComponentMaterializer, ComponentPayload, ComponentRegistry, ConstructorDescriptor, DEFAULT_COMPONENT_MODULE,
    FrozenComponentRegistry, MaterializeRequest,
};
use std::sync::Arc;

/// What one element shows.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
enum Spec {
    Web(String),
    Surface(String),
}

impl Spec {
    /// The view's identity: mod copies naming the same page or surface share one view.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    fn key(&self) -> String {
        match self {
            Spec::Web(url) => format!("web:{url}"),
            Spec::Surface(name) => format!("surface:{name}"),
        }
    }
}

/// Whether a mod may create a native view here, and what to tell it when it may not.
fn admit(enabled: bool) -> Result<(), String> {
    if !cfg!(target_os = "macos") {
        return Err("native views are only supported on macOS".into());
    }
    if !enabled {
        return Err("native views are off: set \"native_views\": true in settings.json".into());
    }
    Ok(())
}

/// The person's choice. `herdr-app check` loads a mod before any settings are applied, so it reads
/// settings.json itself: a mod that uses these passes its check exactly when it would run.
fn enabled() -> bool {
    crate::settings::get().native_views || (crate::mods::checking() && crate::settings::load_person().is_ok_and(|person| person.native_views))
}

/// The same reach `fetch` has: pages over http(s), nothing local.
fn web_address(url: &str) -> Result<String, String> {
    if url.starts_with("https://") || url.starts_with("http://") {
        Ok(url.to_owned())
    } else {
        Err("native_web shows http(s) pages only".into())
    }
}

/// A frame message carries the name in 64 bytes, NUL included.
fn surface_name(name: &str) -> Result<String, String> {
    if name.is_empty() || name.len() > 63 || name.contains('\0') {
        Err("native_surface needs a name of 1 to 63 bytes".into())
    } else {
        Ok(name.to_owned())
    }
}

/// The elements mods import from the shell's component module. Declared on every platform, so
/// the typings are the same everywhere; creating one fails where it cannot work.
pub fn components() -> FrozenComponentRegistry {
    let text = |args: &[ComponentArgument]| match args.first() {
        Some(ComponentArgument::String(text)) => text.clone(),
        _ => String::new(),
    };
    let mut registry = ComponentRegistry::new(COMPONENT_REGISTRY_API_VERSION, DEFAULT_COMPONENT_MODULE).expect("the component module is free");
    registry
        .register(
            ComponentDescriptor::new("NativeWeb", Arc::new(Native))
                .with_constructors(vec![ConstructorDescriptor::new(
                    "native_web",
                    vec![ArgumentDescriptor::new("url", ArgumentSchema::String)],
                    move |args| {
                        admit(enabled())?;
                        Ok(ComponentPayload::new(Spec::Web(web_address(&text(args))?)))
                    },
                )])
                .with_documentation(
                    "An http(s) page in a system web view, composited beneath Herdr's own drawing: popups cover it, and it takes its own pointer and keyboard input. macOS only; needs `native_views: true` in settings.json. Fills its parent unless sized.",
                ),
        )
        .expect("NativeWeb registers");
    registry
        .register(
            ComponentDescriptor::new("NativeSurface", Arc::new(Native))
                .with_constructors(vec![ConstructorDescriptor::new(
                    "native_surface",
                    vec![ArgumentDescriptor::new("name", ArgumentSchema::String)],
                    move |args| {
                        admit(enabled())?;
                        Ok(ComponentPayload::new(Spec::Surface(surface_name(&text(args))?)))
                    },
                )])
                .with_documentation(
                    "The frames another process hands over for `name` as IOSurfaces (see `native-surface.service` in the app's folder), shown without copying beneath Herdr's own drawing. It takes no input: put an element over it. macOS only; needs `native_views: true` in settings.json. Fills its parent unless sized.",
                ),
        )
        .expect("NativeSurface registers");
    registry.freeze().expect("the native catalog freezes")
}

struct Native;

impl ComponentMaterializer for Native {
    fn materialize(&self, request: MaterializeRequest<'_>) -> anyhow::Result<AnyElement> {
        #[cfg(target_os = "macos")]
        return mac::materialize(request);
        #[cfg(not(target_os = "macos"))]
        {
            let _ = request;
            anyhow::bail!("native views are only supported on macOS")
        }
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use super::Spec;
    use gpui::{AnyElement, App, IntoElement as _, ParentElement as _, Refineable as _, Styled as _, div};
    use herdr_shell::MaterializeRequest;
    use objc2::{class, msg_send, rc::Retained, runtime::AnyObject};
    use std::{cell::{Cell, RefCell}, collections::HashMap, ffi::c_void, ptr::NonNull};

    #[link(name = "WebKit", kind = "framework")]
    unsafe extern "C" {}

    /// One platform view and how many mod copies show it.
    struct Slot {
        native: gpui::NativeView,
        view: Retained<AnyObject>,
        window: gpui::AnyWindowHandle,
        owners: usize,
        /// A frame has been shown on it (logged once, to tell a silent renderer from a wrong name).
        framed: Cell<bool>,
    }

    thread_local! {
        static SLOTS: RefCell<HashMap<String, Slot>> = RefCell::new(HashMap::new());
    }

    pub(super) fn materialize(mut request: MaterializeRequest<'_>) -> anyhow::Result<AnyElement> {
        // The view asks for all of its parent. A bare block is only as tall as its content, which
        // would leave the view no height and never shown: fill the parent unless the mod sizes it.
        let mut wrapper = div().size_full();
        wrapper.style().refine(&request.take_style());
        // A check has no window to put a view in.
        if crate::mods::checking() {
            return Ok(wrapper.into_any_element());
        }
        let spec = request.payload().downcast_ref::<Spec>().ok_or_else(|| anyhow::anyhow!("not a native element"))?.clone();
        let key = spec.key();
        let effects = request.app_effects()?;
        let native = request.with_window_app(|window, cx| {
            let native = match attached(&key, window) {
                Some(native) => native,
                None => {
                    if matches!(spec, Spec::Surface(_)) {
                        frames::listen(cx);
                    }
                    attach(key.clone(), make_view(&spec)?, window, cx)?
                }
            };
            // Each mod copy showing the view holds it, once; its hold ends when the copy closes.
            let held = key.clone();
            effects.replace(format!("native-view:{key}"), "", window, cx, move |_| {
                hold(&held);
                Box::new(move |_: &mut App| release(&held))
            })?;
            Ok(native)
        })?;
        Ok(wrapper.child(native).into_any_element())
    }

    /// The view already attached to this window under `key`.
    fn attached(key: &str, window: &gpui::Window) -> Option<gpui::NativeView> {
        SLOTS.with_borrow(|slots| slots.get(key).filter(|slot| slot.window == window.window_handle()).map(|slot| slot.native.clone()))
    }

    /// Puts `view` in the window, hidden until its element is painted.
    pub(super) fn attach(key: String, view: Retained<AnyObject>, window: &mut gpui::Window, cx: &mut App) -> anyhow::Result<gpui::NativeView> {
        let pointer = NonNull::new(Retained::as_ptr(&view) as *mut c_void).expect("a live view");
        // SAFETY: `view` is a live NSView in no view hierarchy; GPUI retains it and owns its place.
        let native = unsafe { gpui::NativeView::new(pointer, window, cx) }?;
        // Shown for the frame or two the view trails its element after a move or resize.
        native.set_background(crate::settings::color("background"), cx);
        SLOTS.with_borrow_mut(|slots| {
            let owners = slots.get(&key).map_or(0, |old| old.owners);
            tracing::debug!("native view attached: {key}");
            slots.insert(key, Slot { native: native.clone(), view, window: window.window_handle(), owners, framed: Cell::new(false) });
        });
        Ok(native)
    }

    pub(super) fn hold(key: &str) {
        SLOTS.with_borrow_mut(|slots| {
            if let Some(slot) = slots.get_mut(key) {
                slot.owners += 1;
            }
        });
    }

    /// Ends one hold. Dropping the last one drops GPUI's handle, which takes the view out of the window.
    pub(super) fn release(key: &str) {
        SLOTS.with_borrow_mut(|slots| {
            let unheld = slots.get_mut(key).is_some_and(|slot| {
                slot.owners = slot.owners.saturating_sub(1);
                slot.owners == 0
            });
            if unheld {
                tracing::debug!("native view detached: {key}");
                slots.remove(key);
            }
        });
    }

    #[cfg(test)]
    pub(super) fn is_attached(key: &str) -> bool {
        SLOTS.with_borrow(|slots| slots.contains_key(key))
    }

    fn make_view(spec: &Spec) -> anyhow::Result<Retained<AnyObject>> {
        match spec {
            // SAFETY: plain AppKit calls on the main thread (render runs there).
            Spec::Surface(_) => unsafe {
                let view: Retained<AnyObject> = msg_send![class!(NSView), new];
                let _: () = msg_send![&*view, setWantsLayer: true];
                Ok(view)
            },
            Spec::Web(url) => {
                let class = objc2::runtime::AnyClass::get(c"WKWebView").ok_or_else(|| anyhow::anyhow!("WebKit is not available"))?;
                let text = objc2_foundation::NSString::from_str(url);
                // SAFETY: plain WebKit calls on the main thread.
                unsafe {
                    let address: *mut AnyObject = msg_send![class!(NSURL), URLWithString: &*text];
                    anyhow::ensure!(!address.is_null(), "not a URL: {url}");
                    let view: Retained<AnyObject> = msg_send![class, new];
                    // Pinch zooms the page, as in Safari (off by default in a bare web view).
                    let _: () = msg_send![&*view, setAllowsMagnification: true];
                    let request: *mut AnyObject = msg_send![class!(NSURLRequest), requestWithURL: address];
                    let _: *mut AnyObject = msg_send![&*view, loadRequest: request];
                    Ok(view)
                }
            }
        }
    }

    /// Frames for `native_surface`, handed over as mach ports (see the module's header).
    pub(super) mod frames {
        use super::{SLOTS, Spec};
        use gpui::App;
        use objc2::{class, msg_send, runtime::AnyObject};
        use std::{cell::Cell, collections::HashMap, ffi::{CStr, CString, c_char, c_void}};

        const MACH_RCV_MSG: i32 = 0x2;
        const MACH_MSGH_BITS_COMPLEX: u32 = 0x8000_0000;
        const MACH_MSG_PORT_DESCRIPTOR: u32 = 0;
        /// The one message this service takes.
        pub(in super::super) const FRAME: i32 = 1;

        /// `mach_msg_header_t`.
        #[repr(C)]
        #[allow(dead_code)]
        pub(in super::super) struct Header {
            pub bits: u32,
            pub size: u32,
            pub remote_port: u32,
            pub local_port: u32,
            pub voucher_port: u32,
            pub id: i32,
        }

        /// A frame message as it arrives: header, one port descriptor, the name, then room for
        /// the trailer the kernel appends.
        #[repr(C)]
        #[allow(dead_code)]
        pub(in super::super) struct Message {
            pub header: Header,
            pub descriptors: u32,
            pub port: u32,
            pub pad: u32,
            /// Padding (16 bits), then the port right's disposition (8) and the descriptor's type (8).
            pub port_kind: u32,
            pub name: [u8; 64],
            pub trailer: [u8; 32],
        }

        impl Message {
            /// What a sender fills in: everything before the trailer.
            pub(in super::super) const SENT: u32 = std::mem::offset_of!(Message, trailer) as u32;

            pub(in super::super) fn empty() -> Self {
                // SAFETY: every field is an integer or a byte array, for which zero is a value.
                unsafe { std::mem::zeroed() }
            }
        }

        #[link(name = "IOSurface", kind = "framework")]
        unsafe extern "C" {
            fn IOSurfaceLookupFromMachPort(port: u32) -> *mut c_void;
        }

        unsafe extern "C" {
            static bootstrap_port: u32;
            static mach_task_self_: u32;
            fn bootstrap_check_in(bootstrap: u32, name: *const c_char, port: *mut u32) -> i32;
            pub(in super::super) fn mach_msg(message: *mut Header, option: i32, send_size: u32, receive_size: u32, receive_port: u32, timeout: u32, notify: u32) -> i32;
            fn mach_msg_destroy(message: *mut Header);
            fn mach_port_deallocate(task: u32, port: u32) -> i32;
            pub(in super::super) fn CFRelease(object: *const c_void);
        }

        /// A named frame and its IOSurface, which the receiver owns one reference to.
        pub(in super::super) struct Frame {
            pub name: String,
            pub surface: *mut c_void,
        }
        // SAFETY: an IOSurface may be used and released from any thread.
        unsafe impl Send for Frame {}

        thread_local! {
            static LISTENING: Cell<bool> = const { Cell::new(false) };
        }

        /// Starts taking frames, once, when the first `native_surface` is shown.
        pub(super) fn listen(cx: &mut App) {
            if LISTENING.replace(true) {
                return;
            }
            let name = format!("dev.herdr.app.native-surface.{}", std::process::id());
            let Some(port) = register(&name) else {
                tracing::warn!("native surfaces: cannot register the mach service {name}");
                return;
            };
            if let Err(error) = std::fs::write(crate::mods::app_dir().join("native-surface.service"), &name) {
                tracing::warn!("native surfaces: cannot write the service's name: {error}");
            }
            let (tx, rx) = async_channel::unbounded();
            std::thread::spawn(move || receive(port, tx));
            cx.spawn(async move |_| {
                while let Ok(first) = rx.recv().await {
                    // A renderer can outrun the window: only the newest frame for a name is shown.
                    let mut newest: HashMap<String, Frame> = HashMap::new();
                    for frame in std::iter::once(first).chain(std::iter::from_fn(|| rx.try_recv().ok())) {
                        if let Some(older) = newest.insert(frame.name.clone(), frame) {
                            // SAFETY: this frame's own reference; nothing else holds the pointer.
                            unsafe { CFRelease(older.surface) };
                        }
                    }
                    newest.into_values().for_each(show);
                }
            })
            .detach();
        }

        /// A receive right other processes of this user find under `name`.
        pub(in super::super) fn register(name: &str) -> Option<u32> {
            let name = CString::new(name).ok()?;
            let mut port = 0;
            // SAFETY: a NUL-terminated name and room for the port; any process may register a name.
            (unsafe { bootstrap_check_in(bootstrap_port, name.as_ptr(), &mut port) } == 0).then_some(port)
        }

        /// Reads messages for as long as the port lives, passing on the frames among them.
        pub(in super::super) fn receive(port: u32, frames: async_channel::Sender<Frame>) {
            loop {
                let mut message = Message::empty();
                // SAFETY: the buffer is as large as the size given.
                if unsafe { mach_msg(&mut message.header, MACH_RCV_MSG, 0, size_of::<Message>() as u32, port, 0, 0) } != 0 {
                    return;
                }
                let Some((name, surface_port)) = parse(&message) else {
                    // SAFETY: a received message; this gives up whatever rights it carried.
                    unsafe { mach_msg_destroy(&mut message.header) };
                    continue;
                };
                // SAFETY: the message gave this task the port right, which is spent here.
                let surface = unsafe {
                    let surface = IOSurfaceLookupFromMachPort(surface_port);
                    mach_port_deallocate(mach_task_self_, surface_port);
                    surface
                };
                if !surface.is_null() && frames.send_blocking(Frame { name, surface }).is_err() {
                    return;
                }
            }
        }

        /// The name and port of a well-formed frame message.
        pub(in super::super) fn parse(message: &Message) -> Option<(String, u32)> {
            let complex = message.header.bits & MACH_MSGH_BITS_COMPLEX != 0;
            let is_port = message.port_kind >> 24 == MACH_MSG_PORT_DESCRIPTOR;
            if message.header.id != FRAME || !complex || message.descriptors != 1 || !is_port || message.header.size < Message::SENT {
                return None;
            }
            let name = CStr::from_bytes_until_nul(&message.name).ok()?.to_str().ok()?;
            (!name.is_empty()).then(|| (name.to_owned(), message.port))
        }

        /// Puts a frame on its view's layer, which the window server then shows as it is.
        fn show(frame: Frame) {
            SLOTS.with_borrow(|slots| {
                let Some(slot) = slots.get(&Spec::Surface(frame.name.clone()).key()) else { return };
                if !slot.framed.replace(true) {
                    tracing::debug!("native surface {}: first frame", frame.name);
                }
                // SAFETY: main thread; the layer is the view's own, and an IOSurface is layer contents.
                unsafe {
                    let layer: *mut AnyObject = msg_send![&*slot.view, layer];
                    if !layer.is_null() {
                        let _: () = msg_send![class!(CATransaction), begin];
                        let _: () = msg_send![class!(CATransaction), setDisableActions: true];
                        let _: () = msg_send![layer, setContents: frame.surface as *mut AnyObject];
                        let _: () = msg_send![class!(CATransaction), commit];
                    }
                }
            });
            // SAFETY: this frame's own reference; the layer keeps one of its own.
            unsafe { CFRelease(frame.surface) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_catalog_declares_both_elements() {
        let types = herdr_shell::type_declarations(&components());
        assert!(types.contains("native_web"), "native_web is missing from the typings");
        assert!(types.contains("native_surface"), "native_surface is missing from the typings");
    }

    #[test]
    fn elements_are_refused_where_they_cannot_work_and_until_enabled() {
        if cfg!(target_os = "macos") {
            assert_eq!(admit(true), Ok(()));
            assert!(admit(false).unwrap_err().contains("native_views"));
        } else {
            for enabled in [false, true] {
                assert!(admit(enabled).unwrap_err().contains("macOS"));
            }
        }
        // Off unless the person turns it on.
        assert!(!crate::settings::Person::default().native_views);
    }

    #[test]
    fn a_web_view_takes_pages_and_a_surface_takes_a_short_name() {
        assert!(web_address("https://example.com/a").is_ok());
        for refused in ["file:///etc/hosts", "javascript:alert(1)", "example.com", ""] {
            assert!(web_address(refused).is_err(), "{refused:?} was taken");
        }
        assert!(surface_name("cad:dock").is_ok());
        assert!(surface_name("").is_err());
        assert!(surface_name(&"n".repeat(64)).is_err());
    }

    #[cfg(target_os = "macos")]
    #[gpui::test]
    fn a_view_is_detached_when_the_last_mod_copy_showing_it_closes(cx: &mut gpui::TestAppContext) {
        use objc2::{class, msg_send, rc::Retained, runtime::AnyObject};

        let context = cx.add_empty_window();
        context.update(|window, cx| {
            // Any object stands in for the view: the test window never touches it.
            // SAFETY: a plain allocation.
            let view: Retained<AnyObject> = unsafe { msg_send![class!(NSObject), new] };
            mac::attach("surface:test".into(), view, window, cx).unwrap();
        });
        mac::hold("surface:test");
        mac::hold("surface:test");
        mac::release("surface:test");
        assert!(mac::is_attached("surface:test"), "one mod copy still shows it");
        mac::release("surface:test");
        assert!(!mac::is_attached("surface:test"), "nothing shows it any more");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn only_a_well_formed_frame_message_is_read() {
        use mac::frames::{FRAME, Message, parse};

        let mut message = Message::empty();
        message.header.bits = 0x8000_0000;
        message.header.size = Message::SENT;
        message.header.id = FRAME;
        message.descriptors = 1;
        message.port = 7;
        message.name[..8].copy_from_slice(b"cad:dock");
        assert_eq!(parse(&message), Some(("cad:dock".to_owned(), 7)));

        message.header.id = 2;
        assert_eq!(parse(&message), None, "another message id");
        message.header.id = FRAME;
        message.header.bits = 0;
        assert_eq!(parse(&message), None, "no port descriptor");
        message.header.bits = 0x8000_0000;
        message.name = [b'n'; 64];
        assert_eq!(parse(&message), None, "a name with no end");
        message.name = [0; 64];
        assert_eq!(parse(&message), None, "no name");
    }

    /// The whole handoff inside one process: an IOSurface goes out as a mach port and comes back
    /// as the frame the app would show.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_surface_handed_over_as_a_mach_port_arrives_with_its_name() {
        use mac::frames::{CFRelease, FRAME, Message, mach_msg, receive, register};
        use objc2::{class, msg_send, rc::Retained, runtime::AnyObject};
        use std::ffi::c_void;

        #[link(name = "IOSurface", kind = "framework")]
        unsafe extern "C" {
            fn IOSurfaceCreate(properties: *const c_void) -> *mut c_void;
            fn IOSurfaceCreateMachPort(surface: *mut c_void) -> u32;
        }
        const MACH_SEND_MSG: i32 = 0x1;
        const MACH_MSG_TYPE_MOVE_SEND: u32 = 17;
        const MACH_MSG_TYPE_MAKE_SEND: u32 = 20;

        let port = register(&format!("dev.herdr.app.native-surface.test.{}", std::process::id())).expect("a mach service");
        let (tx, rx) = async_channel::unbounded();
        std::thread::spawn(move || receive(port, tx));

        // SAFETY: plain Foundation and IOSurface calls with valid arguments.
        let surface = unsafe {
            let properties: Retained<AnyObject> = msg_send![class!(NSMutableDictionary), new];
            for key in ["IOSurfaceWidth", "IOSurfaceHeight", "IOSurfaceBytesPerElement"] {
                let four: *mut AnyObject = msg_send![class!(NSNumber), numberWithInt: 4i32];
                let _: () = msg_send![&*properties, setObject: four, forKey: &*objc2_foundation::NSString::from_str(key)];
            }
            IOSurfaceCreate(Retained::as_ptr(&properties).cast())
        };
        assert!(!surface.is_null(), "no IOSurface");

        let mut message = Message::empty();
        message.header.bits = 0x8000_0000 | MACH_MSG_TYPE_MAKE_SEND;
        message.header.size = Message::SENT;
        message.header.remote_port = port;
        message.header.id = FRAME;
        message.descriptors = 1;
        // SAFETY: a live surface; the send right moves into the message.
        message.port = unsafe { IOSurfaceCreateMachPort(surface) };
        message.port_kind = MACH_MSG_TYPE_MOVE_SEND << 16;
        message.name[..4].copy_from_slice(b"test");
        // SAFETY: a complete message of the size given.
        assert_eq!(unsafe { mach_msg(&mut message.header, MACH_SEND_MSG, Message::SENT, 0, 0, 0, 0) }, 0, "the message was not sent");

        let frame = rx.recv_blocking().expect("a frame");
        assert_eq!(frame.name, "test");
        assert!(!frame.surface.is_null());
        // SAFETY: the frame's reference and the one `IOSurfaceCreate` returned.
        unsafe {
            CFRelease(frame.surface);
            CFRelease(surface);
        }
    }
}
