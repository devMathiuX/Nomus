//! Built-in effects: 3-band EQ, compressor, delay, reverb and the master limiter.
//!
//! An [`EffectUnit`] is created (and allocates its buffers) off the audio thread with
//! [`EffectUnit::new`]. On the audio thread it only processes and takes new parameters
//! with [`EffectUnit::set_params`], which never allocates.

use std::f32::consts::TAU;

/// Longest delay time, in seconds (sizes the delay buffer).
pub const MAX_DELAY_SECONDS: f32 = 2.0;

/// Which effect a slot holds, with its parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EffectParams {
    /// Low shelf (200 Hz), peak (1 kHz) and high shelf (5 kHz), gains in dB (±18).
    Eq3 {
        /// Low-shelf gain, dB.
        low_db: f32,
        /// Mid-peak gain, dB.
        mid_db: f32,
        /// High-shelf gain, dB.
        high_db: f32,
    },
    /// Feed-forward peak compressor, stereo-linked.
    Compressor {
        /// Threshold, dBFS.
        threshold_db: f32,
        /// Ratio (1 = off, 20 = limiting).
        ratio: f32,
        /// Attack, seconds.
        attack: f32,
        /// Release, seconds.
        release: f32,
        /// Make-up gain, dB.
        makeup_db: f32,
    },
    /// Stereo feedback delay.
    Delay {
        /// Delay time, seconds (up to [`MAX_DELAY_SECONDS`]).
        time: f32,
        /// Feedback `0.0..0.95`.
        feedback: f32,
        /// Wet/dry mix `0.0..=1.0`.
        mix: f32,
    },
    /// Freeverb-style algorithmic reverb.
    Reverb {
        /// Room size `0.0..=1.0`.
        size: f32,
        /// High-frequency damping `0.0..=1.0`.
        damping: f32,
        /// Wet/dry mix `0.0..=1.0`.
        mix: f32,
    },
    /// Peak limiter (the master always ends with one).
    Limiter {
        /// Output ceiling, dBFS (≤ 0).
        ceiling_db: f32,
    },
}

impl EffectParams {
    /// Same variant, ignoring parameter values.
    pub fn same_kind(&self, other: &Self) -> bool {
        std::mem::discriminant(self) == std::mem::discriminant(other)
    }
}

fn db_to_gain(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

fn gain_to_db(g: f32) -> f32 {
    20.0 * g.max(1e-9).log10()
}

/// One-pole smoothing coefficient for a time constant of `seconds`.
fn smooth_coef(seconds: f32, sr: f32) -> f32 {
    if seconds <= 0.0 {
        0.0
    } else {
        (-1.0 / (seconds * sr)).exp()
    }
}

/// RBJ biquad (transposed direct form II), one per channel.
#[derive(Debug, Clone, Copy, Default)]
struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: [f32; 2],
    z2: [f32; 2],
}

#[derive(Clone, Copy)]
enum Shape {
    LowShelf,
    Peak,
    HighShelf,
}

impl Biquad {
    fn set(&mut self, shape: Shape, freq: f32, q: f32, db: f32, sr: f32) {
        let a = 10f32.powf(db / 40.0);
        let w = TAU * (freq / sr).min(0.49);
        let (sin, cos) = w.sin_cos();
        let alpha = sin / (2.0 * q);
        let (b0, b1, b2, a0, a1, a2) = match shape {
            Shape::Peak => (
                1.0 + alpha * a,
                -2.0 * cos,
                1.0 - alpha * a,
                1.0 + alpha / a,
                -2.0 * cos,
                1.0 - alpha / a,
            ),
            Shape::LowShelf => {
                let s = 2.0 * a.sqrt() * alpha;
                (
                    a * ((a + 1.0) - (a - 1.0) * cos + s),
                    2.0 * a * ((a - 1.0) - (a + 1.0) * cos),
                    a * ((a + 1.0) - (a - 1.0) * cos - s),
                    (a + 1.0) + (a - 1.0) * cos + s,
                    -2.0 * ((a - 1.0) + (a + 1.0) * cos),
                    (a + 1.0) + (a - 1.0) * cos - s,
                )
            }
            Shape::HighShelf => {
                let s = 2.0 * a.sqrt() * alpha;
                (
                    a * ((a + 1.0) + (a - 1.0) * cos + s),
                    -2.0 * a * ((a - 1.0) + (a + 1.0) * cos),
                    a * ((a + 1.0) + (a - 1.0) * cos - s),
                    (a + 1.0) - (a - 1.0) * cos + s,
                    2.0 * ((a - 1.0) - (a + 1.0) * cos),
                    (a + 1.0) - (a - 1.0) * cos - s,
                )
            }
        };
        self.b0 = b0 / a0;
        self.b1 = b1 / a0;
        self.b2 = b2 / a0;
        self.a1 = a1 / a0;
        self.a2 = a2 / a0;
    }

