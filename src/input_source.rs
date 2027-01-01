//! Which input method is typing, where the terminal must treat them apart.

/// Whether a Japanese input method is on. It picks conversions by the text
/// before the cursor. The Korean one, shown that text, would edit it in place
/// instead of composing, and a terminal can't take back what it sent (#239).
#[cfg(target_os = "macos")]
pub fn japanese() -> bool {
    use objc2::{msg_send, rc::Retained, runtime::AnyObject};
    use objc2_foundation::NSString;
    use std::ffi::c_void;

    #[link(name = "Carbon", kind = "framework")]
    unsafe extern "C" {
        static kTISPropertyInputSourceLanguages: *const c_void;
        fn TISCopyCurrentKeyboardInputSource() -> *mut AnyObject;
        fn TISGetInputSourceProperty(source: *mut AnyObject, key: *const c_void) -> *mut AnyObject;
    }
    unsafe {
        let Some(source) = Retained::from_raw(TISCopyCurrentKeyboardInputSource()) else { return false };
        // A CFArray of language codes, the source's main one first.
        let languages = TISGetInputSourceProperty(Retained::as_ptr(&source).cast_mut(), kTISPropertyInputSourceLanguages);
        let first: Option<Retained<NSString>> = msg_send![languages, firstObject];
        first.is_some_and(|language| language.to_string() == "ja")
    }
}

#[cfg(not(target_os = "macos"))]
pub fn japanese() -> bool {
    false
}
