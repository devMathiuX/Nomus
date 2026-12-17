//! Minimal two-oscillator subtractive voice (placeholder until the full synth lands).

use crate::{decay_coef, midi_to_hz};

/// Two detuned naive saws through a one-pole low-pass with a decaying envelope.
#[derive(Debug, Clone)]
pub struct SynthVoice {
    sr: f32,
    p1: f32,
    p2: f32,
    inc1: f32,
    inc2: f32,
    amp: f32,
    amp_coef: f32,
    lp: f32,
    lp_coef: f32,
}

impl SynthVoice {
    /// Creates an idle voice.
    pub fn new(sample_rate: f32) -> Self {
        Self {
            sr: sample_rate,
            p1: 0.0,
            p2: 0.0,
            inc1: 0.0,
            inc2: 0.0,
            amp: 0.0,
            amp_coef: 0.0,
            lp: 0.0,
            lp_coef: 0.25,
        }
    }

    /// Starts `note` (MIDI number) at `velocity` in `0.0..=1.0`.
    pub fn trigger(&mut self, note: f32, velocity: f32) {
        let f = midi_to_hz(note);
        self.inc1 = f / self.sr;
        self.inc2 = f * 1.006 / self.sr;
        self.amp = velocity.clamp(0.0, 1.0) * 0.35;
        self.amp_coef = decay_coef(0.6, self.sr);
    }

    /// Whether the voice is audible.
    pub fn is_active(&self) -> bool {
        self.amp > 1e-5
    }

    /// Renders one mono sample.
    #[inline]
    pub fn next_sample(&mut self) -> f32 {
        if !self.is_active() {
            self.amp = 0.0;
            return 0.0;
        }
        let raw = (self.p1 * 2.0 - 1.0) + (self.p2 * 2.0 - 1.0);
        self.p1 = (self.p1 + self.inc1).fract();
        self.p2 = (self.p2 + self.inc2).fract();
        self.lp += (raw * 0.5 - self.lp) * self.lp_coef;
        let out = self.lp * self.amp;
        self.amp *= self.amp_coef;
        out
    }
}
