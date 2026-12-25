//! Project file actions as seen by the UI: new/open/save requests, dirty tracking,
//! the window title, crash-recovery and status banners.
//!
//! The UI never touches the file system itself: it raises a [`FileRequest`] which the
//! application fulfils (dialogs, I/O) and reports back through the `Shell` methods below.

use std::path::{Path, PathBuf};

use egui::{RichText, Ui};
use nomus_core::{History, Project};

use super::Shell;
use super::command_palette::Action;

/// How long a status message stays visible, in seconds.
const NOTICE_SECONDS: f64 = 4.0;

/// A file operation the application should perform.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileRequest {
    /// Start a new project (the app may confirm discarding changes).
    New,
    /// Pick a project file and open it.
    Open,
    /// Replace the project with the recovered one ([`Shell::restore_recovered`]).
    Restore,
    /// Save to the current path, or ask for one.
    Save,
    /// Ask for a path and save there.
    SaveAs,
    /// Ask for a path and render the current pattern or song to an audio file.
    Export(super::export::ExportSettings),
    /// Pick a MIDI file and pass its bytes to [`Shell::import_midi`].
    ImportMidi,
    /// Ask for a path and write this MIDI file there.
    ExportMidi {
        /// Suggested file name (without extension).
        name: String,
        /// The standard MIDI file.
        data: Vec<u8>,
    },
    /// Pick a folder for the sample browser; pass it to [`Shell::add_sample_folder`].
    ChooseSampleFolder,
}

/// A recording cut short by a crash, offered back at the next start.
#[derive(Debug, Clone, PartialEq)]
pub struct LostTake {
    /// The audio file.
    pub path: PathBuf,
    /// Its length.
    pub seconds: f64,
    /// Song step where it started.
    pub start: u32,
}

#[derive(Debug, Default)]
pub(super) struct FileState {
    path: Option<PathBuf>,
    saved_revision: u64,
    pub(super) request: Option<FileRequest>,
    recovery: Option<Project>,
    recovery_discarded: bool,
    /// A take that was being recorded when Nomus crashed.
    lost_take: Option<LostTake>,
    lost_take_answered: bool,
    notice: Option<(String, bool, f64)>,
    title: String,
}

impl Shell {
    /// Takes the pending file request, if any.
    pub fn take_file_request(&mut self) -> Option<FileRequest> {
        self.files.request.take()
    }

    /// Path of the open project, if it has been saved.
    pub fn project_path(&self) -> Option<&Path> {
        self.files.path.as_deref()
    }

    /// Whether the project has edits that are not saved.
    pub fn is_dirty(&self) -> bool {
        self.history.revision() != self.files.saved_revision
    }

    /// Replaces the open project (after New/Open/Restore), clearing undo history.
    pub fn replace_project(&mut self, project: Project, path: Option<PathBuf>) {
        if self.transport.playing {
            self.toggle_play(0.0);
        }
        // The new project's plugins start from its own saved states.
        self.stop_plugins();
        // Files that were missing before may be back.
        self.browser.forget_failures();
        self.project = project;
        self.history = History::new();
        self.pattern = self.project.patterns[0].id;
        self.files.path = path;
        self.files.saved_revision = self.history.revision();
        self.plan_dirty = true;
    }

    /// Records a successful save to `path`.
    pub fn mark_saved(&mut self, path: PathBuf) {
        self.files.path = Some(path);
        self.files.saved_revision = self.history.revision();
        self.remember_plugin_states();
    }

    /// Offers to restore `project`, recovered from an autosave after a crash.
    pub fn offer_recovery(&mut self, project: Project) {
        self.files.recovery = Some(project);
    }

    /// Opens the recovered project, as unsaved work. Returns whether there was one.
    pub fn restore_recovered(&mut self) -> bool {
        let Some(project) = self.files.recovery.take() else {
            return false;
        };
        self.replace_project(project, None);
        // Restored work is unsaved until the user saves it.
        self.files.saved_revision = u64::MAX;
        true
    }

    /// Whether the user discarded the recovered project since the last call.
    pub fn take_recovery_discarded(&mut self) -> bool {
        std::mem::take(&mut self.files.recovery_discarded)
    }

    /// Offers to place a take that was being recorded when Nomus crashed.
    pub fn offer_lost_take(&mut self, take: LostTake) {
        self.files.lost_take = Some(take);
    }

    /// Whether the user answered [`Shell::offer_lost_take`] since the last call.
    pub fn take_lost_take_answer(&mut self) -> bool {
        std::mem::take(&mut self.files.lost_take_answered)
    }

    /// Shows a short status message (`error` styles it as a failure).
    pub fn notify(&mut self, message: impl Into<String>, error: bool) {
        self.files.notice = Some((message.into(), error, f64::NAN));
    }

