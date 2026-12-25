//! Tells a lost audio device from a passing stream error.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;

/// Errors in a row, with no sound between them, after which a stream counts as lost: some
/// drivers never say that the device is gone, they only fail again and again.
const MAX_ERRORS: u32 = 50;

/// Errors in a row that are logged.
const LOGGED_ERRORS: u32 = 3;

/// Shared by a stream's callbacks and its owner.
#[derive(Debug, Clone, Default)]
pub(crate) struct Watch {
    lost: Arc<AtomicBool>,
    errors: Arc<AtomicU32>,
}

impl Watch {
    /// The stream works: sound went through. Real-time safe.
    pub(crate) fn alive(&self) {
        self.errors.store(0, Ordering::Relaxed);
    }

    /// The stream failed. Returns whether this is what made it count as lost.
    pub(crate) fn failed(&self, stream: &str, e: &cpal::Error) -> bool {
        let errors = self
            .errors
            .fetch_add(1, Ordering::Relaxed)
            .saturating_add(1);
        if errors <= LOGGED_ERRORS {
            tracing::error!("audio {stream} error: {e}");
        }
        let gone = matches!(
            e.kind(),
            cpal::ErrorKind::DeviceNotAvailable
                | cpal::ErrorKind::StreamInvalidated
                | cpal::ErrorKind::HostUnavailable
        );
        if errors > MAX_ERRORS {
            // The driver's thread would spin until the stream is closed.
            std::thread::sleep(Duration::from_millis(5));
        }
        (gone || errors >= MAX_ERRORS) && !self.lost.swap(true, Ordering::AcqRel)
    }

    /// Whether the stream will not go on.
    pub(crate) fn is_lost(&self) -> bool {
        self.lost.load(Ordering::Acquire)
    }

    /// Sets the state by hand, when a stream opens or cannot be opened.
    pub(crate) fn set_lost(&self, lost: bool) {
        self.errors.store(0, Ordering::Relaxed);
        self.lost.store(lost, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn error(kind: cpal::ErrorKind) -> cpal::Error {
        cpal::Error::new(kind)
    }

    #[test]
    fn a_missing_device_is_lost_at_once() {
        let w = Watch::default();
        assert!(w.failed("output", &error(cpal::ErrorKind::DeviceNotAvailable)));
        assert!(w.is_lost());
        assert!(!w.failed("output", &error(cpal::ErrorKind::DeviceNotAvailable)));
    }

    #[test]
    fn only_errors_in_a_row_lose_the_stream() {
        let w = Watch::default();
        let e = error(cpal::ErrorKind::Other);
        for _ in 0..MAX_ERRORS * 2 {
            assert!(!w.failed("output", &e));
            w.alive();
        }
        let lost = (0..MAX_ERRORS).filter(|_| w.failed("output", &e)).count();
        assert_eq!(lost, 1);
        assert!(w.is_lost());
    }
}
