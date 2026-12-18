//! The sample browser panel and the session sample cache.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use egui::{RichText, Ui};
use nomus_core::{Channel, ChannelId, Command, Instrument};
use nomus_engine::SampleData;

use super::Shell;

/// Most entries listed for one folder (keeps huge folders from stalling a frame).
const MAX_ENTRIES: usize = 2_000;

/// Decodes audio files for the sampler. Implemented by the app (on top of `nomus-io`), so
/// the UI crate does not depend on device or codec libraries.
pub trait SampleBackend {
    /// Decodes `path` to stereo at the engine sample rate.
    fn load(&self, path: &Path) -> Result<SampleData, String>;
    /// `true` if the browser should list `path` as a sample.
    fn is_audio_file(&self, path: &Path) -> bool;
}

#[derive(Debug, Clone)]
struct Entry {
    name: String,
    path: PathBuf,
    is_dir: bool,
}

/// Browser and sample-cache state owned by the shell.
#[derive(Default)]
pub(super) struct BrowserState {
    backend: Option<Box<dyn SampleBackend>>,
    root: Option<PathBuf>,
    dir: Option<PathBuf>,
    /// Listing of `dir`; refreshed only when the folder changes (no per-frame I/O).
    entries: Option<Vec<Entry>>,
    selected: Option<PathBuf>,
    /// Every sample loaded this session (`None` = failed). Never evicted, so the audio
    /// thread never drops the last reference to a sample (ADR 0007).
    cache: HashMap<PathBuf, Option<Arc<SampleData>>>,
}

impl std::fmt::Debug for BrowserState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BrowserState")
            .field("backend", &self.backend.is_some())
            .field("dir", &self.dir)
            .field("cached", &self.cache.len())
            .finish_non_exhaustive()
    }
}

impl Shell {
    /// Enables the sampler and browser. `root` is the folder the browser starts in.
    pub fn set_sample_backend(&mut self, backend: Box<dyn SampleBackend>, root: Option<PathBuf>) {
        self.browser.backend = Some(backend);
        self.browser.dir.clone_from(&root);
        self.browser.root = root;
        self.browser.entries = None;
        self.plan_dirty = true;
    }

    /// Absolute path of a sampler `path`, which may be relative to the project file.
    pub(super) fn resolve_sample_path(&self, path: &str) -> PathBuf {
        let p = Path::new(path);
        match self.project_path().and_then(Path::parent) {
            Some(base) if p.is_relative() => base.join(p),
            _ => p.to_path_buf(),
        }
    }

    /// The decoded sample at `path`, loading and caching it on first use.
    pub(super) fn sample(&mut self, path: &Path) -> Option<Arc<SampleData>> {
        if let Some(cached) = self.browser.cache.get(path) {
            return cached.clone();
        }
        let backend = self.browser.backend.as_ref()?;
        let loaded = match backend.load(path) {
            Ok(data) => Some(Arc::new(data)),
            Err(e) => {
                tracing::warn!(path = %path.display(), error = %e, "sample load failed");
                self.notify(format!("Could not load sample: {e}"), true);
                None
            }
        };
        self.browser
            .cache
            .insert(path.to_path_buf(), loaded.clone());
        loaded
    }

    /// Loads every sampler channel's and audio clip's file into the cache, then returns a lookup for
    /// [`nomus_engine::RenderPlan::compile_with`].
    pub(super) fn sample_lookup(&mut self) -> HashMap<String, Arc<SampleData>> {
        let mut paths: Vec<String> = self
            .project
            .channels
            .iter()
            .filter_map(|c| match &c.instrument {
                Instrument::Sampler { path } => Some(path.clone()),
                _ => None,
            })
            .collect();
        paths.extend(
            self.project
                .playlist
                .clips
                .iter()
                .filter_map(|c| match &c.source {
                    nomus_core::ClipSource::Audio { path } => Some(path.clone()),
                    nomus_core::ClipSource::Pattern(_)
                    | nomus_core::ClipSource::Automation { .. } => None,
                }),
        );
        paths.sort_unstable();
        paths.dedup();
        let mut out = HashMap::new();
        for path in paths {
            let resolved = self.resolve_sample_path(&path);
            if let Some(s) = self.sample(&resolved) {
                out.insert(path, s);
            }
        }
        out
    }

