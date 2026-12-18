//! Audio device, MIDI and file I/O for Nomus.
//!
//! - the real-time audio output stream (cpal) that drives the engine;
//! - audio file decoding and resampling for the sampler and browser;
//! - offline WAV mixdown;
//! - MIDI keyboard input.

mod export;
mod midi;
mod output;
mod record;
mod sample;

pub use export::{
    BitDepth, Container, ExportError, ExportJob, export, export_stems, export_stems_with,
    export_wav, export_with, write_flac, write_wav,
};
pub use midi::{MidiInputs, parse_midi};
pub use output::{AudioOutput, OutputError};
pub use record::{RecordError, RecordedTake, Recording};
pub use sample::{AUDIO_EXTENSIONS, MAX_SAMPLE_SECONDS, SampleError, is_audio_file, load_sample};
