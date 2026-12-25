//! CLAP and VST3 plugin hosting for Nomus.
//!
//! It finds CLAP bundles in the standard locations, lists the plugins they contain, and
//! runs plugin instances ([`HostedPlugin`], [`ClapProcessor`]). Loading a bundle runs its
//! code in-process; a crashing plugin can take the app down, so scanning happens on
//! demand (not at start-up) and results are meant to be cached by the caller.
//!
//! VST3 hosting lives in [`vst3`]; [`PluginProcessor`] lets the engine run either kind.

use std::ffi::{CStr, CString, OsStr};
use std::path::{Path, PathBuf};

pub use clack_host::entry::PluginEntry;
use thiserror::Error;

mod editor;
mod host;
pub mod vst3;

pub use host::{
    ClapProcessor, HostRequests, HostedPlugin, MAX_BLOCK, NoteEvent, ParamChange, ParamInfo,
    Transport,
};

/// The audio-thread half of a plugin of either format.
#[derive(Debug)]
pub enum PluginProcessor {
    /// A CLAP plugin.
    Clap(ClapProcessor),
    /// A VST3 plugin.
    Vst3(vst3::Vst3Processor),
}

impl From<ClapProcessor> for PluginProcessor {
    fn from(p: ClapProcessor) -> Self {
        Self::Clap(p)
    }
}

impl From<vst3::Vst3Processor> for PluginProcessor {
    fn from(p: vst3::Vst3Processor) -> Self {
        Self::Vst3(p)
    }
}

impl PluginProcessor {
    /// Processes one stereo block in place; see [`ClapProcessor::process_with`].
    /// Parameter values are plain values within the ranges [`ParamInfo`] reported.
    pub fn process_with(
        &mut self,
        left: &mut [f32],
        right: &mut [f32],
        notes: &[NoteEvent],
        params: &[ParamChange],
    ) {
        match self {
            Self::Clap(p) => p.process_with(left, right, notes, params),
            Self::Vst3(p) => p.process_with(left, right, notes, params),
        }
    }

    /// Tells the plugin where the song is at the start of the next block. Real-time safe.
    pub fn set_transport(&mut self, transport: &Transport) {
        match self {
            Self::Clap(p) => p.set_transport(transport),
            Self::Vst3(p) => p.set_transport(transport),
        }
    }

    /// Processes one stereo block in place with note events only.
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32], notes: &[NoteEvent]) {
        self.process_with(left, right, notes, &[]);
    }
}

/// What a plugin is for, from its CLAP features (or VST3 sub-categories).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginKind {
    /// Generates audio from notes (`instrument`).
    Instrument,
    /// Processes audio (`audio-effect`, `analyzer`).
    Effect,
    /// Anything else (note effects, utilities).
    Other,
}

/// One plugin found in a bundle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginInfo {
    /// Stable CLAP identifier, e.g. `com.example.synth`.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Vendor, possibly empty.
    pub vendor: String,
    /// Version string, possibly empty.
    pub version: String,
    /// CLAP feature tags.
    pub features: Vec<String>,
    /// Instrument, effect or other.
    pub kind: PluginKind,
    /// The bundle file (or macOS bundle directory) it came from.
    pub bundle: PathBuf,
}

/// Why a bundle could not be scanned.
#[derive(Debug, Error)]
pub enum ScanError {
    /// The bundle failed to load or initialize.
    #[error("cannot load {path}: {message}")]
    Load {
        /// Bundle path.
        path: PathBuf,
        /// Underlying error.
        message: String,
    },
    /// The plugin could not be created or activated.
    #[error("cannot start plugin {id}: {message}")]
    Instantiate {
        /// Plugin id.
        id: String,
        /// Underlying error.
        message: String,
    },
    /// The plugin failed to save or load its state.
    #[error("plugin state: {0}")]
    State(String),
    /// The plugin's editor window could not be opened.
    #[error("plugin editor: {0}")]
    Editor(String),
}

