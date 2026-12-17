//! Metronome click.

use std::f32::consts::TAU;

use crate::decay_coef;

/// A short sine blip; accented clicks are higher and louder.
#[derive(Debug, Clone)]
pub struct Click {
    sr: f32,
    phase: f32,
    inc: f32,
    amp: f32,
    coef: f32,
}

impl Click {
    /// Creates an idle click at `sample_rate`.
    pub fn new(sample_rate: f32) -> Self {
        Self {
            sr: sample_rate,
            phase: 0.0,
            inc: 0.0,
            amp: 0.0,
            coef: decay_coef(0.04, sample_rate),
        }
    }

    /// Starts a click; `accent` marks the first beat of a bar.
    pub fn trigger(&mut self, accent: bool) {
        let freq = if accent { 1_760.0 } else { 1_320.0 };
        self.inc = freq / self.sr;
        self.phase = 0.0;
        self.amp = if accent { 0.5 } else { 0.32 };
    }

    /// Renders one mono sample.
    #[inline]
    pub fn next_sample(&mut self) -> f32 {
        if self.amp < 1e-5 {
            self.amp = 0.0;
            return 0.0;
        }
        let s = (self.phase * TAU).sin() * self.amp;
        self.phase = (self.phase + self.inc).fract();
        self.amp *= self.coef;
        s
    }
}
