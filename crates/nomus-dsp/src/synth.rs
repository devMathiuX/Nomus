//! The built-in two-oscillator subtractive synthesizer.
//!
//! Eight-voice polyphony; per voice: two band-limited oscillators (`PolyBLEP` saw and
//! square, triangle, sine), a resonant state-variable low-pass filter and an ADSR
//! amplitude envelope. Everything is fixed-size: no allocation after construction.

use std::f32::consts::{PI, TAU};

use crate::midi_to_hz;

/// Number of simultaneous notes.
pub const POLYPHONY: usize = 8;

/// Oscillator waveform.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wave {
    /// Band-limited sawtooth.
    Saw,
    /// Band-limited square.
    Square,
    /// Triangle.
    Triangle,
    /// Sine.
    Sine,
}

/// Settings of one oscillator.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OscSettings {
    /// Waveform.
    pub wave: Wave,
    /// Octave offset, `-3..=3`.
    pub octave: i8,
    /// Fine tune in cents, `-100.0..=100.0`.
    pub detune: f32,
    /// Output level, `0.0..=1.0`.
    pub level: f32,
}

/// All synth settings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SynthSettings {
    /// Oscillator 1.
    pub osc1: OscSettings,
    /// Oscillator 2.
    pub osc2: OscSettings,
    /// Filter cutoff in Hz.
    pub cutoff: f32,
    /// Filter resonance, `0.0..=1.0`.
    pub resonance: f32,
    /// Attack time in seconds.
    pub attack: f32,
    /// Decay time in seconds.
    pub decay: f32,
    /// Sustain level, `0.0..=1.0`.
    pub sustain: f32,
    /// Release time in seconds.
    pub release: f32,
}

impl Default for SynthSettings {
    fn default() -> Self {
        Self {
            osc1: OscSettings {
                wave: Wave::Saw,
                octave: 0,
                detune: 0.0,
                level: 0.8,
            },
            osc2: OscSettings {
                wave: Wave::Square,
                octave: -1,
                detune: 7.0,
                level: 0.5,
            },
            cutoff: 2_400.0,
            resonance: 0.2,
            attack: 0.005,
            decay: 0.25,
            sustain: 0.6,
            release: 0.25,
        }
    }
}

/// `PolyBLEP` residual for a discontinuity at phase 0 (`t` = phase, `dt` = increment).
#[inline]
fn poly_blep(t: f32, dt: f32) -> f32 {
    if t < dt {
        let x = t / dt;
        x + x - x * x - 1.0
    } else if t > 1.0 - dt {
        let x = (t - 1.0) / dt;
        x * x + x + x + 1.0
    } else {
        0.0
    }
}

