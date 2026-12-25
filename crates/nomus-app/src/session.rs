//! Autosave and crash recovery.
//!
//! While Nomus runs, a lock file sits in the data directory. A clean exit removes it.
//! If it is still there at startup, the previous session crashed, and the autosave
//! (written every [`AUTOSAVE_SECONDS`] while there are unsaved edits) is offered back.
//! It is first copied to a file of its own, which stays until the user restores or
//! discards it: this session's autosave and clean exit do not touch it.

use std::path::{Path, PathBuf};

use nomus_core::Project;

/// Minimum time between autosaves, in seconds.
pub const AUTOSAVE_SECONDS: f64 = 30.0;

/// Names the take being recorded.
const TAKE_FILE: &str = "take.txt";

/// Paths of the per-user session files. All operations are best-effort: failures are
/// logged and never stop the app.
#[derive(Debug)]
pub struct Session {
    dir: Option<PathBuf>,
}

impl Session {
    /// Opens the session in the per-user data folder and returns the project recovered from a crashed session, if any.
    pub fn open() -> (Self, Option<Project>) {
        let dir = directories::ProjectDirs::from("org", "Nomus", "Nomus")
            .map(|d| d.data_dir().to_path_buf());
        Self::open_in(dir)
    }

    fn open_in(dir: Option<PathBuf>) -> (Self, Option<Project>) {
        let session = Self { dir };
        let Some(dir) = &session.dir else {
            tracing::warn!("no data directory; autosave disabled");
            return (session, None);
        };
        if let Err(e) = std::fs::create_dir_all(dir) {
            tracing::warn!("cannot create {}: {e}; autosave disabled", dir.display());
            return (Self { dir: None }, None);
        }
        let crashed = session.lock_path().is_some_and(|p| p.exists());
        if crashed
            && let (Some(from), Some(to)) = (session.autosave_path(), session.recovered_path())
            && from.exists()
            && let Err(e) = nomus_project::load(&from)
                .map_err(|e| e.to_string())
                .and_then(|_| std::fs::copy(&from, &to).map_err(|e| e.to_string()))
        {
            tracing::warn!("autosave not recoverable: {e}");
        }
        // Also set when an earlier session's offer was left unanswered.
        let recovered = session
            .recovered_path()
            .filter(|p| p.exists())
            .and_then(|p| nomus_project::load(&p).ok());
        if let Some(lock) = session.lock_path()
            && let Err(e) = std::fs::write(&lock, std::process::id().to_string())
        {
            tracing::warn!("cannot write {}: {e}", lock.display());
        }
        (session, recovered)
    }

    /// The per-user data folder, if there is one.
    pub fn data_dir(&self) -> Option<&std::path::Path> {
        self.dir.as_deref()
    }

    /// Folder for audio takes of projects that have not been saved yet.
    pub fn recordings_dir(&self) -> Option<PathBuf> {
        self.dir.as_ref().map(|d| d.join("recordings"))
    }

    fn input_path(&self) -> Option<PathBuf> {
        self.dir.as_ref().map(|d| d.join("input-device"))
    }

    /// The recording input the user chose last time, if any.
    pub fn input_device(&self) -> Option<String> {
        let name = std::fs::read_to_string(self.input_path()?).ok()?;
        let name = name.trim();
        (!name.is_empty()).then(|| name.to_owned())
    }

    /// Remembers the recording input (`None` = system default).
    pub fn save_input_device(&self, name: Option<&str>) {
        let Some(path) = self.input_path() else {
            return;
        };
        let result = match name {
            Some(n) => std::fs::write(&path, n),
            None => std::fs::remove_file(&path).or_else(|e| {
                if e.kind() == std::io::ErrorKind::NotFound {
                    Ok(())
                } else {
                    Err(e)
                }
            }),
        };
        if let Err(e) = result {
            tracing::warn!(error = %e, "could not save the input device choice");
        }
    }

    fn read(&self, name: &str) -> Option<String> {
        std::fs::read_to_string(self.dir.as_ref()?.join(name)).ok()
    }

    fn write(&self, name: &str, text: &str, what: &str) {
        if let Some(dir) = &self.dir
            && let Err(e) = std::fs::write(dir.join(name), text)
        {
            tracing::warn!(error = %e, "could not save the {what}");
        }
    }

    /// The saved keyboard shortcuts (keymap text), if the user changed any.
    pub fn keymap(&self) -> Option<String> {
        self.read("keymap.txt")
    }

    /// Saves the keyboard shortcuts.
    pub fn save_keymap(&self, text: &str) {
        self.write("keymap.txt", text, "keyboard shortcuts");
    }

