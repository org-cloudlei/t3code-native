//! SnapShots (`apps/desktop/src/snapShot/`): capture a desktop window with its accessibility
//! text and hand it to the composer.

pub mod accessibility;
#[cfg(any(target_os = "macos", test))]
pub mod active_window;
pub mod app;
#[cfg(target_os = "linux")]
pub mod config;
pub mod helper;
pub mod image;
pub mod overlay;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub mod runtime;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub mod service;
pub mod shortcut;
pub mod sound;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub mod state;
pub mod store;

#[cfg(target_os = "linux")]
pub mod linux;

#[cfg(target_os = "linux")]
pub mod linux_platform;
#[cfg(target_os = "macos")]
pub mod mac;
#[cfg(target_os = "windows")]
pub mod windows;

/// Makes a capture overlay window click-through and topmost where the platform allows.
pub fn platform_overlay(window: &gpui_kit::Window) {
    #[cfg(target_os = "macos")]
    mac::overlay_window(window);
    #[cfg(target_os = "windows")]
    windows::overlay_window(window);
    #[cfg(target_os = "linux")]
    let _ = window;
}

/// Both keys of a modifier pair are held right now; `None` where the OS cannot tell.
pub fn pair_held(modifier: shortcut::Modifier) -> Option<bool> {
    #[cfg(target_os = "macos")]
    return Some(mac::pair_held(modifier));
    #[cfg(target_os = "windows")]
    return Some(windows::pair_held(modifier));
    #[cfg(target_os = "linux")]
    {
        let _ = modifier;
        None
    }
}

#[cfg(test)]
mod service_tests;

/// A real 4×3 PNG.
#[cfg(test)]
pub fn test_png() -> Vec<u8> {
    let image = ::image::RgbaImage::from_pixel(4, 3, ::image::Rgba([10, 20, 30, 255]));
    image::encode(&::image::DynamicImage::ImageRgba8(image)).unwrap_or_default()
}
