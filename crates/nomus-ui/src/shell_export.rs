//! The "Export WAV" dialog.

use egui::{Key, KeyboardShortcut, Modifiers, RichText, Ui, vec2};
use nomus_engine::RenderPlan;

use super::{FileRequest, Shell};

const EXPORT: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::R);

/// Sample format of a WAV export.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExportFormat {
    /// 16-bit integer (dithered).
    Wav16,
    /// 24-bit integer.
    #[default]
    Wav24,
    /// 32-bit float.
    Wav32Float,
}

impl ExportFormat {
    const ALL: [Self; 3] = [Self::Wav16, Self::Wav24, Self::Wav32Float];

    fn label(self) -> &'static str {
        match self {
            Self::Wav16 => "16-bit",
            Self::Wav24 => "24-bit",
            Self::Wav32Float => "32-bit float",
        }
    }
}

/// Options chosen in the export dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExportSettings {
    /// Sample format.
    pub format: ExportFormat,
    /// How many times the current pattern plays.
    pub loops: u32,
}

impl Default for ExportSettings {
    fn default() -> Self {
        Self {
            format: ExportFormat::default(),
            loops: 4,
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct ExportState {
    open: bool,
    settings: ExportSettings,
}

impl Shell {
    /// The render plan of the current pattern with samples resolved, for offline export.
    pub fn export_plan(&mut self) -> RenderPlan {
        let samples = self.sample_lookup();
        RenderPlan::compile_with(&self.project, self.pattern, &|path| {
            samples.get(path).cloned()
        })
    }

    pub(super) fn open_export(&mut self) {
        self.export.open = true;
    }

    pub(super) fn handle_export_shortcut(&mut self, ui: &mut Ui) {
        if ui.input_mut(|i| i.consume_shortcut(&EXPORT)) {
            self.open_export();
        }
    }

    pub(super) fn export_menu_item(&mut self, ui: &mut Ui) {
        let text = format!("Export WAV…    {}", ui.ctx().format_shortcut(&EXPORT));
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
        let settings = &mut self.export.settings;
        egui::Window::new("Export WAV")
            .open(&mut open)
            .resizable(false)
            .collapsible(false)
            .default_pos(ui.ctx().content_rect().center() - vec2(140.0, 80.0))
            .show(ui.ctx(), |ui| {
                ui.label(
                    RichText::new("Renders the current pattern, then a 2 s release tail.")
                        .color(p.text_muted),
                );
                ui.add_space(6.0);
                egui::Grid::new("export_grid")
                    .num_columns(2)
                    .spacing([12.0, 8.0])
                    .show(ui, |ui| {
                        ui.label("Format");
                        egui::ComboBox::from_id_salt("export_format")
                            .selected_text(settings.format.label())
                            .show_ui(ui, |ui| {
                                for f in ExportFormat::ALL {
                                    ui.selectable_value(&mut settings.format, f, f.label());
                                }
                            });
                        ui.end_row();
                        ui.label("Loops");
                        ui.add(egui::DragValue::new(&mut settings.loops).range(1..=64));
                        ui.end_row();
                    });
                ui.add_space(8.0);
                if ui.button("Export…").clicked() {
                    go = true;
                }
            });
        if go {
            self.files.request = Some(FileRequest::Export(self.export.settings));
            open = false;
        }
        self.export.open = open;
    }
}