/// Directories searched for `.clap` bundles, in order: entries of the `CLAP_PATH`
/// environment variable, then the per-user and system locations of the CLAP standard
/// for this OS. Directories that do not exist are included; [`find_bundles`] skips them.
pub fn search_paths() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("CLAP_PATH")
        .map(|v| std::env::split_paths(&v).collect())
        .unwrap_or_default();
    let home = std::env::var_os("HOME").map(PathBuf::from);
    if cfg!(target_os = "macos") {
        if let Some(h) = &home {
            dirs.push(h.join("Library/Audio/Plug-Ins/CLAP"));
        }
        dirs.push(PathBuf::from("/Library/Audio/Plug-Ins/CLAP"));
    } else if cfg!(windows) {
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            dirs.push(
                PathBuf::from(local)
                    .join("Programs")
                    .join("Common")
                    .join("CLAP"),
            );
        }
        if let Some(common) = std::env::var_os("COMMONPROGRAMFILES") {
            dirs.push(PathBuf::from(common).join("CLAP"));
        }
    } else {
        if let Some(h) = &home {
            dirs.push(h.join(".clap"));
        }
        dirs.push(PathBuf::from("/usr/lib/clap"));
    }
    dirs
}

/// Most directory levels [`find_bundles`] descends below each search path.
const MAX_DEPTH: usize = 8;

/// Finds `.clap` bundles under `dirs`, recursively, sorted and without duplicates. A
/// directory named `*.clap` (a macOS bundle) is returned as a bundle, not searched.
pub fn find_bundles(dirs: &[PathBuf]) -> Vec<PathBuf> {
    fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if is_clap_bundle(&path) {
                out.push(path);
            } else if depth < MAX_DEPTH && path.is_dir() {
                walk(&path, depth + 1, out);
            }
        }
    }
    let mut out = Vec::new();
    for dir in dirs {
        walk(dir, 0, &mut out);
    }
    out.sort();
    out.dedup();
    out
}

/// Loads the bundle at `path` and lists its plugins.
///
/// # Safety
///
/// This runs the bundle's initialization code in this process. The caller must trust
/// the file to be a well-behaved CLAP plugin.
pub unsafe fn scan_bundle(path: &Path) -> Result<Vec<PluginInfo>, ScanError> {
    // SAFETY: forwarded to the caller.
    let entry = unsafe { load_bundle(path) }?;
    Ok(describe(&entry, path))
}

/// Loads the bundle at `path` (for [`describe`] or [`HostedPlugin::new`]).
///
/// # Safety
///
/// Same as [`scan_bundle`]: this runs the bundle's initialization code.
pub unsafe fn load_bundle(path: &Path) -> Result<PluginEntry, ScanError> {
    // SAFETY: forwarded to the caller.
    unsafe { PluginEntry::load(path) }.map_err(|e| ScanError::Load {
        path: path.to_path_buf(),
        message: e.to_string(),
    })
}

/// Lists the plugins a loaded entry exposes.
pub fn describe(entry: &PluginEntry, bundle: &Path) -> Vec<PluginInfo> {
    let Some(factory) = entry.get_plugin_factory() else {
        return Vec::new();
    };
    factory
        .plugin_descriptors()
        .filter_map(|d| {
            let id = text(d.id())?;
            let features: Vec<String> = d
                .features()
                .map(|f| f.to_string_lossy().into_owned())
                .collect();
            let kind = if features.iter().any(|f| f == "instrument") {
                PluginKind::Instrument
            } else if features
                .iter()
                .any(|f| f == "audio-effect" || f == "analyzer")
            {
                PluginKind::Effect
            } else {
                PluginKind::Other
            };
            Some(PluginInfo {
                name: text(d.name()).unwrap_or_else(|| id.clone()),
                id,
                vendor: text(d.vendor()).unwrap_or_default(),
                version: text(d.version()).unwrap_or_default(),
                features,
                kind,
                bundle: bundle.to_path_buf(),
            })
        })
        .collect()
}

fn text(s: Option<&CStr>) -> Option<String> {
    s.map(|s| s.to_string_lossy().trim().to_owned())
        .filter(|s| !s.is_empty())
}

/// A bundle path as the C string CLAP entries expect.
pub fn bundle_c_path(path: &Path) -> Option<CString> {
    CString::new(path.as_os_str().as_encoded_bytes()).ok()
}

/// Whether `path` looks like a CLAP bundle by name.
pub fn is_clap_bundle(path: &Path) -> bool {
    path.extension().map(OsStr::to_ascii_lowercase).as_deref() == Some(OsStr::new("clap"))
}
