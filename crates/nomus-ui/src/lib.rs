//! The Nomus user interface, built on egui.
//!
//! * [`theme`]: the "Nomus Night" / "Nomus Paper" palettes, embedded fonts and egui style.
//! * [`logo`]: the step-grid "N" monogram, its signature beat animation and the app icon.
//! * [`widgets`]: arc knobs, step cells and transport glyphs.
//! * [`Shell`]: the main window layout.

pub mod i18n;
pub mod logo;
pub mod mark_geometry;
mod shell;
pub mod theme;
pub mod widgets;

pub use nomus_engine::{EngineHandle, PluginVoice, SampleData};
pub use shell::{
    ExportFormat, ExportPlugins, ExportSettings, FileRequest, Leave, LostTake, ParamListing,
    PluginBackend, PluginListing, RecordRequest, SampleBackend, Shell, Tab, UnsavedAnswer,
};
