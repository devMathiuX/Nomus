//! Pattern management (clone, rename, colour, delete) and the step-count control.

use egui::{Color32, CornerRadius, RichText, Sense, Ui, vec2};
use nomus_core::{Color, Command, MAX_STEPS};

use super::Shell;

/// Pattern tag colours offered in the menu (Nomus accents first, then muted tones that
/// read on both themes).
const SWATCHES: [Color; 8] = [
    Color::PULSE,
    Color::ION,
    Color(0xFF, 0xC2, 0x4D),
    Color(0x4D, 0xB8, 0xFF),
    Color(0xFF, 0x7A, 0xC8),
    Color(0x9A, 0xE6, 0x4D),
    Color(0xE8, 0xEA, 0xF0),
    Color(0x8A, 0x90, 0xA0),
];

#[derive(Debug, Default)]
pub(super) struct PatternState {
    /// Name being typed in the rename field.
    rename: Option<String>,
    /// Pattern length when the current step-count drag started.
    steps_drag_start: Option<u16>,
}

impl Shell {
    /// The "Pattern" menu next to the pattern selector.
    pub(super) fn pattern_menu(&mut self, ui: &mut Ui) {
        let p = self.palette;
        let Some(pattern) = self.project.pattern(self.pattern).cloned() else {
            return;
        };
        let mut cmd = None;
        let open = ui.menu_button("Edit", |ui| {
            ui.label(RichText::new("RENAME").size(10.0).color(p.text_muted));
            let buf = self
                .patterns
                .rename
                .get_or_insert_with(|| pattern.name.clone());
            let r = ui.add(egui::TextEdit::singleline(buf).desired_width(160.0));
            if r.lost_focus() || ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                let name = buf.trim().to_owned();
                if !name.is_empty() && name != pattern.name {
                    cmd = Some(Command::RenamePattern {
                        pattern: pattern.id,
                        name,
                    });
                }
            }
            ui.add_space(6.0);
            ui.label(RichText::new("COLOUR").size(10.0).color(p.text_muted));
            ui.horizontal(|ui| {
                for c in SWATCHES {
                    let (rect, r) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::click());
                    let fill = Color32::from_rgb(c.0, c.1, c.2);
                    ui.painter().rect_filled(rect, CornerRadius::same(3), fill);
                    if c == pattern.color {
                        ui.painter().rect_stroke(
                            rect.expand(2.0),
                            CornerRadius::same(4),
                            egui::Stroke::new(1.5, p.text_primary),
                            egui::StrokeKind::Outside,
                        );
                    }
                    if r.clicked() && c != pattern.color {
                        cmd = Some(Command::SetPatternColor {
                            pattern: pattern.id,
                            color: c,
                        });
                    }
                }
            });
            ui.add_space(6.0);
            ui.separator();
            if ui.button("Clone pattern").clicked() {
                if let Ok(c) = Command::clone_pattern(&self.project, pattern.id) {
                    cmd = Some(c);
                }
                ui.close();
            }
            let deletable = self.project.patterns.len() > 1;
            if ui
                .add_enabled(deletable, egui::Button::new("Delete pattern"))
                .on_disabled_hover_text("A project keeps at least one pattern")
                .clicked()
            {
                cmd = Some(Command::RemovePattern {
                    pattern: pattern.id,
                    next_id: None,
                });
                ui.close();
            }
        });
        if open.inner.is_none() {
            self.patterns.rename = None;
        }
        if let Some(c) = cmd {
            match &c {
                Command::AddPattern { pattern, .. } => self.pattern = pattern.id,
                Command::RemovePattern { pattern, .. } => {
                    let pos = self
                        .project
                        .patterns
                        .iter()
                        .position(|x| x.id == *pattern)
                        .unwrap_or(0);
                    let next = self
                        .project
                        .patterns
                        .iter()
                        .enumerate()
                        .find(|(i, x)| x.id != *pattern && (*i + 1 == pos || *i == pos + 1))
                        .map(|(_, x)| x.id);
                    if let Some(next) = next {
                        self.pattern = next;
                    }
                }
                _ => {}
            }
            self.patterns.rename = None;
            self.edit(c);
        }
    }

    /// Step-count drag value for the current pattern (one undo step per gesture).
    pub(super) fn steps_control(&mut self, ui: &mut Ui) {
        let p = self.palette;
        let Some(length) = self.project.pattern(self.pattern).map(|x| x.length) else {
            return;
        };
        let id = self.pattern;
        ui.label(RichText::new("STEPS").size(10.0).color(p.text_muted));
        let mut value = length;
        let r = ui
            .add(
                egui::DragValue::new(&mut value)
                    .range(1..=MAX_STEPS)
                    .speed(0.25),
            )
            .on_hover_text("Pattern length in sixteenth-note steps (drag or type)");
        if r.drag_started() {
            self.patterns.steps_drag_start = Some(length);
        }
        let set = |length| Command::SetPatternLength {
            pattern: id,
            length,
        };
        if value != length {
            if self.patterns.steps_drag_start.is_some() {
                let _ = set(value).apply(&mut self.project);
                self.plan_dirty = true;
            } else {
                self.edit(set(value));
            }
        }
        if r.drag_stopped()
            && let Some(from) = self.patterns.steps_drag_start.take()
        {
            let to = self.project.pattern(id).map_or(from, |x| x.length);
            if to != from {
                // Restore the original rows first so undo brings back truncated steps.
                let _ = set(from).apply(&mut self.project);
                self.edit(set(to));
            }
        }
    }
}
