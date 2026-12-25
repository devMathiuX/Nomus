//! The "Export audio" dialog (WAV or FLAC).

use egui::{RichText, Ui, vec2};
use nomus_engine::RenderPlan;

use super::{FileRequest, Shell};

/// File type and sample format of an export.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExportFormat {
    /// WAV, 16-bit integer (dithered).
    Wav16,
    /// WAV, 24-bit integer.
    #[default]
    Wav24,
    /// WAV, 32-bit float.
    Wav32Float,
    /// FLAC, 16-bit (dithered).
    Flac16,
    /// FLAC, 24-bit.
    Flac24,
}

impl ExportFormat {
    const ALL: [Self; 5] = [
        Self::Wav16,
        Self::Wav24,
        Self::Wav32Float,
        Self::Flac16,
        Self::Flac24,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Wav16 => "WAV 16-bit",
            Self::Wav24 => "WAV 24-bit",
            Self::Wav32Float => "WAV 32-bit float",
            Self::Flac16 => "FLAC 16-bit",
            Self::Flac24 => "FLAC 24-bit",
        }
    }

    /// Whether this format writes a FLAC file.
    pub fn is_flac(self) -> bool {
        matches!(self, Self::Flac16 | Self::Flac24)
    }
}

/// Options chosen in the export dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExportSettings {
    /// Sample format.
    pub format: ExportFormat,
    /// How many times the plan plays (always 1 for a song export).
    pub loops: u32,
    /// Write one file per mixer track into a folder instead of a single mixdown.
    pub stems: bool,
}

impl Default for ExportSettings {
    fn default() -> Self {
        Self {
            format: ExportFormat::default(),
            loops: 4,
            stems: false,
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct ExportState {
    open: bool,
    settings: ExportSettings,
}

impl Shell {
    /// The plan to export, with samples resolved: the current pattern in pattern mode,
    /// else the loop region or the whole song, wherever the song position marker is.
    pub fn export_plan(&mut self) -> RenderPlan {
        if !self.song_mode {
            return self.current_plan();
        }
        let samples = self.sample_lookup();
        RenderPlan::compile_song(&self.project, &|path: &str| samples.get(path).cloned())
    }

    pub(super) fn open_export(&mut self) {
        self.export.open = true;
    }

    pub(super) fn export_menu_item(&mut self, ui: &mut Ui) {
        let text = format!(
            "{}    {}",
            crate::i18n::tr("Export audio…"),
            self.keymap
                .hint(ui.ctx(), super::command_palette::Action::Export)
        );
        if ui.button(text).clicked() {
            self.open_export();
            ui.close();
        }
    }

    pub(super) fn export_window(&mut self, ui: &mut Ui) {
        if !self.export.open {
            return;
        }
        let p = self.palette;
        let mut open = true;
        let mut go = false;
        let song = self.song_mode;
        let settings = &mut self.export.settings;
        egui::Window::new(crate::i18n::tr("Export audio"))
            .id(egui::Id::unique("export_window"))
            .open(&mut open)
            .resizable(false)
            .collapsible(false)
            .default_pos(ui.ctx().content_rect().center() - vec2(140.0, 80.0))
            .show(ui.ctx(), |ui| {
                let what = if song {
                    "Renders the song (or its loop region), then a 2 s release tail."
                } else {
                    "Renders the current pattern, then a 2 s release tail."
                };
                ui.label(RichText::new(crate::i18n::tr(what)).color(p.text_muted));
                ui.add_space(6.0);
                egui::Grid::new("export_grid")
                    .num_columns(2)
                    .spacing([12.0, 8.0])
                    .show(ui, |ui| {
                        ui.label(crate::i18n::tr("Format"));
                        egui::ComboBox::from_id_salt("export_format")
                            .selected_text(settings.format.label())
                            .show_ui(ui, |ui| {
                                for f in ExportFormat::ALL {
                                    ui.selectable_value(&mut settings.format, f, f.label());
                                }
                            });
                        ui.end_row();
                        if !song {
                            ui.label(crate::i18n::tr("Loops"));
                            ui.add(egui::DragValue::new(&mut settings.loops).range(1..=64));
                            ui.end_row();
                        }
                        ui.label(crate::i18n::tr("Stems"));
                        ui.checkbox(
                            &mut settings.stems,
                            crate::i18n::tr("One file per mixer track"),
                        )
                        .on_hover_text(crate::i18n::tr(
                            "Writes a file for every mixer track that has channels \
                                 routed to it, into a folder you choose.",
                        ));
                        ui.end_row();
                    });
                ui.add_space(8.0);
                if ui.button(crate::i18n::tr("Export…")).clicked() {
                    go = true;
                }
            });
        if go {
            let mut settings = self.export.settings;
            if song {
                settings.loops = 1;
            }
            self.files.request = Some(FileRequest::Export(settings));
            open = false;
        }
        self.export.open = open;
    }
}
