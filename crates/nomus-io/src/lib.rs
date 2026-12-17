//! Audio device, MIDI and file I/O for Nomus.
//!
//! - the real-time audio output stream (cpal) that drives the engine;
//! - audio file decoding and resampling for the sampler and browser.

mod output;
mod sample;

pub use output::{AudioOutput, OutputError};
pub use sample::{AUDIO_EXTENSIONS, MAX_SAMPLE_SECONDS, SampleError, is_audio_file, load_sample};