    #[inline]
    fn run(&mut self, c: usize, x: f32) -> f32 {
        let y = self.b0 * x + self.z1[c];
        self.z1[c] = self.b1 * x - self.a1 * y + self.z2[c];
        self.z2[c] = self.b2 * x - self.a2 * y;
        y
    }
}

#[derive(Debug, Clone)]
struct Eq3 {
    bands: [Biquad; 3],
}

impl Eq3 {
    fn set(&mut self, low: f32, mid: f32, high: f32, sr: f32) {
        let c = |v: f32| v.clamp(-18.0, 18.0);
        self.bands[0].set(Shape::LowShelf, 200.0, 0.707, c(low), sr);
        self.bands[1].set(Shape::Peak, 1_000.0, 0.707, c(mid), sr);
        self.bands[2].set(Shape::HighShelf, 5_000.0, 0.707, c(high), sr);
    }

    #[inline]
    fn process(&mut self, l: f32, r: f32) -> (f32, f32) {
        let (mut l, mut r) = (l, r);
        for b in &mut self.bands {
            l = b.run(0, l);
            r = b.run(1, r);
        }
        (l, r)
    }
}

#[derive(Debug, Clone, Default)]
struct Compressor {
    threshold_db: f32,
    slope: f32,
    attack: f32,
    release: f32,
    makeup: f32,
    /// Smoothed gain reduction, dB (≤ 0).
    reduction: f32,
}

impl Compressor {
    fn set(&mut self, t: f32, ratio: f32, attack: f32, release: f32, makeup: f32, sr: f32) {
        self.threshold_db = t.clamp(-60.0, 0.0);
        self.slope = 1.0 - 1.0 / ratio.clamp(1.0, 20.0);
        self.attack = smooth_coef(attack.clamp(0.0001, 1.0), sr);
        self.release = smooth_coef(release.clamp(0.005, 3.0), sr);
        self.makeup = db_to_gain(makeup.clamp(0.0, 24.0));
    }

    #[inline]
    fn process(&mut self, l: f32, r: f32) -> (f32, f32) {
        self.process_keyed(l, r, l, r)
    }

    /// Compresses `l`/`r` by the level of the key signal `kl`/`kr`.
    #[inline]
    fn process_keyed(&mut self, l: f32, r: f32, kl: f32, kr: f32) -> (f32, f32) {
        let level = gain_to_db(kl.abs().max(kr.abs()));
        let target = -(level - self.threshold_db).max(0.0) * self.slope;
        let coef = if target < self.reduction {
            self.attack
        } else {
            self.release
        };
        self.reduction = target + coef * (self.reduction - target);
        let g = db_to_gain(self.reduction) * self.makeup;
        (l * g, r * g)
    }
}

#[derive(Debug, Clone)]
struct Delay {
    buf: [Vec<f32>; 2],
    pos: usize,
    time: usize,
    feedback: f32,
    mix: f32,
}

impl Delay {
    fn set(&mut self, time: f32, feedback: f32, mix: f32, sr: f32) {
        let max = self.buf[0].len().saturating_sub(1).max(1);
        self.time = ((time.clamp(0.001, MAX_DELAY_SECONDS) * sr) as usize).clamp(1, max);
        self.feedback = feedback.clamp(0.0, 0.95);
        self.mix = mix.clamp(0.0, 1.0);
    }

    #[inline]
    fn process(&mut self, l: f32, r: f32) -> (f32, f32) {
        let len = self.buf[0].len();
        let read = (self.pos + len - self.time) % len;
        let (dl, dr) = (self.buf[0][read], self.buf[1][read]);
        self.buf[0][self.pos] = l + dl * self.feedback;
        self.buf[1][self.pos] = r + dr * self.feedback;
        self.pos = (self.pos + 1) % len;
        (
            l * (1.0 - self.mix) + dl * self.mix,
            r * (1.0 - self.mix) + dr * self.mix,
        )
    }
}

/// Freeverb comb filter with one-pole damping in the loop.
#[derive(Debug, Clone)]
struct Comb {
    buf: Vec<f32>,
    pos: usize,
    store: f32,
}

