//! The sample browser panel and the session sample cache.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use egui::{RichText, Ui};
use nomus_core::{Channel, ChannelId, Command, Instrument};
use nomus_engine::SampleData;

use super::Shell;

/// Height of the selected-file panel under the list.
const INFO_H: f32 = 96.0;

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

/// Drag-and-drop payload: a sample file dragged out of the browser (onto the Playlist
/// or the Channel Rack).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DraggedSample(pub PathBuf);

/// Waveform overview: the loudest sample per bin, [`PEAK_BINS_PER_SECOND`] bins a second.
pub(super) type Peaks = Arc<Vec<f32>>;

/// Resolution of [`Peaks`].
pub(super) const PEAK_BINS_PER_SECOND: f32 = 200.0;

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
    /// Waveform overviews of cached samples, built on first draw.
    peaks: HashMap<PathBuf, Peaks>,
    /// File on the preview voice and the `egui` time its sound ends.
    previewing: Option<(PathBuf, f64)>,
    /// Common folders offered in the folder menu (Music, Downloads, …), from the app.
    places: Vec<(String, PathBuf)>,
    /// Folders the user added with "Choose folder…" (remembered in the settings).
    custom: Vec<PathBuf>,
    /// The folder the browser was showing last time (from the settings).
    saved_root: Option<PathBuf>,
}

impl BrowserState {
    /// Lets files that could not be loaded be tried again.
    pub(super) fn forget_failures(&mut self) {
        self.cache.retain(|_, sample| sample.is_some());
    }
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
    /// Enables the sampler and browser. `root` is the folder the browser starts in,
    /// unless the settings remember another one that still exists.
    pub fn set_sample_backend(&mut self, backend: Box<dyn SampleBackend>, root: Option<PathBuf>) {
        self.browser.backend = Some(backend);
        let root = self
            .browser
            .saved_root
            .clone()
            .filter(|p| p.is_dir())
            .or(root);
        self.browser.dir.clone_from(&root);
        self.browser.root = root;
        self.browser.entries = None;
        self.plan_dirty = true;
    }

    /// Common folders for the browser's folder menu, as (name, path).
    pub fn set_sample_places(&mut self, places: Vec<(String, PathBuf)>) {
        self.browser.places = places.into_iter().filter(|(_, p)| p.is_dir()).collect();
    }

    /// Opens `path` in the browser and keeps it in the folder menu (a folder the user
    /// picked with "Choose folder…").
    pub fn add_sample_folder(&mut self, path: PathBuf) {
        if !self.browser.custom.contains(&path) {
            self.browser.custom.push(path.clone());
        }
        self.open_sample_root(path);
    }

    /// Shows `path` as the browser's top folder.
    fn open_sample_root(&mut self, path: PathBuf) {
        self.stop_preview();
        self.browser.root = Some(path.clone());
        self.browser.dir = Some(path.clone());
        self.browser.saved_root = Some(path);
        self.browser.entries = None;
        self.keys.settings_changed = true;
    }

    /// The browser's settings lines: its folder and the folders the user added.
    pub(super) fn browser_settings(&self) -> String {
        use std::fmt::Write as _;
        let mut out = String::new();
        if let Some(root) = self
            .browser
            .root
            .as_ref()
            .or(self.browser.saved_root.as_ref())
        {
            let _ = writeln!(out, "sample_root = {}", root.display());
        }
        for f in &self.browser.custom {
            let _ = writeln!(out, "sample_folder = {}", f.display());
        }
        out
    }

    /// Restores [`Shell::browser_settings`].
    pub(super) fn load_browser_settings(&mut self, text: &str) {
        let values = |key: &str| {
            text.lines()
                .filter_map(|l| {
                    let (k, v) = l.split_once('=')?;
                    (k.trim() == key).then(|| PathBuf::from(v.trim()))
                })
                .collect::<Vec<_>>()
        };
        self.browser.custom = values("sample_folder");
        self.browser.saved_root = values("sample_root").pop();
    }

