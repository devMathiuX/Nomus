//! Plugin editor windows (CLAP gui extension, floating windows) and the main-thread
//! services they rely on (timers, main-thread callbacks).

use std::cell::{Cell, RefCell};
use std::ffi::CString;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use clack_extensions::gui::{GuiApiType, GuiConfiguration, GuiSize, HostGuiImpl};
use clack_extensions::timer::{HostTimerImpl, TimerId};
use clack_host::prelude::*;

use crate::ScanError;
use crate::host::{HostedPlugin, Shared};

/// Most timers one plugin may register.
const MAX_TIMERS: usize = 32;
/// Shortest timer period honoured (plugins sometimes ask for 0).
const MIN_PERIOD: Duration = Duration::from_millis(10);

#[derive(Debug, Clone, Copy)]
struct Timer {
    id: u32,
    period: Duration,
    next: Instant,
}

/// Host state used only on the main thread.
#[derive(Debug, Default)]
pub struct MainThread {
    timers: RefCell<Vec<Timer>>,
    next_timer: Cell<u32>,
}

impl MainThreadHandler<'_> for MainThread {}

impl HostTimerImpl for MainThread {
    fn register_timer(&self, period_ms: u32) -> Result<TimerId, HostError> {
        let mut timers = self.timers.borrow_mut();
        if timers.len() >= MAX_TIMERS {
            return Err(HostError::Message("too many timers"));
        }
        let id = self.next_timer.get();
        self.next_timer.set(id.wrapping_add(1));
        let period = Duration::from_millis(u64::from(period_ms)).max(MIN_PERIOD);
        timers.push(Timer {
            id,
            period,
            next: Instant::now() + period,
        });
        Ok(TimerId(id))
    }

    fn unregister_timer(&self, timer_id: TimerId) -> Result<(), HostError> {
        let mut timers = self.timers.borrow_mut();
        let before = timers.len();
        timers.retain(|t| t.id != timer_id.0);
        if timers.len() == before {
            Err(HostError::Message("unknown timer"))
        } else {
            Ok(())
        }
    }
}

impl HostGuiImpl for Shared {
    fn resize_hints_changed(&self) {}

    fn request_resize(&self, _new_size: GuiSize) -> Result<(), HostError> {
        // Floating windows resize themselves.
        Ok(())
    }

    fn request_show(&self) -> Result<(), HostError> {
        Ok(())
    }

    fn request_hide(&self) -> Result<(), HostError> {
        Ok(())
    }

    fn closed(&self, _was_destroyed: bool) {
        self.editor_closed.store(true, Ordering::Release);
    }
}

/// Window APIs to try for a floating editor on this platform, best first.
fn platform_apis() -> &'static [GuiApiType<'static>] {
    if cfg!(target_os = "windows") {
        &[GuiApiType::WIN32]
    } else if cfg!(target_os = "macos") {
        &[GuiApiType::COCOA]
    } else {
        &[GuiApiType::X11, GuiApiType::WAYLAND]
    }
}

impl Drop for HostedPlugin {
    fn drop(&mut self) {
        self.close_editor();
    }
}

impl HostedPlugin {
    fn floating_api(&mut self) -> Option<GuiApiType<'static>> {
        let gui = self.shared(|s| s.gui.get().copied().flatten())?;
        let handle = self.main_handle();
        platform_apis().iter().copied().find(|&api| {
            gui.is_api_supported(
                &handle,
                GuiConfiguration {
                    api_type: api,
                    is_floating: true,
                },
            )
        })
    }

    /// Whether the plugin offers an editor Nomus can open (a floating window).
    pub fn has_editor(&mut self) -> bool {
        self.floating_api().is_some()
    }

    /// Whether the editor window is open.
    pub fn editor_open(&self) -> bool {
        self.editor_open
    }

    /// Opens the plugin's editor in its own window titled `title`.
    pub fn open_editor(&mut self, title: &str) -> Result<(), ScanError> {
        if self.editor_open {
            return Ok(());
        }
        let err = |message: &str| ScanError::Editor(message.to_owned());
        let api = self
            .floating_api()
            .ok_or_else(|| err("this plugin has no floating editor window"))?;
        let gui = self
            .shared(|s| s.gui.get().copied().flatten())
            .ok_or_else(|| err("no editor"))?;
        let handle = self.main_handle();
        gui.create(
            &handle,
            GuiConfiguration {
                api_type: api,
                is_floating: true,
            },
        )
        .map_err(|e| err(&e.to_string()))?;
        if let Ok(t) = CString::new(title) {
            gui.suggest_title(&handle, &t);
        }
        if let Err(e) = gui.show(&handle) {
            gui.destroy(&handle);
            return Err(err(&e.to_string()));
        }
        self.shared(|s| {
            s.editor_closed.store(false, Ordering::Release);
            Some(())
        });
        self.editor_open = true;
        Ok(())
    }

    /// Closes the editor window.
    pub fn close_editor(&mut self) {
        if !self.editor_open {
            return;
        }
        if let Some(gui) = self.shared(|s| s.gui.get().copied().flatten()) {
            let handle = self.main_handle();
            let _ = gui.hide(&handle);
            gui.destroy(&handle);
        }
        self.editor_open = false;
    }

    /// Main-thread housekeeping: runs requested main-thread callbacks and due timers,
    /// and notices editors the user closed. Returns when it next needs to run (only
    /// while the editor is open; timers of closed editors wait for the next call).
    pub fn tick(&mut self) -> Option<Duration> {
        if self.requests().take_callback() {
            self.instance.call_on_main_thread_callback();
        }
        let closed = self
            .shared(|s| Some(s.editor_closed.swap(false, Ordering::AcqRel)))
            .unwrap_or(false);
        if self.editor_open && closed {
            // The window is gone already; release the plugin's GUI resources.
            if let Some(gui) = self.shared(|s| s.gui.get().copied().flatten()) {
                gui.destroy(&self.main_handle());
            }
            self.editor_open = false;
        }
        let now = Instant::now();
        let due: Vec<u32> = self.instance.access_handler(|m| {
            let mut timers = m.timers.borrow_mut();
            timers
                .iter_mut()
                .filter(|t| t.next <= now)
                .map(|t| {
                    t.next = now + t.period;
                    t.id
                })
                .collect()
        });
        if !due.is_empty()
            && let Some(timer) = self.shared(|s| s.timer.get().copied().flatten())
        {
            let handle = self.main_handle();
            for id in due {
                timer.on_timer(&handle, TimerId(id));
            }
        }
        if !self.editor_open {
            return None;
        }
        self.instance.access_handler(|m| {
            m.timers
                .borrow()
                .iter()
                .map(|t| t.next.saturating_duration_since(now))
                .min()
        })
    }
}