impl Comb {
    #[inline]
    fn run(&mut self, x: f32, feedback: f32, damp: f32) -> f32 {
        let y = self.buf[self.pos];
        self.store = y * (1.0 - damp) + self.store * damp;
        self.buf[self.pos] = x + self.store * feedback;
        self.pos = (self.pos + 1) % self.buf.len();
        y
    }
}

#[derive(Debug, Clone)]
struct Allpass {
    buf: Vec<f32>,
    pos: usize,
}

impl Allpass {
    #[inline]
    fn run(&mut self, x: f32) -> f32 {
        let b = self.buf[self.pos];
        self.buf[self.pos] = x + b * 0.5;
        self.pos = (self.pos + 1) % self.buf.len();
        b - x
    }
}

const COMB_TUNING: [usize; 8] = [1116, 1188, 1277, 1356, 1422, 1491, 1557, 1617];
const ALLPASS_TUNING: [usize; 4] = [556, 441, 341, 225];
const STEREO_SPREAD: usize = 23;

#[derive(Debug, Clone)]
struct Reverb {
    combs: [Vec<Comb>; 2],
    allpasses: [Vec<Allpass>; 2],
    feedback: f32,
    damp: f32,
    mix: f32,
}

impl Reverb {
    fn new(sr: f32) -> Self {
        let scale = sr / 44_100.0;
        let len = |n: usize, spread: usize| (((n + spread) as f32 * scale) as usize).max(1);
        let combs = |s| {
            COMB_TUNING
                .iter()
                .map(|&n| Comb {
                    buf: vec![0.0; len(n, s)],
                    pos: 0,
                    store: 0.0,
                })
                .collect()
        };
        let allpasses = |s| {
            ALLPASS_TUNING
                .iter()
                .map(|&n| Allpass {
                    buf: vec![0.0; len(n, s)],
                    pos: 0,
                })
                .collect()
        };
        Self {
            combs: [combs(0), combs(STEREO_SPREAD)],
            allpasses: [allpasses(0), allpasses(STEREO_SPREAD)],
            feedback: 0.84,
            damp: 0.2,
            mix: 0.25,
        }
    }

    fn set(&mut self, size: f32, damping: f32, mix: f32) {
        self.feedback = 0.7 + 0.28 * size.clamp(0.0, 1.0);
        self.damp = 0.4 * damping.clamp(0.0, 1.0);
        self.mix = mix.clamp(0.0, 1.0);
    }

    #[inline]
    fn process(&mut self, l: f32, r: f32) -> (f32, f32) {
        let input = (l + r) * 0.015;
        let mut out = [0.0f32; 2];
        for (c, o) in out.iter_mut().enumerate() {
            let mut acc = 0.0;
            for comb in &mut self.combs[c] {
                acc += comb.run(input, self.feedback, self.damp);
            }
            for ap in &mut self.allpasses[c] {
                acc = ap.run(acc);
            }
            *o = acc;
        }
        (
            l * (1.0 - self.mix) + out[0] * self.mix * 3.0,
            r * (1.0 - self.mix) + out[1] * self.mix * 3.0,
        )
    }
}

#[derive(Debug, Clone, Default)]
struct Limiter {
    ceiling: f32,
    release: f32,
    gain: f32,
}

impl Limiter {
    fn set(&mut self, ceiling_db: f32, sr: f32) {
        self.ceiling = db_to_gain(ceiling_db.clamp(-24.0, 0.0));
        self.release = smooth_coef(0.08, sr);
        if self.gain == 0.0 {
            self.gain = 1.0;
        }
    }

    #[inline]
    fn process(&mut self, l: f32, r: f32) -> (f32, f32) {
        let peak = l.abs().max(r.abs());
        let needed = if peak > self.ceiling {
            self.ceiling / peak
        } else {
            1.0
        };
        // Instant attack, smooth release towards unity.
        self.gain = if needed < self.gain {
            needed
        } else {
            needed + self.release * (self.gain - needed)
        };
        let c = self.ceiling;
        ((l * self.gain).clamp(-c, c), (r * self.gain).clamp(-c, c))
    }
}

#[derive(Debug, Clone)]
enum State {
    Eq3(Eq3),
    Compressor(Compressor),
    Delay(Delay),
    Reverb(Box<Reverb>),
    Limiter(Limiter),
}

/// A live effect instance: parameters plus its DSP state and buffers.
#[derive(Debug, Clone)]
pub struct EffectUnit {
    params: EffectParams,
    sample_rate: f32,
    state: State,
}

