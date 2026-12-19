//! VST3 editor windows: the plugin's view embedded in a native window, the
//! `IPlugFrame` that lets it resize, and (on Linux) the run loop it needs.

use std::cell::RefCell;
use std::time::Duration;

use ::vst3::Steinberg::Vst::{IEditControllerTrait, ViewType};
use ::vst3::Steinberg::{
    IPlugFrame, IPlugFrameTrait, IPlugView, IPlugViewContentScaleSupport,
    IPlugViewContentScaleSupportTrait, IPlugViewTrait, ViewRect, kInvalidArgument, kResultOk,
    kResultTrue, tresult,
};
use ::vst3::{Class, ComPtr, ComRef, ComWrapper};

use super::plugin::Vst3Plugin;
use super::window::{NativeWindow, PLATFORM};
use crate::ScanError;

/// Size used when a plugin does not report one.
const FALLBACK_SIZE: (i32, i32) = (640, 480);

/// An open editor.
pub(crate) struct Editor {
    view: ComPtr<IPlugView>,
    frame: ComWrapper<PlugFrame>,
}

/// The `IPlugFrame` given to a view. It owns the native window so the plugin can
/// resize it.
pub(crate) struct PlugFrame {
    window: RefCell<Option<NativeWindow>>,
    #[cfg(all(unix, not(target_os = "macos")))]
    pub(crate) run_loop: linux::RunLoop,
}

#[cfg(not(all(unix, not(target_os = "macos"))))]
impl Class for PlugFrame {
    type Interfaces = (IPlugFrame,);
}

#[cfg(all(unix, not(target_os = "macos")))]
impl Class for PlugFrame {
    type Interfaces = (IPlugFrame, ::vst3::Steinberg::Linux::IRunLoop);
}

impl IPlugFrameTrait for PlugFrame {
    unsafe fn resizeView(&self, view: *mut IPlugView, rect: *mut ViewRect) -> tresult {
        if rect.is_null() {
            return kInvalidArgument;
        }
        // SAFETY: the plugin passes its own rectangle.
        let r = unsafe { *rect };
        if let Ok(window) = self.window.try_borrow()
            && let Some(w) = window.as_ref()
        {
            w.resize(r.right - r.left, r.bottom - r.top);
        }
        // SAFETY: the plugin passes its own live view, or null.
        if let Some(view) = unsafe { ComRef::from_raw(view) } {
            // SAFETY: tells the view its new size, as the API asks.
            unsafe { view.onSize(rect) };
        }
        kResultTrue
    }
}

