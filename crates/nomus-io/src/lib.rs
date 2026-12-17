//! Audio device, MIDI and file I/O for Nomus.
//!
//! Currently: the real-time audio output stream (cpal) that drives the engine.

mod output;

pub use output::{AudioOutput, OutputError};
