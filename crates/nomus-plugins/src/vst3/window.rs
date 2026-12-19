//! Native top-level windows that host VST3 editors. VST3 editors always embed into a
//! window the host provides, so Nomus opens one per editor.

pub(crate) use imp::{NativeWindow, PLATFORM};

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;
    use std::sync::OnceLock;

    use ::vst3::Steinberg::{FIDString, kPlatformTypeHWND};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AdjustWindowRectEx, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow,
        IDC_ARROW, IsWindowVisible, LoadCursorW, RegisterClassW, SW_HIDE, SW_SHOW, SWP_NOACTIVATE,
        SWP_NOMOVE, SWP_NOZORDER, SetForegroundWindow, SetWindowPos, ShowWindow, WM_CLOSE,
        WNDCLASSW, WS_CAPTION, WS_CLIPCHILDREN, WS_MINIMIZEBOX, WS_OVERLAPPED, WS_SYSMENU,
    };

    pub(crate) const PLATFORM: FIDString = kPlatformTypeHWND;

    const STYLE: u32 = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        if msg == WM_CLOSE {
            // Hide instead of destroying: the host notices and tears the editor down.
            // SAFETY: our own window.
            unsafe { ShowWindow(hwnd, SW_HIDE) };
            return 0;
        }
        // SAFETY: default handling for everything else.
        unsafe { DefWindowProcW(hwnd, msg, w, l) }
    }

    fn class_name() -> &'static [u16] {
        static CLASS: OnceLock<Vec<u16>> = OnceLock::new();
        CLASS.get_or_init(|| {
            let name = wide("NomusPluginEditor");
            // SAFETY: registers a window class whose name and procedure live forever.
            unsafe {
                let class = WNDCLASSW {
                    style: 0,
                    lpfnWndProc: Some(wndproc),
                    cbClsExtra: 0,
                    cbWndExtra: 0,
                    hInstance: GetModuleHandleW(std::ptr::null()),
                    hIcon: std::ptr::null_mut(),
                    hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
                    hbrBackground: std::ptr::null_mut(),
                    lpszMenuName: std::ptr::null(),
                    lpszClassName: name.as_ptr(),
                };
                RegisterClassW(&raw const class);
            }
            name
        })
    }

    fn outer_size(w: i32, h: i32) -> (i32, i32) {
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: w,
            bottom: h,
        };
        // SAFETY: plain computation on a local rectangle.
        unsafe { AdjustWindowRectEx(&raw mut rect, STYLE, 0, 0) };
        (rect.right - rect.left, rect.bottom - rect.top)
    }

    /// A top-level window for one editor.
    pub(crate) struct NativeWindow {
        hwnd: HWND,
    }

    impl NativeWindow {
        pub(crate) fn open(title: &str, w: i32, h: i32) -> Result<Self, String> {
            let (ow, oh) = outer_size(w, h);
            let title = wide(title);
            // SAFETY: creates a window of our registered class.
            let hwnd = unsafe {
                CreateWindowExW(
                    0,
                    class_name().as_ptr(),
                    title.as_ptr(),
                    STYLE,
                    CW_USEDEFAULT,
                    CW_USEDEFAULT,
                    ow,
                    oh,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    GetModuleHandleW(std::ptr::null()),
                    std::ptr::null(),
                )
            };
            if hwnd.is_null() {
                return Err("cannot create the editor window".into());
            }
            Ok(Self { hwnd })
        }

        pub(crate) fn handle(&self) -> *mut c_void {
            self.hwnd
        }

        /// The window's display scale (1.0 at 96 DPI).
        pub(crate) fn scale(&self) -> f32 {
            // SAFETY: our own window.
            let dpi = unsafe { GetDpiForWindow(self.hwnd) };
            if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 }
        }

        pub(crate) fn show(&self) {
            // SAFETY: our own window.
            unsafe {
                ShowWindow(self.hwnd, SW_SHOW);
                SetForegroundWindow(self.hwnd);
            }
        }

        pub(crate) fn resize(&self, w: i32, h: i32) {
            let (ow, oh) = outer_size(w, h);
            // SAFETY: our own window.
            unsafe {
                SetWindowPos(
                    self.hwnd,
                    std::ptr::null_mut(),
                    0,
                    0,
                    ow,
                    oh,
                    SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
        }

        /// Whether the user closed the window.
        pub(crate) fn closed(&mut self) -> bool {
            // SAFETY: our own window.
            unsafe { IsWindowVisible(self.hwnd) == 0 }
        }
    }

    impl Drop for NativeWindow {
        fn drop(&mut self) {
            // SAFETY: our own window, destroyed once.
            unsafe { DestroyWindow(self.hwnd) };
        }
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use std::ffi::c_void;

    use ::vst3::Steinberg::{FIDString, kPlatformTypeNSView};
    use objc2::MainThreadMarker;
    use objc2::rc::Retained;
    use objc2_app_kit::{NSBackingStoreType, NSWindow, NSWindowStyleMask};
    use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};

    pub(crate) const PLATFORM: FIDString = kPlatformTypeNSView;

    /// A top-level window for one editor.
    pub(crate) struct NativeWindow {
        window: Retained<NSWindow>,
    }

    impl NativeWindow {
        pub(crate) fn open(title: &str, w: i32, h: i32) -> Result<Self, String> {
            let mtm = MainThreadMarker::new()
                .ok_or_else(|| "editors open on the main thread".to_string())?;
            let rect = NSRect::new(
                NSPoint::new(0.0, 0.0),
                NSSize::new(f64::from(w), f64::from(h)),
            );
            let style = NSWindowStyleMask::Titled
                | NSWindowStyleMask::Closable
                | NSWindowStyleMask::Miniaturizable;
            // SAFETY: standard NSWindow creation on the main thread.
            let window = unsafe {
                NSWindow::initWithContentRect_styleMask_backing_defer(
                    mtm.alloc(),
                    rect,
                    style,
                    NSBackingStoreType::Buffered,
                    false,
                )
            };
            // SAFETY: we keep our own reference; closing must not free the window.
            unsafe { window.setReleasedWhenClosed(false) };
            window.setTitle(&NSString::from_str(title));
            window.center();
            Ok(Self { window })
        }

        pub(crate) fn handle(&self) -> *mut c_void {
            self.window.contentView().map_or(std::ptr::null_mut(), |v| {
                Retained::as_ptr(&v).cast_mut().cast()
            })
        }

        #[allow(clippy::unused_self)]
        pub(crate) fn scale(&self) -> f32 {
            1.0
        }

        pub(crate) fn show(&self) {
            self.window.makeKeyAndOrderFront(None);
        }

        pub(crate) fn resize(&self, w: i32, h: i32) {
            self.window
                .setContentSize(NSSize::new(f64::from(w), f64::from(h)));
        }

        /// Whether the user closed the window.
        pub(crate) fn closed(&mut self) -> bool {
            !self.window.isVisible()
        }
    }

    impl Drop for NativeWindow {
        fn drop(&mut self) {
            self.window.close();
        }
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod imp {
    use std::ffi::c_void;

    use ::vst3::Steinberg::{FIDString, kPlatformTypeX11EmbedWindowID};
    use x11rb::connection::Connection;
    use x11rb::protocol::Event;
    use x11rb::protocol::xproto::{
        AtomEnum, ConfigureWindowAux, ConnectionExt as _, CreateWindowAux, EventMask, PropMode,
        WindowClass,
    };
    use x11rb::rust_connection::RustConnection;
    use x11rb::wrapper::ConnectionExt as _;

    pub(crate) const PLATFORM: FIDString = kPlatformTypeX11EmbedWindowID;

    /// A top-level window for one editor.
    pub(crate) struct NativeWindow {
        conn: RustConnection,
        window: u32,
        delete: u32,
        closed: bool,
    }

    impl NativeWindow {
        pub(crate) fn open(title: &str, w: i32, h: i32) -> Result<Self, String> {
            let e = |e: &dyn std::fmt::Display| e.to_string();
            let (conn, screen) = RustConnection::connect(None).map_err(|x| e(&x))?;
            let root = conn.setup().roots[screen].root;
            let black = conn.setup().roots[screen].black_pixel;
            let window = conn.generate_id().map_err(|x| e(&x))?;
            conn.create_window(
                x11rb::COPY_DEPTH_FROM_PARENT,
                window,
                root,
                0,
                0,
                w.clamp(1, 16384) as u16,
                h.clamp(1, 16384) as u16,
                0,
                WindowClass::INPUT_OUTPUT,
                0,
                &CreateWindowAux::new()
                    .background_pixel(black)
                    .event_mask(EventMask::STRUCTURE_NOTIFY),
            )
            .map_err(|x| e(&x))?;
            let atom = |name: &[u8]| -> Result<u32, String> {
                Ok(conn
                    .intern_atom(false, name)
                    .map_err(|x| e(&x))?
                    .reply()
                    .map_err(|x| e(&x))?
                    .atom)
            };
            let protocols = atom(b"WM_PROTOCOLS")?;
            let delete = atom(b"WM_DELETE_WINDOW")?;
            let net_name = atom(b"_NET_WM_NAME")?;
            let utf8 = atom(b"UTF8_STRING")?;
            conn.change_property32(
                PropMode::REPLACE,
                window,
                protocols,
                AtomEnum::ATOM,
                &[delete],
            )
            .map_err(|x| e(&x))?;
            conn.change_property8(
                PropMode::REPLACE,
                window,
                AtomEnum::WM_NAME,
                AtomEnum::STRING,
                title.as_bytes(),
            )
            .map_err(|x| e(&x))?;
            conn.change_property8(PropMode::REPLACE, window, net_name, utf8, title.as_bytes())
                .map_err(|x| e(&x))?;
            conn.flush().map_err(|x| e(&x))?;
            Ok(Self {
                conn,
                window,
                delete,
                closed: false,
            })
        }

        pub(crate) fn handle(&self) -> *mut c_void {
            self.window as usize as *mut c_void
        }

        #[allow(clippy::unused_self)]
        pub(crate) fn scale(&self) -> f32 {
            1.0
        }

        pub(crate) fn show(&self) {
            let _ = self.conn.map_window(self.window);
            let _ = self.conn.flush();
        }

        pub(crate) fn resize(&self, w: i32, h: i32) {
            let aux = ConfigureWindowAux::new()
                .width(w.clamp(1, 16384) as u32)
                .height(h.clamp(1, 16384) as u32);
            let _ = self.conn.configure_window(self.window, &aux);
            let _ = self.conn.flush();
        }

        /// Whether the user closed the window.
        pub(crate) fn closed(&mut self) -> bool {
            while let Ok(Some(event)) = self.conn.poll_for_event() {
                if let Event::ClientMessage(m) = event
                    && m.data.as_data32()[0] == self.delete
                {
                    self.closed = true;
                }
            }
            self.closed
        }
    }

    impl Drop for NativeWindow {
        fn drop(&mut self) {
            let _ = self.conn.destroy_window(self.window);
            let _ = self.conn.flush();
        }
    }
}
