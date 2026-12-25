//! Makes "Quit Nomus" (Cmd+Q) close the window on macOS.
//!
//! The menu that winit creates ends the application on the spot, so Nomus never gets to ask
//! about unsaved changes. Closing the window instead goes through the same question as the
//! window's own close button, and Nomus exits with its window.

use eframe::egui_wgpu::wgpu::rwh::{HasWindowHandle, RawWindowHandle};
use objc2::{MainThreadMarker, sel};
use objc2_app_kit::{NSApplication, NSView};

/// Points the application menu's Quit item at `window`.
pub fn close_window_on_quit(window: &impl HasWindowHandle) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let Ok(handle) = window.window_handle() else {
        return;
    };
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return;
    };
    // SAFETY: the handle holds the live `NSView` of the window, and this is the main thread.
    let view: &NSView = unsafe { handle.ns_view.cast().as_ref() };
    let Some(window) = view.window() else {
        return;
    };
    let quit = NSApplication::sharedApplication(mtm)
        .mainMenu()
        .and_then(|bar| bar.itemAtIndex(0))
        .and_then(|item| item.submenu())
        .and_then(|menu| {
            (0..menu.numberOfItems())
                .filter_map(|k| menu.itemAtIndex(k))
                .find(|item| item.action() == Some(sel!(terminate:)))
        });
    let Some(quit) = quit else {
        tracing::warn!("no Quit item in the application menu");
        return;
    };
    // SAFETY: `NSWindow` implements `performClose:` with the signature of an action. The
    // item does not retain its target; the window lives until Nomus exits.
    unsafe {
        quit.setTarget(Some(&window));
        quit.setAction(Some(sel!(performClose:)));
    }
}
