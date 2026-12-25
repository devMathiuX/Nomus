//! The Nomus real-time audio engine.
//!
//! The engine runs on the audio thread and must never allocate, lock, perform I/O or
//! panic there. It consumes an immutable, compiled [`RenderPlan`] derived from the
//! `nomus-core` model; it never reads the UI model directly.
//!
//! * [`Engine`] lives on the audio thread and implements [`Engine::process`].
//! * [`EngineHandle`] lives on the UI thread: it sends [`EngineCommand`]s, receives
//!   [`EngineEvent`]s and frees retired plans.
//! * [`render_offline`] runs the exact same code path faster than real time (export).
#![deny(missing_docs)]

mod delay;
mod denormal;
mod engine;
mod plan;
mod plugin;

pub use denormal::DenormalGuard;
pub use engine::{
    Engine, EngineCommand, EngineEvent, EngineHandle, FxSync, Garbage, MAX_PLUGINS, MidiEvent,
    NoPlugins, OfflinePlugins, STEP_KEY, render_offline, render_offline_steps, render_offline_with,
};
pub use nomus_dsp::SampleData;
pub use plan::{
    LaneTarget, MAX_CHANNELS, MAX_SONG_STEPS, MIXER_TRACKS, ParamOwner, PlanChannel, PlanClip,
    PlanLane, PlanMixer, PlanNote, PlanParam, PlanTrack, PlanVoice, RenderPlan, effect_params,
};
pub use plugin::PluginVoice;
