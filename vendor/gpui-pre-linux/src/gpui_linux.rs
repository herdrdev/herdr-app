#![cfg(any(target_os = "linux", target_os = "freebsd"))]
mod linux;

pub use linux::{current_platform, linux_platform};

#[cfg(all(target_os = "linux", feature = "gpui_wgpu"))]
pub use gpui_wgpu::linux_adapters;