impl EffectUnit {
    /// Creates the effect and allocates its buffers. Call off the audio thread.
    pub fn new(params: EffectParams, sample_rate: f32) -> Self {
        let sr = sample_rate.max(1.0);
        let state = match params {
            EffectParams::Eq3 { .. } => State::Eq3(Eq3 {
                bands: [Biquad::default(); 3],
            }),
            EffectParams::Compressor { .. } => State::Compressor(Compressor::default()),
            EffectParams::Delay { .. } => {
                let len = (MAX_DELAY_SECONDS * sr) as usize + 1;
                State::Delay(Delay {
                    buf: [vec![0.0; len], vec![0.0; len]],
                    pos: 0,
                    time: 1,
                    feedback: 0.0,
                    mix: 0.0,
                })
            }
            EffectParams::Reverb { .. } => State::Reverb(Box::new(Reverb::new(sr))),
            EffectParams::Limiter { .. } => State::Limiter(Limiter::default()),
        };
        let mut unit = Self {
            params,
            sample_rate: sr,
            state,
        };
        unit.apply(params);
        unit
    }

    /// Current parameters.
    pub fn params(&self) -> &EffectParams {
        &self.params
    }

    /// Updates parameters in place. Returns `false` (and changes nothing) if `params` is a
    /// different kind of effect, which needs a new unit. Never allocates.
    pub fn set_params(&mut self, params: EffectParams) -> bool {
        if !self.params.same_kind(&params) {
            return false;
        }
        if self.params != params {
            self.apply(params);
        }
        true
    }

    fn apply(&mut self, params: EffectParams) {
        let sr = self.sample_rate;
        self.params = params;
        match (&mut self.state, params) {
            (
                State::Eq3(e),
                EffectParams::Eq3 {
                    low_db,
                    mid_db,
                    high_db,
                },
            ) => e.set(low_db, mid_db, high_db, sr),
            (
                State::Compressor(c),
                EffectParams::Compressor {
                    threshold_db,
                    ratio,
                    attack,
                    release,
                    makeup_db,
                },
            ) => c.set(threshold_db, ratio, attack, release, makeup_db, sr),
            (
                State::Delay(d),
                EffectParams::Delay {
                    time,
                    feedback,
                    mix,
                },
            ) => d.set(time, feedback, mix, sr),
            (State::Reverb(r), EffectParams::Reverb { size, damping, mix }) => {
                r.set(size, damping, mix);
            }
            (State::Limiter(l), EffectParams::Limiter { ceiling_db }) => l.set(ceiling_db, sr),
            _ => {}
        }
    }

    /// Processes one stereo frame.
    #[inline]
    pub fn process(&mut self, l: f32, r: f32) -> (f32, f32) {
        match &mut self.state {
            State::Eq3(e) => e.process(l, r),
            State::Compressor(c) => c.process(l, r),
            State::Delay(d) => d.process(l, r),
            State::Reverb(v) => v.process(l, r),
            State::Limiter(m) => m.process(l, r),
        }
    }

