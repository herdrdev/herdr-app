#![cfg(target_os = "windows")]

mod clipboard;
mod destination_list;
mod dialog;
mod direct_manipulation;
mod direct_write;
mod directx_atlas;
mod directx_devices;
mod directx_renderer;
mod dispatcher;
mod display;
mod events;
mod keyboard;
mod platform;
mod system_notifications;
mod system_settings;
mod util;
mod vsync;
mod window;
mod wrapper;

pub(crate) use clipboard::*;
pub(crate) use destination_list::*;
pub(crate) use direct_write::*;
pub(crate) use directx_atlas::*;
pub(crate) use directx_devices::*;
pub(crate) use directx_renderer::*;
pub(crate) use dispatcher::*;
pub(crate) use display::*;
pub(crate) use events::*;
pub(crate) use keyboard::*;
pub(crate) use platform::*;
pub(crate) use system_notifications::*;
pub(crate) use system_settings::*;
pub(crate) use util::*;
pub(crate) use vsync::*;
pub(crate) use window::*;
pub(crate) use wrapper::*;

pub use keyboard::is_native_character_input;
pub use platform::WindowsPlatform;

// HERDR: allow syncing DWM dark mode (and Acrylic backdrop tint) with the app's own appearance setting.
pub fn set_window_dark_mode(hwnd: isize, dark: bool) {
    let appearance = if dark {
        gpui::WindowAppearance::Dark
    } else {
        gpui::WindowAppearance::Light
    };
    configure_dwm_dark_mode(HWND(hwnd as *mut core::ffi::c_void), appearance);
}

pub(crate) use windows::Win32::Foundation::HWND;