fn view_size(view: &ComPtr<IPlugView>) -> (i32, i32) {
    let mut r = ViewRect {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: documented out-parameter.
    let ok = unsafe { view.getSize(&raw mut r) } == kResultOk;
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    if ok && w > 0 && h > 0 {
        (w, h)
    } else {
        FALLBACK_SIZE
    }
}

impl Vst3Plugin {
    fn create_view(&self) -> Option<ComPtr<IPlugView>> {
        let c = self.controller.as_ref()?;
        // SAFETY: createView returns an owned reference, or null.
        let view = unsafe { ComPtr::from_raw(c.createView(ViewType::kEditor)) }?;
        // SAFETY: documented query.
        (unsafe { view.isPlatformTypeSupported(PLATFORM) } == kResultTrue).then_some(view)
    }

    /// Whether the plugin has an editor Nomus can open.
    pub fn has_editor(&mut self) -> bool {
        if self.editor.is_some() {
            return true;
        }
        if let Some(known) = self.has_editor_cached() {
            return known;
        }
        let has = self.create_view().is_some();
        self.set_has_editor(has);
        has
    }

    /// Whether the editor window is open.
    pub fn editor_open(&self) -> bool {
        self.editor.is_some()
    }

    /// Opens the plugin's editor in its own window titled `title`.
    pub fn open_editor(&mut self, title: &str) -> Result<(), ScanError> {
        if self.editor.is_some() {
            return Ok(());
        }
        let err = |m: &str| ScanError::Editor(m.to_owned());
        let view = self
            .create_view()
            .ok_or_else(|| err("this plugin has no editor for this system"))?;
        let frame = ComWrapper::new(PlugFrame {
            window: RefCell::new(None),
            #[cfg(all(unix, not(target_os = "macos")))]
            run_loop: linux::RunLoop::default(),
        });
        let frame_ptr = frame
            .to_com_ptr::<IPlugFrame>()
            .ok_or_else(|| err("frame"))?;
        // SAFETY: the frame outlives the view's use of it (unset in `close_editor`).
        unsafe { view.setFrame(frame_ptr.as_ptr()) };
        let (w, h) = view_size(&view);
        let window = NativeWindow::open(title, w, h).map_err(|e| err(&e))?;
        if let Some(scale) = view.cast::<IPlugViewContentScaleSupport>() {
            // SAFETY: documented call before attaching.
            unsafe { scale.setContentScaleFactor(window.scale()) };
        }
        let handle = window.handle();
        *frame.window.borrow_mut() = Some(window);
        // SAFETY: the native window is alive and of the type the view accepted.
        if unsafe { view.attached(handle, PLATFORM) } != kResultOk {
            // SAFETY: undo `setFrame`.
            unsafe { view.setFrame(std::ptr::null_mut()) };
            frame.window.borrow_mut().take();
            return Err(err("the plugin could not open its editor"));
        }
        // Some views settle their size only once attached.
        let (w2, h2) = view_size(&view);
        if let Some(window) = frame.window.borrow().as_ref() {
            if (w2, h2) != (w, h) {
                window.resize(w2, h2);
            }
            window.show();
        }
        self.editor = Some(Editor { view, frame });
        Ok(())
    }

    /// Closes the editor window.
    pub fn close_editor(&mut self) {
        let Some(editor) = self.editor.take() else {
            return;
        };
        // SAFETY: documented teardown: detach, then drop the frame and window.
        unsafe {
            editor.view.removed();
            editor.view.setFrame(std::ptr::null_mut());
        }
        drop(editor.view);
        editor.frame.window.borrow_mut().take();
    }

    /// Runs the editor's main-thread work and notices a window the user closed.
    pub(crate) fn tick_editor(&mut self) -> Option<Duration> {
        let editor = self.editor.as_ref()?;
        let closed = editor
            .frame
            .window
            .borrow_mut()
            .as_mut()
            .is_none_or(NativeWindow::closed);
        if closed {
            self.close_editor();
            return None;
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        let next = editor.frame.run_loop.run();
        #[cfg(not(all(unix, not(target_os = "macos"))))]
        let next = Duration::from_millis(100);
        Some(next)
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod linux {
    use std::cell::RefCell;
    use std::time::{Duration, Instant};

    use ::vst3::Steinberg::Linux::{
        FileDescriptor, IEventHandler, IEventHandlerTrait, IRunLoopTrait, ITimerHandler,
        ITimerHandlerTrait, TimerInterval,
    };
    use ::vst3::Steinberg::{kInvalidArgument, kResultOk, kResultTrue, tresult};
    use ::vst3::{ComPtr, ComRef};

    use super::PlugFrame;

    /// How often file descriptors are polled while an editor is open.
    const POLL: Duration = Duration::from_millis(10);
    /// Shortest timer period honoured.
    const MIN_PERIOD: Duration = Duration::from_millis(10);

    /// The Linux `IRunLoop`: file descriptors and timers the plugin's GUI needs, served
    /// from the host's main-thread tick.
    #[derive(Default)]
    pub(crate) struct RunLoop {
        fds: RefCell<Vec<(ComPtr<IEventHandler>, FileDescriptor)>>,
        timers: RefCell<Vec<(ComPtr<ITimerHandler>, Duration, Instant)>>,
    }

    impl RunLoop {
        /// Serves ready file descriptors and due timers; returns when to run again.
        pub(crate) fn run(&self) -> Duration {
            let fds: Vec<(ComPtr<IEventHandler>, FileDescriptor)> = self.fds.borrow().clone();
            if !fds.is_empty() {
                let mut polls: Vec<libc::pollfd> = fds
                    .iter()
                    .map(|(_, fd)| libc::pollfd {
                        fd: *fd,
                        events: libc::POLLIN,
                        revents: 0,
                    })
                    .collect();
                // SAFETY: a valid array of pollfd; zero timeout.
                let n = unsafe { libc::poll(polls.as_mut_ptr(), polls.len() as libc::nfds_t, 0) };
                if n > 0 {
                    for ((handler, fd), p) in fds.iter().zip(&polls) {
                        if p.revents != 0 {
                            // SAFETY: the handler is registered and alive.
                            unsafe { handler.onFDIsSet(*fd) };
                        }
                    }
                }
            }
            let now = Instant::now();
            let due: Vec<ComPtr<ITimerHandler>> = self
                .timers
                .borrow_mut()
                .iter_mut()
                .filter(|t| t.2 <= now)
                .map(|t| {
                    t.2 = now + t.1;
                    t.0.clone()
                })
                .collect();
            for t in due {
                // SAFETY: as above.
                unsafe { t.onTimer() };
            }
            let next = self
                .timers
                .borrow()
                .iter()
                .map(|t| t.2.saturating_duration_since(Instant::now()))
                .min()
                .unwrap_or(POLL);
            next.min(POLL)
        }
    }

    impl IRunLoopTrait for PlugFrame {
        unsafe fn registerEventHandler(
            &self,
            handler: *mut IEventHandler,
            fd: FileDescriptor,
        ) -> tresult {
            // SAFETY: the plugin's live handler, or null.
            let Some(h) = (unsafe { ComRef::from_raw(handler) }) else {
                return kInvalidArgument;
            };
            self.run_loop.fds.borrow_mut().push((h.to_com_ptr(), fd));
            kResultTrue
        }

        unsafe fn unregisterEventHandler(&self, handler: *mut IEventHandler) -> tresult {
            self.run_loop
                .fds
                .borrow_mut()
                .retain(|(h, _)| h.as_ptr() != handler);
            kResultTrue
        }

        unsafe fn registerTimer(
            &self,
            handler: *mut ITimerHandler,
            milliseconds: TimerInterval,
        ) -> tresult {
            // SAFETY: as above.
            let Some(h) = (unsafe { ComRef::from_raw(handler) }) else {
                return kInvalidArgument;
            };
            let period = Duration::from_millis(milliseconds).max(MIN_PERIOD);
            self.run_loop.timers.borrow_mut().push((
                h.to_com_ptr(),
                period,
                Instant::now() + period,
            ));
            kResultOk
        }

        unsafe fn unregisterTimer(&self, handler: *mut ITimerHandler) -> tresult {
            self.run_loop
                .timers
                .borrow_mut()
                .retain(|(h, _, _)| h.as_ptr() != handler);
            kResultTrue
        }
    }
}
