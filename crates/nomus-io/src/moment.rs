//! A moment reported from one real-time thread to another.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Longest latency an audio device is believed to have. Drivers sometimes report nonsense.
const MAX_DEVICE_LATENCY: Duration = Duration::from_secs(1);

/// When something happened, once it has. Clones share it. Setting and reading it is
/// real-time safe.
#[derive(Debug, Clone)]
pub struct Moment {
    epoch: Instant,
    /// Nanoseconds after `epoch`, plus one; `0` while it has not happened.
    nanos: Arc<AtomicU64>,
}

impl Default for Moment {
    fn default() -> Self {
        Self {
            // A little in the past: captured sound is older than the call that brings it.
            epoch: Instant::now()
                .checked_sub(2 * MAX_DEVICE_LATENCY)
                .unwrap_or_else(Instant::now),
            nanos: Arc::new(AtomicU64::new(0)),
        }
    }
}

impl Moment {
    /// Forgets it, to wait for the next one.
    pub fn clear(&self) {
        self.nanos.store(0, Ordering::Release);
    }

    /// It happened at `at`.
    pub fn set(&self, at: Instant) {
        let nanos = at.saturating_duration_since(self.epoch).as_nanos() as u64;
        self.nanos.store(nanos + 1, Ordering::Release);
    }

    /// When it happened, if it has.
    pub fn get(&self) -> Option<Instant> {
        let nanos = self.nanos.load(Ordering::Acquire).checked_sub(1)?;
        Some(self.epoch + Duration::from_nanos(nanos))
    }
}

/// The time from `from` to `to` on a device's clock, within reason.
pub(crate) fn device_latency(from: cpal::StreamInstant, to: cpal::StreamInstant) -> Duration {
    to.saturating_duration_since(from).min(MAX_DEVICE_LATENCY)
}