#[inline]
fn oscillator(wave: Wave, t: f32, dt: f32) -> f32 {
    match wave {
        Wave::Saw => 2.0 * t - 1.0 - poly_blep(t, dt),
        Wave::Square => {
            let naive = if t < 0.5 { 1.0 } else { -1.0 };
            naive + poly_blep(t, dt) - poly_blep((t + 0.5).fract(), dt)
        }
        Wave::Triangle => 1.0 - 4.0 * (t - 0.5).abs(),
        Wave::Sine => (t * TAU).sin(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Idle,
    Attack,
    Decay,
    Sustain,
    Release,
}

#[derive(Debug, Clone, Copy)]
struct Voice {
    note: u8,
    velocity: f32,
    p1: f32,
    p2: f32,
    inc1: f32,
    inc2: f32,
    stage: Stage,
    env: f32,
    /// Samples until automatic note-off (`u32::MAX` = held until `note_off`).
    gate: u32,
    age: u64,
    ic1: f32,
    ic2: f32,
}

impl Voice {
    const IDLE: Self = Self {
        note: 0,
        velocity: 0.0,
        p1: 0.0,
        p2: 0.0,
        inc1: 0.0,
        inc2: 0.0,
        stage: Stage::Idle,
        env: 0.0,
        gate: 0,
        age: 0,
        ic1: 0.0,
        ic2: 0.0,
    };
}

/// Per-sample coefficients derived from [`SynthSettings`].
#[derive(Debug, Clone, Copy, Default)]
struct Coefs {
    attack_step: f32,
    decay_coef: f32,
    release_coef: f32,
    a1: f32,
    a2: f32,
    a3: f32,
}

/// Eight-voice two-oscillator subtractive synthesizer.
#[derive(Debug, Clone)]
pub struct Synth {
    sr: f32,
    settings: SynthSettings,
    coefs: Coefs,
    voices: [Voice; POLYPHONY],
    clock: u64,
}

fn set_pitch(v: &mut Voice, s: &SynthSettings, sr: f32) {
    let base = f32::from(v.note);
    let f1 = midi_to_hz(base + 12.0 * f32::from(s.osc1.octave) + s.osc1.detune / 100.0);
    let f2 = midi_to_hz(base + 12.0 * f32::from(s.osc2.octave) + s.osc2.detune / 100.0);
    v.inc1 = (f1 / sr).min(0.49);
    v.inc2 = (f2 / sr).min(0.49);
}

fn exp_coef(seconds: f32, sr: f32) -> f32 {
    // Reaches ~-60 dB of the remaining distance after `seconds`.
    if seconds <= 0.0 {
        0.0
    } else {
        (-6.907_755 / (seconds * sr)).exp()
    }
}

impl Synth {
    /// Creates a silent synth.
    pub fn new(sample_rate: f32, settings: SynthSettings) -> Self {
        let mut s = Self {
            sr: sample_rate.max(1.0),
            settings,
            coefs: Coefs::default(),
            voices: [Voice::IDLE; POLYPHONY],
            clock: 0,
        };
        s.set_settings(settings);
        s
    }

    /// Current settings.
    pub fn settings(&self) -> &SynthSettings {
        &self.settings
    }

    /// Applies new settings (real-time safe; running notes keep playing).
    pub fn set_settings(&mut self, settings: SynthSettings) {
        self.settings = settings;
        let sr = self.sr;
        let cutoff = settings.cutoff.clamp(20.0, sr * 0.45);
        let g = (PI * cutoff / sr).tan();
        let k = 2.0 - 2.0 * settings.resonance.clamp(0.0, 0.98);
        let a1 = 1.0 / (1.0 + g * (g + k));
        self.coefs = Coefs {
            attack_step: 1.0 / (settings.attack.max(0.0005) * sr),
            decay_coef: exp_coef(settings.decay, sr),
            release_coef: exp_coef(settings.release, sr),
            a1,
            a2: g * a1,
            a3: g * g * a1,
        };
        for v in &mut self.voices {
            if v.stage != Stage::Idle {
                set_pitch(v, &settings, sr);
            }
        }
    }

    /// Starts `note` at `velocity` (`0.0..=1.0`). `gate` is the number of samples until an
    /// automatic note-off, or `None` to hold until [`Synth::note_off`].
    pub fn note_on(&mut self, note: u8, velocity: f32, gate: Option<u32>) {
        self.clock += 1;
        // Reuse a voice playing the same note, else an idle one, else the oldest.
        let idx = self
            .voices
            .iter()
            .position(|v| v.stage != Stage::Idle && v.note == note)
            .or_else(|| self.voices.iter().position(|v| v.stage == Stage::Idle))
            .unwrap_or_else(|| {
                let mut oldest = 0;
                for (i, v) in self.voices.iter().enumerate() {
                    if v.age < self.voices[oldest].age {
                        oldest = i;
                    }
                }
                oldest
            });
        let mut v = self.voices[idx];
        let restart = v.stage == Stage::Idle;
        v.note = note;
        v.velocity = velocity.clamp(0.0, 1.0);
        v.stage = Stage::Attack;
        v.gate = gate.unwrap_or(u32::MAX);
        v.age = self.clock;
        if restart {
            v.env = 0.0;
            v.p1 = 0.0;
            v.p2 = 0.0;
            v.ic1 = 0.0;
            v.ic2 = 0.0;
        }
        set_pitch(&mut v, &self.settings, self.sr);
        self.voices[idx] = v;
    }

    /// Releases `note`.
    pub fn note_off(&mut self, note: u8) {
        for v in &mut self.voices {
            if v.note == note && matches!(v.stage, Stage::Attack | Stage::Decay | Stage::Sustain) {
                v.stage = Stage::Release;
            }
        }
    }

    /// Whether any voice is sounding.
    pub fn is_active(&self) -> bool {
        self.voices.iter().any(|v| v.stage != Stage::Idle)
    }

    /// Renders one mono sample.
    #[inline]
    pub fn next_sample(&mut self) -> f32 {
        let c = self.coefs;
        let s = &self.settings;
        let mut out = 0.0;
        for v in &mut self.voices {
            if v.stage == Stage::Idle {
                continue;
            }
            // Envelope.
            if v.gate != u32::MAX {
                if v.gate == 0 {
                    if v.stage != Stage::Release {
                        v.stage = Stage::Release;
                    }
                } else {
                    v.gate -= 1;
                }
            }
            match v.stage {
                Stage::Attack => {
                    v.env += c.attack_step;
                    if v.env >= 1.0 {
                        v.env = 1.0;
                        v.stage = Stage::Decay;
                    }
                }
                Stage::Decay => {
                    v.env = s.sustain + (v.env - s.sustain) * c.decay_coef;
                    if (v.env - s.sustain).abs() < 1e-4 {
                        v.stage = Stage::Sustain;
                    }
                }
                Stage::Sustain => v.env = s.sustain,
                Stage::Release => {
                    v.env *= c.release_coef;
                    if v.env < 1e-5 {
                        *v = Voice::IDLE;
                        continue;
                    }
                }
                Stage::Idle => {}
            }
            // Oscillators.
            let x = oscillator(s.osc1.wave, v.p1, v.inc1) * s.osc1.level
                + oscillator(s.osc2.wave, v.p2, v.inc2) * s.osc2.level;
            v.p1 = (v.p1 + v.inc1).fract();
            v.p2 = (v.p2 + v.inc2).fract();
            // TPT state-variable low-pass (Zavalishin / Simper).
            let v3 = x - v.ic2;
            let v1 = c.a1 * v.ic1 + c.a2 * v3;
            let v2 = v.ic2 + c.a2 * v.ic1 + c.a3 * v3;
            v.ic1 = 2.0 * v1 - v.ic1;
            v.ic2 = 2.0 * v2 - v.ic2;
            out += v2 * v.env * v.velocity;
        }
        out * 0.3
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(s: &mut Synth, n: usize) -> Vec<f32> {
        (0..n).map(|_| s.next_sample()).collect()
    }

    #[test]
    fn note_sounds_and_releases_after_gate() {
        let mut s = Synth::new(48_000.0, SynthSettings::default());
        s.note_on(60, 1.0, Some(4_800));
        let a = render(&mut s, 4_800);
        assert!(a.iter().any(|x| x.abs() > 0.05));
        assert!(a.iter().all(|x| x.abs() < 1.0), "bounded");
        render(&mut s, 48_000 * 2);
        assert!(!s.is_active(), "released to silence");
    }

    #[test]
    fn polyphony_steals_oldest_voice() {
        let mut s = Synth::new(48_000.0, SynthSettings::default());
        for n in 0..(POLYPHONY as u8 + 3) {
            s.note_on(48 + n, 0.8, None);
        }
        assert_eq!(
            s.voices.iter().filter(|v| v.stage != Stage::Idle).count(),
            POLYPHONY
        );
        assert!(
            !s.voices.iter().any(|v| v.note == 48),
            "oldest note was stolen"
        );
        for n in 0..(POLYPHONY as u8 + 3) {
            s.note_off(48 + n);
        }
        render(&mut s, 48_000 * 2);
        assert!(!s.is_active());
    }

    #[test]
    fn low_cutoff_darkens_the_sound() {
        let energy_above = |cutoff: f32| {
            let mut s = Synth::new(
                48_000.0,
                SynthSettings {
                    cutoff,
                    resonance: 0.0,
                    ..SynthSettings::default()
                },
            );
            s.note_on(57, 1.0, None);
            let x = render(&mut s, 9_600);
            // First difference approximates a high-pass: more energy means brighter.
            x.windows(2).map(|w| (w[1] - w[0]).powi(2)).sum::<f32>()
        };
        assert!(energy_above(300.0) < energy_above(8_000.0) * 0.25);
    }
}