    /// The saved appearance settings (theme, reduce motion), if any.
    pub fn settings(&self) -> Option<String> {
        self.read("settings.txt")
    }

    /// Saves the appearance settings.
    pub fn save_settings(&self, text: &str) {
        self.write("settings.txt", text, "settings");
    }

    /// Where the plugin list of the last scan is kept.
    pub fn plugin_list_path(&self) -> Option<PathBuf> {
        self.dir.as_ref().map(|d| d.join("plugins.txt"))
    }

    fn lock_path(&self) -> Option<PathBuf> {
        self.dir.as_ref().map(|d| d.join("session.lock"))
    }

    fn autosave_path(&self) -> Option<PathBuf> {
        self.dir
            .as_ref()
            .map(|d| d.join(format!("autosave.{}", nomus_project::EXTENSION)))
    }

    /// The autosave of a crashed session, waiting for the user's answer.
    fn recovered_path(&self) -> Option<PathBuf> {
        self.dir
            .as_ref()
            .map(|d| d.join(format!("recovered.{}", nomus_project::EXTENSION)))
    }

    /// The user restored the recovered project (now `project`) or discarded it (`None`).
    pub fn recovery_answered(&self, restored: Option<&Project>) {
        // A restored project lives on in the autosave; keep the old file if that fails.
        if restored.is_some_and(|p| !self.autosave(p)) {
            return;
        }
        if let Some(path) = self.recovered_path()
            && let Err(e) = std::fs::remove_file(&path)
        {
            tracing::warn!("cannot remove {}: {e}", path.display());
        }
    }

    /// Notes that a take starting at song step `start` is being written to `path`, so it
    /// can be offered back after a crash.
    pub fn take_started(&self, path: &Path, start: u32) {
        self.write(TAKE_FILE, &format!("{start}\n{}", path.display()), "take");
    }

    /// The take ended (or was offered back and answered).
    pub fn take_ended(&self) {
        if let Some(dir) = &self.dir {
            let _ = std::fs::remove_file(dir.join(TAKE_FILE));
        }
    }

    /// The take a crashed session was recording: its file and start step.
    pub fn lost_take(&self) -> Option<(PathBuf, u32)> {
        let text = self.read(TAKE_FILE)?;
        let (start, path) = text.split_once('\n')?;
        Some((PathBuf::from(path), start.parse().ok()?))
    }

    /// Writes the autosave. Returns whether it worked.
    pub fn autosave(&self, project: &Project) -> bool {
        let Some(path) = self.autosave_path() else {
            return false;
        };
        match nomus_project::save(project, &path) {
            Ok(()) => tracing::debug!("autosaved to {}", path.display()),
            Err(e) => {
                tracing::warn!("autosave failed: {e}");
                return false;
            }
        }
        true
    }

    /// Marks a clean shutdown: removes the lock and the autosave.
    pub fn close(&self) {
        for path in [self.lock_path(), self.autosave_path()]
            .into_iter()
            .flatten()
        {
            if path.exists()
                && let Err(e) = std::fs::remove_file(&path)
            {
                tracing::warn!("cannot remove {}: {e}", path.display());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_recovered_project_is_offered_until_it_is_answered() {
        let dir = std::env::temp_dir().join(format!("nomus-session-{}", std::process::id()));
        let open = || Session::open_in(Some(dir.clone()));
        let mut project = Project::with_default_kit();
        project.name = "Lost".to_owned();

        let (s, recovered) = open();
        assert!(recovered.is_none());
        s.autosave(&project);
        drop(s); // crash

        let (s, recovered) = open();
        assert_eq!(recovered.map(|p| p.name).as_deref(), Some("Lost"));
        // Another project is edited and closed without answering.
        s.autosave(&Project::with_default_kit());
        s.close();

        let (s, recovered) = open();
        let recovered = recovered.expect("still offered");
        assert_eq!(recovered.name, "Lost");
        s.recovery_answered(Some(&recovered));
        drop(s); // crash right after restoring, before any edit

        let (s, recovered) = open();
        assert_eq!(recovered.map(|p| p.name).as_deref(), Some("Lost"));
        s.recovery_answered(None);
        s.close();
        assert!(open().1.is_none(), "discarded");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_running_take_is_remembered() {
        let dir = std::env::temp_dir().join(format!("nomus-take-{}", std::process::id()));
        let (s, _) = Session::open_in(Some(dir.clone()));
        assert_eq!(s.lost_take(), None);
        let path = PathBuf::from("/music/My song recordings/Take 1.wav");
        s.take_started(&path, 64);
        assert_eq!(s.lost_take(), Some((path, 64)));
        s.take_ended();
        assert_eq!(s.lost_take(), None);
        std::fs::remove_dir_all(&dir).ok();
    }
}
