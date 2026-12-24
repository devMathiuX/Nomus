//! Gives the window its icon on Windows, from the icon inside `nomus.exe`.
//!
//! eframe answers for its icon only through window messages. While Nomus starts it is too
//! busy to answer, so the taskbar gives up and keeps the system's generic icon. The icon of
//! the window's class needs no answer: Windows reads it directly. The `.ico` also has every
//! size, which is sharper than one scaled image.

use eframe::egui_wgpu::wgpu::rwh::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GCLP_HICON, GCLP_HICONSM, GetSystemMetrics, ICON_BIG, ICON_SMALL, IMAGE_ICON, LR_SHARED,
    LoadImageW, SM_CXICON, SM_CXSMICON, SM_CYICON, SM_CYSMICON, SendMessageW, SetClassLongPtrW,
    WM_SETICON,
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
    for (kind, class, cx, cy) in [
        (ICON_BIG, GCLP_HICON, SM_CXICON, SM_CYICON),
        (ICON_SMALL, GCLP_HICONSM, SM_CXSMICON, SM_CYSMICON),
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
            SetClassLongPtrW(hwnd, class, icon as isize);
            SendMessageW(hwnd, WM_SETICON, kind as usize, icon as isize);
        }
    }
}
