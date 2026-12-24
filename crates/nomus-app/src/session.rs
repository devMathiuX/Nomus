//! Autosave and crash recovery.
//!
//! While Nomus runs, a lock file sits in the data directory. A clean exit removes it.
//! If it is still there at startup, the previous session crashed, and the autosave
//! (written every [`AUTOSAVE_SECONDS`] while there are unsaved edits) is offered back.

use std::path::PathBuf;

use nomus_core::Project;

/// Minimum time between autosaves, in seconds.
pub const AUTOSAVE_SECONDS: f64 = 30.0;

/// Paths of the per-user session files. All operations are best-effort: failures are
/// logged and never stop the app.
#[derive(Debug)]
pub struct Session {
    dir: Option<PathBuf>,
}

impl Session {
    /// Opens the session and returns the project recovered from a crashed session, if any.
    pub fn open() -> (Self, Option<Project>) {
        let dir = directories::ProjectDirs::from("org", "Nomus", "Nomus")
            .map(|d| d.data_dir().to_path_buf());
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
        let recovered = if crashed {
            session
                .autosave_path()
                .and_then(|p| match nomus_project::load(&p) {
                    Ok(project) => Some(project),
                    Err(e) => {
                        tracing::warn!("autosave not recoverable: {e}");
                        None
                    }
                })
        } else {
            None
        };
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

    /// Writes the autosave.
    pub fn autosave(&self, project: &Project) {
        if let Some(path) = self.autosave_path() {
            match nomus_project::save(project, &path) {
                Ok(()) => tracing::debug!("autosaved to {}", path.display()),
                Err(e) => tracing::warn!("autosave failed: {e}"),
            }
        }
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
