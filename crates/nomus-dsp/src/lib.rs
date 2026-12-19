//! Built-in Nomus instruments and effects, plus shared DSP primitives.
//!
//! Every processor here is allocation-free after construction, never locks and never
//! panics, so it can run on the audio thread.

mod click;
mod drum;
mod fx;
mod rng;
mod sampler;
mod synth;

pub use click::Click;
pub use drum::{DrumKind, DrumVoice};
pub use fx::{EffectParams, EffectUnit, MAX_DELAY_SECONDS};
pub use rng::Noise;
pub use sampler::{ClipEnvelope, SampleData, SamplerVoice};
pub use synth::{OscSettings, POLYPHONY, Synth, SynthSettings, Wave};

/// Converts a MIDI note number to a frequency in Hz (A4 = 69 = 440 Hz).
pub fn midi_to_hz(note: f32) -> f32 {
    440.0 * ((note - 69.0) / 12.0).exp2()
}

/// Per-sample multiplier for an exponential decay reaching −60 dB after `seconds`.
pub fn decay_coef(seconds: f32, sample_rate: f32) -> f32 {
    if seconds <= 0.0 || sample_rate <= 0.0 {
        return 0.0;
    }
    // 10^(-3 / (t * sr)) = exp(-6.9078 / (t * sr))
    (-6.907_755 / (seconds * sample_rate)).exp()
}