    /// Processes one stereo frame with a sidechain key. Only a compressor listens to the
    /// key (its gain reduction follows the key's level); every other effect ignores it.
    #[inline]
    pub fn process_keyed(&mut self, l: f32, r: f32, kl: f32, kr: f32) -> (f32, f32) {
        match &mut self.state {
            State::Compressor(c) => c.process_keyed(l, r, kl, kr),
            _ => self.process(l, r),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f32 = 48_000.0;

    fn sine(freq: f32, sr: f32, n: usize) -> Vec<f32> {
        (0..n).map(|i| (TAU * freq * i as f32 / sr).sin()).collect()
    }

    fn rms(unit: &mut EffectUnit, input: &[f32]) -> f32 {
        let out: Vec<f32> = input.iter().map(|&x| unit.process(x, x).0).collect();
        let tail = &out[out.len() / 2..];
        (tail.iter().map(|v| v * v).sum::<f32>() / tail.len() as f32).sqrt()
    }

    fn eq(low: f32, mid: f32, high: f32) -> EffectUnit {
        EffectUnit::new(
            EffectParams::Eq3 {
                low_db: low,
                mid_db: mid,
                high_db: high,
            },
            SR,
        )
    }

    #[test]
    fn flat_eq_is_transparent_and_bands_boost() {
        let lowtone = sine(80.0, SR, 48_000);
        let hightone = sine(10_000.0, SR, 48_000);
        let flat = rms(&mut eq(0.0, 0.0, 0.0), &lowtone);
        assert!(
            (flat - std::f32::consts::FRAC_1_SQRT_2).abs() < 0.01,
            "{flat}"
        );
        let boosted = rms(&mut eq(12.0, 0.0, 0.0), &lowtone);
        assert!(gain_to_db(boosted / flat) > 10.0);
        let cut = rms(&mut eq(0.0, 0.0, -12.0), &hightone);
        assert!(gain_to_db(cut / flat) < -10.0);
    }

    #[test]
    fn compressor_reduces_loud_signals_only() {
        let params = EffectParams::Compressor {
            threshold_db: -20.0,
            ratio: 4.0,
            attack: 0.001,
            release: 0.05,
            makeup_db: 0.0,
        };
        let loud = sine(200.0, SR, 48_000);
        let quiet: Vec<f32> = loud.iter().map(|v| v * 0.01).collect();
        let loud_out = rms(&mut EffectUnit::new(params, SR), &loud);
        let quiet_out = rms(&mut EffectUnit::new(params, SR), &quiet);
        assert!(gain_to_db(loud_out / std::f32::consts::FRAC_1_SQRT_2) < -10.0);
        assert!((quiet_out / (0.01 * std::f32::consts::FRAC_1_SQRT_2) - 1.0).abs() < 0.02);
    }

    #[test]
    fn delay_echoes_after_its_time() {
        let mut d = EffectUnit::new(
            EffectParams::Delay {
                time: 0.01,
                feedback: 0.5,
                mix: 1.0,
            },
            SR,
        );
        let mut out = Vec::new();
        for i in 0..2_000 {
            let x = if i == 0 { 1.0 } else { 0.0 };
            out.push(d.process(x, x).0);
        }
        assert_eq!(out[480], 1.0);
        assert_eq!(out[960], 0.5);
        assert_eq!(out[100], 0.0);
    }

    #[test]
    fn reverb_has_a_decaying_tail() {
        let mut v = EffectUnit::new(
            EffectParams::Reverb {
                size: 0.8,
                damping: 0.3,
                mix: 1.0,
            },
            SR,
        );
        let mut out = Vec::new();
        for i in 0..96_000 {
            let x = if i == 0 { 1.0 } else { 0.0 };
            out.push(v.process(x, x).0.abs());
        }
        let early: f32 = out[2_000..12_000].iter().sum();
        let late: f32 = out[80_000..90_000].iter().sum();
        assert!(early > 0.01, "tail exists");
        assert!(late < early * 0.2, "tail decays");
        assert!(out.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn limiter_never_exceeds_the_ceiling() {
        let mut m = EffectUnit::new(EffectParams::Limiter { ceiling_db: -1.0 }, SR);
        let ceiling = db_to_gain(-1.0);
        for i in 0..10_000 {
            let x = 4.0 * (i as f32 * 0.05).sin();
            let (l, r) = m.process(x, -x);
            assert!(l.abs() <= ceiling + 1e-6 && r.abs() <= ceiling + 1e-6);
        }
        // Quiet material passes untouched once the gain has recovered.
        for _ in 0..48_000 {
            m.process(0.1, 0.1);
        }
        let (l, _) = m.process(0.1, 0.1);
        assert!((l - 0.1).abs() < 1e-3, "{l}");
    }

    #[test]
    fn set_params_rejects_other_kinds_and_keeps_state() {
        let mut d = EffectUnit::new(
            EffectParams::Delay {
                time: 0.5,
                feedback: 0.2,
                mix: 0.5,
            },
            SR,
        );
        assert!(!d.set_params(EffectParams::Limiter { ceiling_db: 0.0 }));
        assert!(d.set_params(EffectParams::Delay {
            time: 0.25,
            feedback: 0.2,
            mix: 0.5,
        }));
        assert!(
            matches!(d.params(), EffectParams::Delay { time, .. } if (*time - 0.25).abs() < 1e-6)
        );
    }

    #[test]
    fn keyed_compressor_ducks_by_the_key_level() {
        let mut c = EffectUnit::new(
            EffectParams::Compressor {
                threshold_db: -30.0,
                ratio: 20.0,
                attack: 0.0001,
                release: 0.1,
                makeup_db: 0.0,
            },
            SR,
        );
        // Quiet signal, loud key: heavy reduction.
        let mut out = 0.0;
        for _ in 0..2000 {
            out = c.process_keyed(0.01, 0.01, 1.0, 1.0).0;
        }
        assert!(out < 0.001, "ducked to {out}");
        // Silent key: the signal passes (after release).
        for _ in 0..48_000 {
            out = c.process_keyed(0.01, 0.01, 0.0, 0.0).0;
        }
        assert!((out - 0.01).abs() < 1e-4, "recovered to {out}");
    }
}