    /// The Settings window's list of added sample folders.
    pub(super) fn sample_folder_settings(&mut self, ui: &mut Ui) {
        let p = self.palette;
        if let Some(root) = &self.browser.root {
            ui.label(
                RichText::new(format!("Browsing: {}", root.display()))
                    .size(11.0)
                    .color(p.text_muted),
            );
        }
        let mut remove = None;
        for path in &self.browser.custom {
            ui.horizontal(|ui| {
                ui.label(path.display().to_string());
                if ui.small_button(crate::i18n::tr("Remove")).clicked() {
                    remove = Some(path.clone());
                }
            });
        }
        if let Some(path) = remove {
            self.browser.custom.retain(|p| *p != path);
            self.keys.settings_changed = true;
        }
        if ui.button(crate::i18n::tr("Add folder…")).clicked() {
            self.files.request = Some(super::FileRequest::ChooseSampleFolder);
        }
    }

    /// The folder menu: common places, added folders, and "Choose folder…".
    fn folder_menu(&mut self, ui: &mut Ui) {
        let p = self.palette;
        let r = super::widgets::glyph_button(ui, &p, super::widgets::Glyph::Folder, false, 22.0)
            .on_hover_text(crate::i18n::tr("Choose the folder to browse"));
        let mut open = None;
        let mut remove = None;
        egui::Popup::menu(&r).show(|ui| {
            ui.set_min_width(200.0);
            for (name, path) in &self.browser.places {
                if ui
                    .button(name.as_str())
                    .on_hover_text(path.display().to_string())
                    .clicked()
                {
                    open = Some(path.clone());
                }
            }
            if !self.browser.custom.is_empty() {
                ui.separator();
            }
            for path in &self.browser.custom {
                let name = path.file_name().map_or_else(
                    || path.display().to_string(),
                    |n| n.to_string_lossy().into(),
                );
                let b = ui.button(name).on_hover_text(path.display().to_string());
                if b.clicked() {
                    open = Some(path.clone());
                }
                b.context_menu(|ui| {
                    if ui.button(crate::i18n::tr("Remove from list")).clicked() {
                        remove = Some(path.clone());
                        ui.close();
                    }
                });
            }
            ui.separator();
            if ui.button(crate::i18n::tr("Choose folder…")).clicked() {
                self.files.request = Some(super::FileRequest::ChooseSampleFolder);
            }
        });
        if let Some(path) = open {
            self.open_sample_root(path);
        }
        if let Some(path) = remove {
            self.browser.custom.retain(|p| *p != path);
            self.keys.settings_changed = true;
        }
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
                self.notify(
                    crate::i18n::tr_with("Could not load sample: {}", &[&e]),
                    true,
                );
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

    fn preview(&mut self, path: &Path, now: f64) {
        if let Some(s) = self.sample(path) {
            let ends = now + f64::from(s.seconds());
            self.send(nomus_engine::EngineCommand::Preview(Some(s)));
            self.browser.previewing = Some((path.to_path_buf(), ends));
        }
    }

    /// Silences the browser preview, if one is playing.
    pub(super) fn stop_preview(&mut self) {
        if self.browser.previewing.take().is_some() {
            self.send(nomus_engine::EngineCommand::Preview(None));
        }
    }

    /// The file being previewed, while its sound lasts.
    fn previewing(&mut self, now: f64) -> Option<&Path> {
        if self
            .browser
            .previewing
            .as_ref()
            .is_some_and(|(_, end)| now >= *end)
        {
            self.browser.previewing = None;
        }
        self.browser.previewing.as_ref().map(|(p, _)| p.as_path())
    }

    /// Waveform overview of the sample at `path` (resolved), if it loads.
    pub(super) fn peaks(&mut self, path: &Path) -> Option<Peaks> {
        if let Some(p) = self.browser.peaks.get(path) {
            return Some(p.clone());
        }
        let sample = self.sample(path)?;
        let per_bin = ((sample.sample_rate as f32 / PEAK_BINS_PER_SECOND) as usize).max(1);
        let peaks: Vec<f32> = sample
            .left
            .chunks(per_bin)
            .zip(sample.right.chunks(per_bin))
            .map(|(l, r)| {
                l.iter()
                    .chain(r)
                    .fold(0.0f32, |m, s| m.max(s.abs()))
                    .min(1.0)
            })
            .collect();
        let peaks = Arc::new(peaks);
        self.browser.peaks.insert(path.to_path_buf(), peaks.clone());
        Some(peaks)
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

    /// The selected file: its name, length and format, and its waveform with the
    /// preview position. Click the waveform to listen.
    fn file_info(&mut self, ui: &mut Ui, now: f64) {
        let p = self.palette;
        let Some(path) = self.browser.selected.clone() else {
            ui.add_space(8.0);
            ui.label(
                RichText::new(crate::i18n::tr(
                    "Click a file to listen. Drag it onto a track to use it.",
                ))
                .color(p.text_muted)
                .size(11.0),
            );
            return;
        };
        let Some(sample) = self.sample(&path) else {
            return;
        };
        ui.separator();
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        ui.add(egui::Label::new(RichText::new(name).color(p.text_primary).size(12.0)).truncate());
        ui.label(
            RichText::new(format!(
                "{}  ·  {} Hz",
                super::format_time(f64::from(sample.seconds())),
                sample.sample_rate
            ))
            .monospace()
            .size(10.0)
            .color(p.text_muted),
        );
        let (rect, resp) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 40.0), egui::Sense::click());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, egui::CornerRadius::same(4), p.bg_raised);
        if let Some(peaks) = self.peaks(&path) {
            let w = rect.width().max(1.0);
            let per = peaks.len() as f32 / w;
            for i in 0..w as usize {
                let a = (i as f32 * per) as usize;
                let b = (((i + 1) as f32 * per) as usize).clamp(a + 1, peaks.len().max(a + 1));
                let peak = peaks
                    .get(a..b.min(peaks.len()))
                    .map_or(0.0, |s| s.iter().fold(0.0f32, |m, v| m.max(*v)));
                let x = rect.left() + i as f32;
                let h = (peak * (rect.height() / 2.0 - 2.0)).max(0.5);
                painter.line_segment(
                    [
                        egui::pos2(x, rect.center().y - h),
                        egui::pos2(x, rect.center().y + h),
                    ],
                    egui::Stroke::new(1.0, p.accent_ion),
                );
            }
        }
        if let Some((playing, end)) = &self.browser.previewing
            && *playing == path
        {
            let len = f64::from(sample.seconds()).max(1e-3);
            let t = ((now - (end - len)) / len).clamp(0.0, 1.0) as f32;
            let x = rect.left() + t * rect.width();
            painter.line_segment(
                [egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())],
                egui::Stroke::new(1.5, p.accent_pulse),
            );
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(33));
        }
        if resp
            .on_hover_text(crate::i18n::tr("Click to listen"))
            .clicked()
        {
            self.preview(&path, now);
        }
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

    /// The folder tree and file list. Click previews (click again to stop), drag onto
    /// the Playlist or the Channel Rack to use the file.
    #[allow(clippy::too_many_lines)] // one list: header, entries, drag ghost, actions
    pub(super) fn sample_browser(&mut self, ui: &mut Ui) {
        let p = self.palette;
        let now = ui.input(|i| i.time);
        if self.browser.backend.is_none() {
            ui.label(RichText::new(crate::i18n::tr("Samples unavailable.")).color(p.text_muted));
            return;
        }
        let Some(dir) = self.browser.dir.clone() else {
            ui.label(RichText::new(crate::i18n::tr("No sample folder.")).color(p.text_muted));
            return;
        };
        if self.browser.entries.is_none() {
            self.browser.entries = Some(self.list_dir(&dir));
        }
        let previewing = self.previewing(now).map(Path::to_path_buf);
        if let Some((_, end)) = &self.browser.previewing {
            // Clear the "playing" mark when the sound ends.
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs_f64((end - now).max(0.01)));
        }
        let at_root = self.browser.root.as_deref() == Some(dir.as_path());
        let mut go_to = None;
        let mut stop = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            self.folder_menu(ui);
            let up = ui
                .add_enabled_ui(!at_root, |ui| {
                    super::widgets::glyph_button(ui, &p, super::widgets::Glyph::Up, false, 22.0)
                })
                .inner
                .on_hover_text(crate::i18n::tr("Up one folder"));
            if up.clicked() && !at_root {
                go_to = dir.parent().map(Path::to_path_buf);
            }
            // Always there, so the list never moves under the pointer.
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let on = previewing.is_some();
                let b = super::widgets::glyph_button(ui, &p, super::widgets::Glyph::Stop, on, 22.0)
                    .on_hover_text(crate::i18n::tr(
                        "Stop the preview (Esc, or click the file again)",
                    ));
                if b.clicked() && on {
                    stop = true;
                }
                let name = dir
                    .file_name()
                    .map_or_else(|| dir.display().to_string(), |n| n.to_string_lossy().into());
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add(
                        egui::Label::new(RichText::new(name).color(p.text_primary).strong())
                            .truncate(),
                    )
                    .on_hover_text(dir.display().to_string());
                });
            });
        });
        let entries = self.browser.entries.clone().unwrap_or_default();
        let mut preview = None;
        let mut add = None;
        let mut to_playlist = None;
        egui::ScrollArea::vertical()
            .max_height((ui.available_height() - INFO_H).max(80.0))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if entries.is_empty() {
                    ui.label(
                        RichText::new(crate::i18n::tr("No audio files here.")).color(p.text_muted),
                    );
                }
                for e in &entries {
                    if e.is_dir {
                        let r = ui.selectable_label(false, format!("{}/", e.name));
                        if r.clicked() {
                            go_to = Some(e.path.clone());
                        }
                        continue;
                    }
                    let playing = previewing.as_ref() == Some(&e.path);
                    let selected = self.browser.selected.as_ref() == Some(&e.path);
                    let text = if playing {
                        RichText::new(format!("> {}", e.name)).color(p.accent_ion)
                    } else {
                        RichText::new(e.name.as_str())
                    };
                    let r = ui
                        .add(
                            egui::Button::selectable(selected, text)
                                .sense(egui::Sense::click_and_drag()),
                        )
                        .on_hover_text(
                            "Click to listen (click again to stop). Drag onto the Playlist \
                             to place it, or onto the Channel Rack for a sampler channel.",
                        );
                    if r.drag_started() {
                        egui::DragAndDrop::set_payload(ui.ctx(), DraggedSample(e.path.clone()));
                        self.browser.selected = Some(e.path.clone());
                    }
                    if r.clicked() {
                        if playing {
                            stop = true;
                        } else {
                            preview = Some(e.path.clone());
                        }
                    }
                    r.context_menu(|ui| {
                        if ui
                            .button(crate::i18n::tr("Add to Playlist at the start marker"))
                            .clicked()
                        {
                            to_playlist = Some(e.path.clone());
                            ui.close();
                        }
                        if ui.button(crate::i18n::tr("Add to Channel Rack")).clicked() {
                            add = Some(e.path.clone());
                            ui.close();
                        }
                    });
                }
            });
        self.file_info(ui, now);
        // The file follows the pointer while it is dragged.
        if let Some(payload) = egui::DragAndDrop::payload::<DraggedSample>(ui.ctx())
            && let Some(pos) = ui.ctx().pointer_interact_pos()
        {
            let name = payload
                .0
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            egui::Area::new(egui::Id::unique("dragged-sample"))
                .order(egui::Order::Tooltip)
                .fixed_pos(pos + egui::vec2(12.0, 4.0))
                .interactable(false)
                .show(ui.ctx(), |ui| {
                    egui::Frame::new()
                        .fill(p.accent_ion.gamma_multiply(0.9))
                        .corner_radius(egui::CornerRadius::same(4))
                        .inner_margin(egui::vec2(6.0, 3.0))
                        .show(ui, |ui| {
                            ui.label(RichText::new(name).color(p.bg_base).size(12.0));
                        });
                });
        }
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            stop = true;
        }
        if let Some(d) = go_to {
            self.browser.dir = Some(d);
            self.browser.entries = None;
            stop = true;
        }
        if stop {
            self.stop_preview();
        }
        if let Some(path) = preview {
            self.browser.selected = Some(path.clone());
            self.preview(&path, now);
        }
        if let Some(path) = add {
            self.add_sampler_channel(&path);
        }
        if let Some(path) = to_playlist {
            self.drop_audio_files(&[path], None);
            self.tab = super::Tab::Playlist;
        }
    }
}
