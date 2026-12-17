//! The immutable render plan compiled from the project model.

use std::sync::Arc;

use nomus_core::{Instrument, PatternId, Project, SynthParams, Waveform};
use nomus_dsp::{DrumKind, OscSettings, SampleData, SynthSettings, Wave};

/// Maximum number of channels the engine renders (voices are preallocated for this many).
pub const MAX_CHANNELS: usize = 128;

/// What sound source a plan channel uses.
#[derive(Debug, Clone, PartialEq)]
pub enum PlanVoice {
    /// Built-in drum synth.
    Drum(DrumKind),
    /// Built-in subtractive synth (the step sequencer plays C5, MIDI 72).
    Synth(SynthSettings),
    /// Built-in one-shot sampler; `None` while the file is missing or failed to load.
    Sampler(Option<Arc<SampleData>>),
    /// Produces no sound.
    Silent,
}

/// One channel, ready to render.
#[derive(Debug, Clone, PartialEq)]
pub struct PlanChannel {
    /// Sound source.
    pub voice: PlanVoice,
    /// Left gain (volume × pan law, zero when muted or not soloed).
    pub gain_l: f32,
    /// Right gain.
    pub gain_r: f32,
    /// Per-step velocity, `0.0` for off steps; length = plan `length`.
    pub steps: Vec<f32>,
}

/// Everything the audio thread needs, precomputed off-thread.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderPlan {
    /// Tempo in BPM.
    pub bpm: f32,
    /// Swing `0.0..=1.0`: odd sixteenths are delayed by up to half a step.
    pub swing: f32,
    /// Pattern length in steps.
    pub length: u16,
    /// Beats per bar (time-signature numerator), for the metronome accent.
    pub beats_per_bar: u8,
    /// Channels in rack order (at most [`MAX_CHANNELS`]).
    pub channels: Vec<PlanChannel>,
}

impl Default for RenderPlan {
    fn default() -> Self {
        Self {
            bpm: 120.0,
            swing: 0.0,
            length: 16,
            beats_per_bar: 4,
            channels: Vec::new(),
        }
    }
}

/// Converts model synth parameters into DSP settings.
pub fn synth_settings(p: &SynthParams) -> SynthSettings {
    let wave = |w: Waveform| match w {
        Waveform::Saw => Wave::Saw,
        Waveform::Square => Wave::Square,
        Waveform::Triangle => Wave::Triangle,
        Waveform::Sine => Wave::Sine,
    };
    let osc = |o: &nomus_core::Oscillator| OscSettings {
        wave: wave(o.wave),
        octave: o.octave,
        detune: o.detune,
        level: o.level,
    };
    SynthSettings {
        osc1: osc(&p.osc1),
        osc2: osc(&p.osc2),
        cutoff: p.cutoff,
        resonance: p.resonance,
        attack: p.attack,
        decay: p.decay,
        sustain: p.sustain,
        release: p.release,
    }
}

impl RenderPlan {
    /// Compiles `pattern` of `project` into a plan, with sampler channels silent.
    /// Unknown patterns give an empty plan.
    pub fn compile(project: &Project, pattern: PatternId) -> Self {
        Self::compile_with(project, pattern, &|_| None)
    }

    /// Like [`compile`](Self::compile), resolving sampler paths with `samples`.
    ///
    /// The caller must keep every returned sample alive itself (e.g. in a cache) so the
    /// audio thread never drops the last reference.
    pub fn compile_with(
        project: &Project,
        pattern: PatternId,
        samples: &dyn Fn(&str) -> Option<Arc<SampleData>>,
    ) -> Self {
        let Some(pat) = project.pattern(pattern) else {
            return Self {
                bpm: project.bpm,
                swing: project.swing,
                ..Self::default()
            };
        };
        let channels = project
            .channels
            .iter()
            .take(MAX_CHANNELS)
            .map(|ch| {
                let voice = match &ch.instrument {
                    Instrument::Drum(nomus_core::DrumVoice::Kick) => {
                        PlanVoice::Drum(DrumKind::Kick)
                    }
                    Instrument::Drum(nomus_core::DrumVoice::Snare) => {
                        PlanVoice::Drum(DrumKind::Snare)
                    }
                    Instrument::Drum(nomus_core::DrumVoice::Hat) => PlanVoice::Drum(DrumKind::Hat),
                    Instrument::Synth(p) => PlanVoice::Synth(synth_settings(p)),
                    Instrument::Sampler { path } => PlanVoice::Sampler(samples(path)),
                };
                let gain = if project.is_audible(ch) {
                    ch.volume
                } else {
                    0.0
                };
                // Constant-power pan law.
                let angle = (ch.pan.clamp(-1.0, 1.0) + 1.0) * std::f32::consts::FRAC_PI_4;
                let steps = (0..pat.length)
                    .map(|i| {
                        let s = pat.step(ch.id, i);
                        if s.on {
                            f32::from(s.velocity) / 127.0
                        } else {
                            0.0
                        }
                    })
                    .collect();
                PlanChannel {
                    voice,
                    gain_l: gain * angle.cos() * std::f32::consts::SQRT_2,
                    gain_r: gain * angle.sin() * std::f32::consts::SQRT_2,
                    steps,
                }
            })
            .collect();
        Self {
            bpm: project.bpm,
            swing: project.swing,
            length: pat.length,
            beats_per_bar: project.time_signature.numerator.max(1),
            channels,
        }
    }
}
