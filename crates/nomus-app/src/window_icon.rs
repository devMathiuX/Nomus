//! Gives the window its icon on Windows, from the icon inside `nomus.exe`.
//!
//! eframe sets the icon only once the window is showing. By then the taskbar has already
//! made its button, with the system's generic icon, and keeps that. This runs while the
//! window is still hidden, and the multi-size `.ico` is sharper than one scaled image.

use eframe::egui_wgpu::wgpu::rwh::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, ICON_BIG, ICON_SMALL, IMAGE_ICON, LR_SHARED, LoadImageW, SM_CXICON,
    SM_CXSMICON, SM_CYICON, SM_CYSMICON, SendMessageW, WM_SETICON,
};

/// Resource id `winresource` gives to the icon in `build.rs`.
const ICON_ID: usize = 1;

/// Sets the taskbar and Alt+Tab icons of `window`.
pub fn set(window: &impl HasWindowHandle) {
    let Ok(handle) = window.window_handle() else {
        return;
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return;
    };
    let hwnd = handle.hwnd.get() as HWND;
    for (kind, cx, cy) in [
        (ICON_BIG, SM_CXICON, SM_CYICON),
        (ICON_SMALL, SM_CXSMICON, SM_CYSMICON),
    ] {
        // SAFETY: `hwnd` is a live window of this thread. The icon is loaded from this
        // executable by integer id, and `LR_SHARED` leaves its lifetime to the system.
        unsafe {
            let icon = LoadImageW(
                GetModuleHandleW(std::ptr::null()),
                ICON_ID as *const u16,
                IMAGE_ICON,
                GetSystemMetrics(cx),
                GetSystemMetrics(cy),
                LR_SHARED,
            );
            if icon.is_null() {
                tracing::warn!("the executable has no icon {ICON_ID}");
                return;
            }
            SendMessageW(hwnd, WM_SETICON, kind as usize, icon as isize);
        }
    }
}
