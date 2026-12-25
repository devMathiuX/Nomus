//! The question shown before something would throw away unsaved changes: closing Nomus,
//! or starting or opening another project.
//!
//! Drawn by Nomus rather than the system, so it follows the interface language and works
//! the same everywhere (on Linux the system's message boxes need tools that may be
//! missing). The application asks with [`Shell::ask_unsaved`] and acts on
//! [`Shell::take_unsaved_answer`].

use egui::{Align, Button, Key, Layout, Modifiers, RichText, Ui};

use super::Shell;
use crate::i18n::tr;

/// What the user is about to do that replaces or closes the open project.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leave {
    /// Start a new project.
    New,
    /// Open another project.
    Open,
    /// Restore the project recovered after a crash.
    Restore,
    /// Close Nomus.
    Close,
    /// Restart Nomus after an update.
    Restart,
}

/// The user's choice about the unsaved changes (cancelling is not reported).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnsavedAnswer {
    /// Save, then go on.
    Save,
    /// Go on without saving.
    Discard,
}

#[derive(Debug, Default)]
pub(super) struct UnsavedState {
    asking: Option<Leave>,
    /// The question has been drawn, so its first button has had the keyboard focus.
    shown: bool,
    answer: Option<(Leave, UnsavedAnswer)>,
}

impl Shell {
    /// Whether leaving the project now would lose work: unsaved edits, a take being
    /// recorded, or settings changed inside a plugin's own editor.
    pub fn has_unsaved_changes(&mut self) -> bool {
        self.commit_take();
        self.is_dirty() || self.is_recording_audio() || self.plugins_changed()
    }

    /// Asks whether to save before `leave`.
    pub fn ask_unsaved(&mut self, leave: Leave) {
        // Plugin editors float above the main window and could hide the question.
        self.close_plugin_editors();
        self.close_palette();
        self.unsaved = UnsavedState {
            asking: Some(leave),
            ..Default::default()
        };
    }

    /// The user's answer to [`Shell::ask_unsaved`], once given. Nothing is reported when
    /// they cancel.
    pub fn take_unsaved_answer(&mut self) -> Option<(Leave, UnsavedAnswer)> {
        self.unsaved.answer.take()
    }

    /// Whether the question is on screen. Shortcuts must not reach the project then.
    pub(super) fn asking_unsaved(&self) -> bool {
        self.unsaved.asking.is_some()
    }

    /// Escape cancels. Handled before the views, which have their own uses for the key.
    pub(super) fn unsaved_escape(&mut self, ui: &Ui) {
        if self.asking_unsaved() && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            self.unsaved.asking = None;
        }
    }

    pub(super) fn unsaved_question(&mut self, ui: &Ui) {
        let Some(leave) = self.unsaved.asking else {
            return;
        };
        let p = self.palette;
        let name = self.project_name();
        let mut answer = None;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::unique("nomus_unsaved"))
            .frame(egui::Frame::popup(ui.style()).inner_margin(18.0))
            .show(ui.ctx(), |ui| {
                ui.set_width(380.0);
                ui.heading(RichText::new(tr("Save the changes?")).color(p.text_primary));
                ui.add_space(4.0);
                ui.label(RichText::new(name).color(p.text_primary).strong());
                ui.label(
                    RichText::new(tr("If you don't save them, the changes are lost."))
                        .color(p.text_muted),
                );
                ui.add_space(12.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let save = ui.add(
                        Button::new(RichText::new(tr("Save")).color(p.on_accent))
                            .fill(p.accent_pulse),
                    );
                    // Enter saves. Keeping the focus here also keeps keys out of the project.
                    if !self.unsaved.shown || ui.memory(|m| m.focused().is_none()) {
                        save.request_focus();
                        self.unsaved.shown = true;
                    }
                    if save.clicked() {
                        answer = Some(UnsavedAnswer::Save);
                    }
                    if ui.button(tr("Don't save")).clicked() {
                        answer = Some(UnsavedAnswer::Discard);
                    }
                    cancel = ui.button(tr("Cancel")).clicked();
                });
            });
        if let Some(answer) = answer {
            self.unsaved.answer = Some((leave, answer));
            self.unsaved.asking = None;
        } else if cancel || modal.should_close() {
            self.unsaved.asking = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nomus_core::{Command, Project};

    fn frame(ctx: &egui::Context, shell: &mut Shell, events: Vec<egui::Event>) {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 760.0),
            )),
            events,
            ..Default::default()
        };
        ctx.run_ui(input, |ui| shell.ui(ui)).textures_delta.clear();
    }

    fn press(key: Key, modifiers: Modifiers) -> Vec<egui::Event> {
        [true, false]
            .map(|pressed| egui::Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers,
            })
            .to_vec()
    }

    fn edited(ctx: &egui::Context) -> Shell {
        let mut shell = Shell::new(ctx, Project::with_default_kit(), None);
        assert!(!shell.has_unsaved_changes());
        let kick = shell.project.channels[0].id;
        let toggle = Command::toggle_step(&shell.project, shell.pattern, kick, 2).unwrap();
        shell.edit(toggle);
        assert!(shell.has_unsaved_changes());
        shell
    }

    #[test]
    fn enter_saves_and_escape_cancels() {
        let ctx = egui::Context::default();
        let mut shell = edited(&ctx);
        for (key, expected) in [
            (Key::Escape, None),
            (Key::Enter, Some((Leave::Close, UnsavedAnswer::Save))),
        ] {
            shell.ask_unsaved(Leave::Close);
            frame(&ctx, &mut shell, vec![]);
            frame(&ctx, &mut shell, vec![]);
            assert!(shell.asking_unsaved());
            assert_eq!(shell.take_unsaved_answer(), None);
            frame(&ctx, &mut shell, press(key, Modifiers::NONE));
            assert_eq!(shell.take_unsaved_answer(), expected, "{key:?}");
            assert!(!shell.asking_unsaved());
        }
    }

    #[test]
    fn shortcuts_do_not_reach_the_project_behind_the_question() {
        let ctx = egui::Context::default();
        let mut shell = edited(&ctx);
        frame(&ctx, &mut shell, vec![]);
        let revision = shell.history.revision();
        shell.ask_unsaved(Leave::New);
        frame(&ctx, &mut shell, vec![]);
        frame(&ctx, &mut shell, press(Key::Z, Modifiers::COMMAND));
        assert_eq!(shell.history.revision(), revision);
        assert!(shell.asking_unsaved());
    }

    #[test]
    fn a_running_take_counts_as_unsaved() {
        let ctx = egui::Context::default();
        let mut shell = Shell::new(&ctx, Project::with_default_kit(), None);
        shell.begin_audio_take();
        assert!(!shell.is_dirty());
        assert!(shell.has_unsaved_changes());
        // Stopping it asks the app to finish the file.
        let _ = shell.take_record_request();
        shell.stop_recording();
        assert_eq!(
            shell.take_record_request(),
            Some(super::super::RecordRequest::Stop)
        );
    }
}
