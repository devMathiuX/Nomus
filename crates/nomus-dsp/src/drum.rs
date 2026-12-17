//! The built-in drum synthesizer: kick, snare and closed hat.

use std::f32::consts::TAU;

use crate::{Noise, decay_coef};

/// Which drum sound a [`DrumVoice`] makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrumKind {
    /// Sine kick with a falling pitch envelope and a short click.
    Kick,
    /// Tuned body plus band-limited noise.
    Snare,
    /// High-passed noise burst.
    Hat,
}

/// One monophonic drum voice. Retriggering restarts it.
#[derive(Debug, Clone)]
pub struct DrumVoice {
    kind: DrumKind,
    sr: f32,
    phase: f32,
    freq: f32,
    freq_end: f32,
    pitch_coef: f32,
    amp: f32,
    amp_coef: f32,
    noise_amp: f32,
    noise_coef: f32,
    hp_prev_in: f32,
    hp_prev_out: f32,
    hp_coef: f32,
    noise: Noise,
}

impl DrumVoice {
    /// Creates an idle voice for `kind` at `sample_rate`.
    pub fn new(kind: DrumKind, sample_rate: f32) -> Self {
        let seed = match kind {
            DrumKind::Kick => 1,
            DrumKind::Snare => 2,
            DrumKind::Hat => 3,
        };
        let mut v = Self {
            kind,
            sr: sample_rate,
            phase: 0.0,
            freq: 0.0,
            freq_end: 0.0,
            pitch_coef: 0.0,
            amp: 0.0,
            amp_coef: 0.0,
            noise_amp: 0.0,
            noise_coef: 0.0,
            hp_prev_in: 0.0,
            hp_prev_out: 0.0,
            hp_coef: 0.0,
            noise: Noise::new(seed),
        };
        v.set_kind(kind);
        v
    }

    /// Changes the drum sound (takes effect on the next trigger).
    pub fn set_kind(&mut self, kind: DrumKind) {
        self.kind = kind;
        let cutoff = match kind {
            DrumKind::Kick => 20.0,
            DrumKind::Snare => 1_200.0,
            DrumKind::Hat => 7_000.0,
        };
        // One-pole high-pass coefficient.
        let rc = 1.0 / (TAU * cutoff);
        let dt = 1.0 / self.sr;
        self.hp_coef = rc / (rc + dt);
    }

    /// The current drum sound.
    pub fn kind(&self) -> DrumKind {
        self.kind
    }

    /// Starts the sound with `velocity` in `0.0..=1.0`.
    pub fn trigger(&mut self, velocity: f32) {
        let v = velocity.clamp(0.0, 1.0);
        self.phase = 0.0;
        match self.kind {
            DrumKind::Kick => {
                self.freq = 160.0;
                self.freq_end = 48.0;
                self.pitch_coef = decay_coef(0.12, self.sr);
                self.amp = v;
                self.amp_coef = decay_coef(0.45, self.sr);
                self.noise_amp = v * 0.25;
                self.noise_coef = decay_coef(0.006, self.sr);
            }
            DrumKind::Snare => {
                self.freq = 190.0;
                self.freq_end = 180.0;
                self.pitch_coef = decay_coef(0.05, self.sr);
                self.amp = v * 0.5;
                self.amp_coef = decay_coef(0.12, self.sr);
                self.noise_amp = v * 0.7;
                self.noise_coef = decay_coef(0.2, self.sr);
            }
            DrumKind::Hat => {
                self.freq = 0.0;
                self.freq_end = 0.0;
                self.amp = 0.0;
                self.noise_amp = v * 0.6;
                self.noise_coef = decay_coef(0.06, self.sr);
            }
        }
    }

    /// Whether the voice is still audible.
    pub fn is_active(&self) -> bool {
        self.amp > 1e-5 || self.noise_amp > 1e-5
    }

    /// Renders one mono sample.
    #[inline]
    pub fn next_sample(&mut self) -> f32 {
        if !self.is_active() {
            self.amp = 0.0;
            self.noise_amp = 0.0;
            return 0.0;
        }
        let tone = (self.phase * TAU).sin() * self.amp;
        self.phase += self.freq / self.sr;
        if self.phase >= 1.0 {
            self.phase -= 1.0;
        }
        self.freq = self.freq_end + (self.freq - self.freq_end) * self.pitch_coef;
        self.amp *= self.amp_coef;

        let n = self.noise.sample();
        let hp = self.hp_coef * (self.hp_prev_out + n - self.hp_prev_in);
        self.hp_prev_in = n;
        self.hp_prev_out = hp;
        let noise = hp * self.noise_amp;
        self.noise_amp *= self.noise_coef;
        tone + noise
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_drum_sounds_then_decays() {
        for kind in [DrumKind::Kick, DrumKind::Snare, DrumKind::Hat] {
            let mut v = DrumVoice::new(kind, 48_000.0);
            assert!(!v.is_active());
            v.trigger(1.0);
            let peak = (0..4_800)
                .map(|_| v.next_sample().abs())
                .fold(0.0f32, f32::max);
            assert!(peak > 0.05, "{kind:?} peak {peak}");
            assert!(peak <= 1.5, "{kind:?} peak {peak}");
            for _ in 0..48_000 * 3 {
                v.next_sample();
            }
            assert!(!v.is_active(), "{kind:?} should have decayed");
        }
    }
}
