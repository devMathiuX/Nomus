//! `nomus-core` is the single source of truth for a Nomus project.
//!
//! It contains the pure data model (project, channels, patterns, steps) and the
//! [`Command`] type through which **every** edit flows. Each command, when applied,
//! returns its exact inverse, which gives Nomus unlimited undo/redo via [`History`]
//! and makes edits replayable in tests.
//!
//! This crate knows nothing about audio devices, threads or the UI.
#![deny(missing_docs)]

mod command;
mod history;
mod model;

pub use command::{Command, CoreError};
pub use history::History;
pub use model::{
    AUTOMATION_MAX, AutomationPoint, AutomationTarget, CLIP_GAIN_MAX, CLIP_GAIN_MIN, Channel,
    ChannelId, Clip, ClipFine, ClipSource, Color, DEFAULT_STEPS, DrumVoice, Effect, FX_SLOTS,
    Instrument, MAX_BPM, MAX_KEY, MAX_SENDS, MAX_STEPS, MIN_BPM, MIXER_INSERTS, Mixer, MixerTrack,
    Note, NoteRow, Oscillator, PLAYLIST_TRACKS, Pattern, PatternId, Playlist, PlaylistTrack,
    PluginOwner, PluginState, Project, SlotSettings, Step, StepRow, SynthParams, TICKS_PER_STEP,
    TimeSignature, TrackSend, Waveform, normalize_clips, normalize_notes, normalize_points,
    retime_clips, variation_label,
};
