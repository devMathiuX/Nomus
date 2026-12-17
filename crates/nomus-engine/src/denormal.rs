//! Flush-to-zero / denormals-are-zero for the audio thread.

/// Enables FTZ/DAZ on the current thread while alive; restores the previous mode on drop.
///
/// Denormal floats can make DSP code orders of magnitude slower as filters and envelopes
/// decay towards zero, which causes audio dropouts.
#[derive(Debug)]
pub struct DenormalGuard {
    #[cfg_attr(
        not(any(target_arch = "x86_64", target_arch = "aarch64")),
        allow(dead_code)
    )]
    previous: u64,
}

impl DenormalGuard {
    /// Turns on flush-to-zero (and denormals-are-zero where supported).
    #[must_use = "denormal handling is restored when the guard is dropped"]
    pub fn new() -> Self {
        #[cfg(target_arch = "x86_64")]
        {
            let mut csr: u32 = 0;
            // SAFETY: `stmxcsr`/`ldmxcsr` read and write the SSE control register of the
            // current thread only. Setting FTZ (bit 15) and DAZ (bit 6) changes no memory.
            unsafe {
                std::arch::asm!("stmxcsr [{}]", in(reg) &raw mut csr, options(nostack));
                let new = csr | 0x8040;
                std::arch::asm!("ldmxcsr [{}]", in(reg) &raw const new, options(nostack, readonly));
            }
            Self {
                previous: u64::from(csr),
            }
        }
        #[cfg(target_arch = "aarch64")]
        {
            let fpcr: u64;
            // SAFETY: reading and writing FPCR affects only this thread's FP behaviour.
            // Bit 24 (FZ) flushes denormals to zero.
            unsafe {
                std::arch::asm!("mrs {}, fpcr", out(reg) fpcr, options(nomem, nostack));
                std::arch::asm!("msr fpcr, {}", in(reg) fpcr | (1 << 24), options(nomem, nostack));
            }
            Self { previous: fpcr }
        }
        #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
        {
            Self { previous: 0 }
        }
    }
}

impl Default for DenormalGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for DenormalGuard {
    fn drop(&mut self) {
        #[cfg(target_arch = "x86_64")]
        {
            let csr = self.previous as u32;
            // SAFETY: restores the value read in `new` on this same thread.
            unsafe {
                std::arch::asm!("ldmxcsr [{}]", in(reg) &raw const csr, options(nostack, readonly));
            }
        }
        #[cfg(target_arch = "aarch64")]
        {
            // SAFETY: restores the value read in `new` on this same thread.
            unsafe {
                std::arch::asm!("msr fpcr, {}", in(reg) self.previous, options(nomem, nostack));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::DenormalGuard;

    #[test]
    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    fn flushes_denormals() {
        let tiny = std::hint::black_box(f32::MIN_POSITIVE);
        assert!(
            (tiny * std::hint::black_box(0.5)) > 0.0,
            "denormal without guard"
        );
        {
            let _g = DenormalGuard::new();
            assert_eq!(std::hint::black_box(tiny) * std::hint::black_box(0.5), 0.0);
        }
        assert!((tiny * std::hint::black_box(0.5)) > 0.0, "mode restored");
    }
}