    fn preview(&mut self, path: &Path) {
        if let Some(s) = self.sample(path) {
            self.send(nomus_engine::EngineCommand::Preview(Some(s)));
        }
    }

    pub(super) fn add_sampler_channel(&mut self, path: &Path) {
        let name = path
            .file_stem()
            .map_or_else(|| "Sample".into(), |s| s.to_string_lossy().into_owned());
        let channel = Channel::new(
            ChannelId(self.project.next_id),
            name,
            Instrument::Sampler {
                path: path.to_string_lossy().into_owned(),
            },
        );
        let index = self.project.channels.len();
        self.edit(Command::AddChannel {
            index,
            channel,
            rows: Vec::new(),
            notes: Vec::new(),
        });
    }

    /// Whether `path` is an audio file the sample backend can load.
    pub(super) fn is_audio_file(&self, path: &Path) -> bool {
        self.browser
            .backend
            .as_ref()
            .is_some_and(|b| b.is_audio_file(path))
    }

    /// The file currently selected in the browser.
    pub(super) fn selected_sample(&self) -> Option<&Path> {
        self.browser.selected.as_deref()
    }

    fn list_dir(&self, dir: &Path) -> Vec<Entry> {
        let Some(backend) = self.browser.backend.as_ref() else {
            return Vec::new();
        };
        let Ok(read) = std::fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut entries: Vec<Entry> = read
            .filter_map(Result::ok)
            .filter_map(|e| {
                let path = e.path();
                let name = e.file_name().to_string_lossy().into_owned();
                if name.starts_with('.') {
                    return None;
                }
                let is_dir = path.is_dir();
                (is_dir || backend.is_audio_file(&path)).then_some(Entry { name, path, is_dir })
            })
            .take(MAX_ENTRIES)
            .collect();
        entries.sort_by(|a, b| {
            b.is_dir
                .cmp(&a.is_dir)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        entries
    }

    /// The folder tree and file list.
    pub(super) fn sample_browser(&mut self, ui: &mut Ui) {
        let p = self.palette;
        if self.browser.backend.is_none() {
            ui.label(RichText::new("Samples unavailable.").color(p.text_muted));
            return;
        }
        let Some(dir) = self.browser.dir.clone() else {
            ui.label(RichText::new("No sample folder.").color(p.text_muted));
            return;
        };
        if self.browser.entries.is_none() {
            self.browser.entries = Some(self.list_dir(&dir));
        }
        let at_root = self.browser.root.as_deref() == Some(dir.as_path());
        let mut go_to = None;
        ui.horizontal(|ui| {
            if ui
                .add_enabled(!at_root, egui::Button::new("..").small())
                .on_hover_text("Parent folder")
                .clicked()
            {
                go_to = dir.parent().map(Path::to_path_buf);
            }
            let name = dir
                .file_name()
                .map_or_else(|| dir.display().to_string(), |n| n.to_string_lossy().into());
            ui.label(RichText::new(name).color(p.text_primary).strong())
                .on_hover_text(dir.display().to_string());
        });
        let entries = self.browser.entries.clone().unwrap_or_default();
        let mut preview = None;
        let mut add = None;
        egui::ScrollArea::vertical()
            .max_height(ui.available_height() - 80.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                if entries.is_empty() {
                    ui.label(RichText::new("No audio files here.").color(p.text_muted));
                }
                for e in &entries {
                    if e.is_dir {
                        let r = ui.selectable_label(false, format!("{}/", e.name));
                        if r.clicked() {
                            go_to = Some(e.path.clone());
                        }
                    } else {
                        let selected = self.browser.selected.as_ref() == Some(&e.path);
                        let r = ui
                            .selectable_label(selected, e.name.as_str())
                            .on_hover_text("Click to preview, double-click to add to the rack");
                        if r.clicked() {
                            preview = Some(e.path.clone());
                        }
                        if r.double_clicked() {
                            add = Some(e.path.clone());
                        }
                        r.context_menu(|ui| {
                            if ui.button("Add to Channel Rack").clicked() {
                                add = Some(e.path.clone());
                                ui.close();
                            }
                        });
                    }
                }
            });
        if let Some(d) = go_to {
            self.browser.dir = Some(d);
            self.browser.entries = None;
        }
        if let Some(path) = preview {
            self.browser.selected = Some(path.clone());
            self.preview(&path);
        }
        if let Some(path) = add {
            self.add_sampler_channel(&path);
        }
    }
}
