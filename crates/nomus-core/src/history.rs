//! Unlimited undo/redo built on invertible [`Command`]s.

use crate::{Command, CoreError, Project};

/// Undo/redo stacks plus a revision counter that changes on every edit.
///
/// The revision lets other subsystems (render-plan compiler, autosave, UI) cheaply
/// detect that the project changed.
#[derive(Debug, Default, Clone)]
pub struct History {
    undo: Vec<Command>,
    redo: Vec<Command>,
    revision: u64,
}

impl History {
    /// Creates empty history.
    pub fn new() -> Self {
        Self::default()
    }

    /// Applies `cmd`, records its inverse and clears the redo stack.
    pub fn apply(&mut self, project: &mut Project, cmd: Command) -> Result<(), CoreError> {
        let inverse = cmd.apply(project)?;
        self.undo.push(inverse);
        self.redo.clear();
        self.revision += 1;
        Ok(())
    }

    /// Undoes the most recent edit. Returns `false` if there was nothing to undo.
    pub fn undo(&mut self, project: &mut Project) -> bool {
        Self::step(project, &mut self.undo, &mut self.redo, &mut self.revision)
    }

    /// Redoes the most recently undone edit. Returns `false` if there was nothing to redo.
    pub fn redo(&mut self, project: &mut Project) -> bool {
        Self::step(project, &mut self.redo, &mut self.undo, &mut self.revision)
    }

    fn step(
        project: &mut Project,
        from: &mut Vec<Command>,
        to: &mut Vec<Command>,
        revision: &mut u64,
    ) -> bool {
        let Some(cmd) = from.pop() else { return false };
        if let Ok(inverse) = cmd.apply(project) {
            to.push(inverse);
            *revision += 1;
            true
        } else {
            // Inverses are always valid against the state they were produced from;
            // reaching this means history and project diverged. Drop history safely.
            debug_assert!(false, "history diverged from project");
            from.clear();
            to.clear();
            false
        }
    }

    /// Whether [`History::undo`] would do anything.
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    /// Whether [`History::redo`] would do anything.
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Monotonic counter bumped by every apply, undo and redo.
    pub fn revision(&self) -> u64 {
        self.revision
    }
}