    /// The project's name: its file's, once it has one.
    pub(super) fn project_name(&self) -> String {
        self.files
            .path
            .as_deref()
            .and_then(Path::file_stem)
            .map_or_else(
                || self.project.name.clone(),
                |s| s.to_string_lossy().into_owned(),
            )
    }

    /// The project's name, with a dot in front while it has unsaved changes.
    pub(super) fn project_title(&self) -> String {
        let dot = if self.is_dirty() { "• " } else { "" };
        format!("{dot}{}", self.project_name())
    }

    pub(super) fn update_title(&mut self, ui: &Ui) {
        let title = format!("{} — Nomus", self.project_title());
        if title != self.files.title {
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.files.title = title;
        }
    }

    pub(super) fn file_menu(&mut self, ui: &mut Ui) {
        ui.menu_button(crate::i18n::tr("File"), |ui| {
            let keymap = &self.keymap;
            let mut item = |ui: &mut Ui, label: &'static str, action, req| {
                let label = crate::i18n::tr(label);
                let text = format!("{label}    {}", keymap.hint(ui.ctx(), action));
                if ui.button(text).clicked() {
                    self.files.request = Some(req);
                    ui.close();
                }
            };
            item(ui, "New", Action::New, FileRequest::New);
            item(ui, "Open…", Action::Open, FileRequest::Open);
            item(ui, "Save", Action::Save, FileRequest::Save);
            item(ui, "Save as…", Action::SaveAs, FileRequest::SaveAs);
            ui.separator();
            self.export_menu_item(ui);
            if ui
                .button(crate::i18n::tr("Export pattern as MIDI…"))
                .clicked()
            {
                self.export_midi();
                ui.close();
            }
            if ui.button(crate::i18n::tr("Import MIDI…")).clicked() {
                self.files.request = Some(FileRequest::ImportMidi);
                ui.close();
            }
        });
    }

    /// Asks the app to save the current pattern as a MIDI file.
    pub(super) fn export_midi(&mut self) {
        let Some(data) = nomus_project::midi::export_pattern(&self.project, self.pattern) else {
            return;
        };
        let name = self
            .project
            .pattern(self.pattern)
            .map_or_else(|| "pattern".to_owned(), |p| p.name.clone());
        self.files.request = Some(FileRequest::ExportMidi { name, data });
    }

    /// Imports a MIDI file as a new pattern named `name`, with one synth channel per
    /// track (and MIDI channel) that has notes. Selects the new pattern.
    pub fn import_midi(&mut self, name: &str, data: &[u8]) {
        use nomus_core::{
            Channel, ChannelId, Command, Instrument, MAX_STEPS, Pattern, PatternId, SynthParams,
            TICKS_PER_STEP,
        };
        let midi = match nomus_project::midi::import(data) {
            Ok(m) => m,
            Err(e) => {
                self.notify(
                    crate::i18n::tr_with("Could not import {}: {}", &[&name, &e]),
                    true,
                );
                return;
            }
        };
        if midi.tracks.is_empty() {
            self.notify(crate::i18n::tr_with("{} has no notes", &[&name]), true);
            return;
        }
        self.commit_take();
        let length = midi.length_steps().min(u32::from(MAX_STEPS));
        let max_tick = length * TICKS_PER_STEP;
        let pattern_id = PatternId(self.project.next_id);
        let mut pattern = Pattern::new(pattern_id, name);
        pattern.length = length as u16;
        self.edit(Command::AddPattern {
            index: self.project.patterns.len(),
            pattern,
        });
        let mut added = 0;
        for track in midi.tracks {
            let notes: Vec<_> = track
                .notes
                .into_iter()
                .filter(|n| n.start < max_tick)
                .collect();
            if notes.is_empty() {
                continue;
            }
            let channel = Channel::new(
                ChannelId(self.project.next_id),
                track.name,
                Instrument::Synth(SynthParams::default()),
            );
            self.edit(Command::AddChannel {
                index: self.project.channels.len(),
                channel,
                rows: Vec::new(),
                notes: vec![(pattern_id, notes)],
            });
            added += 1;
        }
        self.pattern = pattern_id;
        let tempo = midi
            .bpm
            .map(|b| crate::i18n::tr_with(" (file tempo {} BPM)", &[&format!("{b:.0}")]))
            .unwrap_or_default();
        self.notify(
            crate::i18n::tr_with(
                "Imported {}: {} channel(s) in a new pattern{}",
                &[&name, &added, &tempo],
            ),
            false,
        );
    }

    /// Crash-recovery offer and transient status messages, drawn as a bottom strip.
    pub(super) fn banners(&mut self, ui: &mut Ui, now: f64) {
        let p = self.palette;
        if let Some((_, _, shown_at)) = &mut self.files.notice {
            if shown_at.is_nan() {
                *shown_at = now;
            }
            let remaining = *shown_at + NOTICE_SECONDS - now;
            if remaining <= 0.0 {
                self.files.notice = None;
            } else {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_secs_f64(remaining));
            }
        }
        if self.files.recovery.is_none()
            && self.files.notice.is_none()
            && self.files.lost_take.is_none()
        {
            return;
        }
        let mut restore = None;
        let mut place_take = None;
        egui::Area::new(egui::Id::unique("nomus-banners"))
            .anchor(egui::Align2::CENTER_BOTTOM, egui::vec2(0.0, -16.0))
            .show(ui.ctx(), |ui| {
                egui::Frame::new()
                    .fill(p.bg_raised)
                    .stroke(egui::Stroke::new(1.0, p.line_subtle))
                    .corner_radius(egui::CornerRadius::same(8))
                    .inner_margin(egui::vec2(14.0, 10.0))
                    .show(ui, |ui| {
                        if self.files.recovery.is_some() {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(crate::i18n::tr("Nomus didn't close cleanly. Restore the autosaved project?"))
                                        .color(p.text_primary),
                                );
                                if ui.button(RichText::new(crate::i18n::tr("Restore")).color(p.accent_pulse)).clicked() {
                                    restore = Some(true);
                                }
                                if ui.button(crate::i18n::tr("Discard")).clicked() {
                                    restore = Some(false);
                                }
                            });
                        }
                        // After the project question: restoring replaces the Playlist.
                        if let Some(take) = &self.files.lost_take
                            && self.files.recovery.is_none()
                        {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(crate::i18n::tr("Nomus closed while recording, but the take was saved. Add it to this project?"))
                                        .color(p.text_primary),
                                )
                                .on_hover_text(take.path.display().to_string());
                                if ui.button(RichText::new(crate::i18n::tr("Add take")).color(p.accent_pulse)).clicked() {
                                    place_take = Some(true);
                                }
                                if ui.button(crate::i18n::tr("Not now")).clicked() {
                                    place_take = Some(false);
                                }
                            });
                        }
                        if let Some((msg, error, _)) = &self.files.notice {
                            let color = if *error { p.state_clip } else { p.text_primary };
                            ui.label(RichText::new(msg).color(color));
                        }
                    });
            });
        match restore {
            Some(true) => self.files.request = Some(FileRequest::Restore),
            Some(false) => {
                self.files.recovery = None;
                self.files.recovery_discarded = true;
            }
            None => {}
        }
        if let Some(add) = place_take
            && let Some(take) = self.files.lost_take.take()
        {
            self.files.lost_take_answered = true;
            if add {
                self.place_take(&take.path, take.seconds, take.start);
                self.tab = super::Tab::Playlist;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn midi_round_trips_through_a_new_pattern() {
        let ctx = egui::Context::default();
        let mut project = Project::with_default_kit();
        let pat = project.patterns[0].id;
        let kick = project.channels[0].id;
        nomus_core::Command::toggle_step(&project, pat, kick, 2)
            .unwrap()
            .apply(&mut project)
            .unwrap();
        let mut shell = Shell::new(&ctx, project, None);
        shell.export_midi();
        let Some(FileRequest::ExportMidi { name, data }) = shell.files.request.take() else {
            panic!("no export request");
        };
        assert_eq!(name, "Pattern 1");
        let channels = shell.project.channels.len();
        shell.import_midi("beat", &data);
        let new = shell.project.patterns.last().unwrap();
        assert_eq!((new.name.as_str(), new.length), ("beat", 16));
        assert_eq!(shell.pattern, new.id);
        assert_eq!(shell.project.channels.len(), channels + 1);
        let added = shell.project.channels.last().unwrap();
        assert_eq!(added.name, "Kick");
        let notes = &new
            .notes
            .iter()
            .find(|r| r.channel == added.id)
            .unwrap()
            .notes;
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].start, 2 * nomus_core::TICKS_PER_STEP);

        shell.import_midi("junk", b"not midi");
        assert_eq!(shell.project.patterns.len(), 2, "nothing added on errors");
    }

    #[test]
    fn a_lost_take_is_placed_where_it_was_recorded() {
        let ctx = egui::Context::default();
        let mut shell = Shell::new(&ctx, Project::with_default_kit(), None);
        assert!(!shell.restore_recovered(), "nothing to restore");
        shell.offer_recovery(Project::with_default_kit());
        assert!(shell.restore_recovered());
        assert!(shell.is_dirty(), "restored work is unsaved");

        shell.place_take(Path::new("/tmp/Take 1.wav"), 2.0, 32);
        let clip = &shell.project.playlist.clips[0];
        assert_eq!((clip.start, clip.length), (32, 16));
    }
}
