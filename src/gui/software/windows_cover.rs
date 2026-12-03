//! Keeps retained compositor pixels covered until the opening bitmap is ready.

use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAK, DwmFlush, DwmSetWindowAttribute};
use winit::{
    raw_window_handle::{HasWindowHandle, RawWindowHandle},
    window::Window,
};

pub(super) fn set_cloak(window: &Window, cloaked: bool) -> bool {
    let Ok(handle) = window.window_handle() else {
        return false;
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return false;
    };
    let value = i32::from(cloaked);
    // SAFETY: this window is alive on its owning thread, and the attribute
    // reads a Win32 BOOL from value only during the call.
    unsafe {
        DwmSetWindowAttribute(
            handle.hwnd.get() as _,
            DWMWA_CLOAK as u32,
            (&raw const value).cast(),
            size_of_val(&value) as u32,
        ) >= 0
    }
}

pub(super) fn reveal(window: &Window) -> Result<(), String> {
    // SAFETY: DwmFlush has no pointers or preconditions.
    unsafe { DwmFlush() };
    if !set_cloak(window, false) {
        return Err("Could not reveal the opening frame".into());
    }
    // SAFETY: Wait for the compositor to pick up the now-visible frame.
    unsafe { DwmFlush() };
    Ok(())
}
