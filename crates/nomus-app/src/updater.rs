//! The update pop-up: checks for a new release in the background at startup (or when
//! asked from the About window), offers it, downloads it with a progress bar and offers
//! to restart into it.
//!
//! The automatic check runs at most once a day, and never in debug builds or when
//! `NOMUS_NO_UPDATE_CHECK` is set. "Skip this version" is remembered.

use nomus_ui::i18n::{tr, tr_with};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use egui::{Align, Layout, RichText};
use semver::Version;
use serde::{Deserialize, Serialize};

use crate::update::{self, Package, Release};

const CHECK_EVERY: Duration = Duration::from_hours(24);

#[derive(Debug, Clone)]
enum State {
    Idle,
    Checking,
    UpToDate,
    Available(Release),
    Downloading(Version, f32),
    Installed(Version),
    Failed(String),
}

/// Saved between runs.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Prefs {
    #[serde(default)]
    skipped: Option<String>,
    /// Seconds since the Unix epoch.
    #[serde(default)]
    last_check: u64,
}

/// What the app should do after a frame of the pop-up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    None,
    /// Quit and start the new version.
    Restart,
}

/// Background update checks and the pop-up that presents them.
#[derive(Debug)]
pub struct Updater {
    state: Arc<Mutex<State>>,
    /// The kind of state the user closed the pop-up on; it stays closed until the
    /// state moves on.
    dismissed: Option<std::mem::Discriminant<State>>,
    /// The user asked for this check (show "up to date" and errors too).
    manual: bool,
    package: Option<Package>,
    /// Path the program was started from.
    exe: Option<PathBuf>,
    prefs_path: Option<PathBuf>,
    /// A check is running whose success should count as today's check.
    stamp_pending: bool,
    prefs: Prefs,
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl Updater {
    /// `data_dir` holds the saved preferences.
    pub fn new(data_dir: Option<PathBuf>) -> Self {
        let prefs_path = data_dir.map(|d| d.join("updates.json"));
        let prefs = prefs_path
            .as_ref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        Self {
            state: Arc::new(Mutex::new(State::Idle)),
            dismissed: None,
            manual: false,
            package: Package::detect(),
            exe: std::env::current_exe().ok(),
            prefs_path,
            prefs,
            stamp_pending: false,
        }
    }

    fn save_prefs(&self) {
        let Some(path) = &self.prefs_path else { return };
        match serde_json::to_string_pretty(&self.prefs) {
            Ok(json) => {
                if let Err(e) = std::fs::write(path, json) {
                    tracing::warn!("cannot write {}: {e}", path.display());
                }
            }
            Err(e) => tracing::warn!("cannot save update preferences: {e}"),
        }
    }

    fn state(&self) -> State {
        self.state.lock().map_or(State::Idle, |s| s.clone())
    }

    fn set_state(&self, state: State) {
        if let Ok(mut s) = self.state.lock() {
            *s = state;
        }
    }

    fn busy(&self) -> bool {
        matches!(self.state(), State::Checking | State::Downloading(..))
    }

    /// Starts the daily background check, unless disabled.
    pub fn check_on_startup(&mut self, ctx: &egui::Context) {
        let disabled = cfg!(debug_assertions)
            || std::env::var_os("NOMUS_NO_UPDATE_CHECK").is_some()
            || now_secs().saturating_sub(self.prefs.last_check) < CHECK_EVERY.as_secs();
        if !disabled {
            self.check(ctx, false);
        }
    }

    /// Asks GitHub for the latest release. `manual` checks always show their outcome.
    pub fn check(&mut self, ctx: &egui::Context, manual: bool) {
        if self.busy() || matches!(self.state(), State::Installed(_)) {
            if manual {
                self.manual = true;
                self.dismissed = None;
            }
            return;
        }
        self.manual = manual;
        self.dismissed = None;
        self.set_state(State::Checking);
        // Stamped only once GitHub answers, so starting offline doesn't skip a day.
        self.stamp_pending = true;
        let state = Arc::clone(&self.state);
        let skipped = if manual {
            None
        } else {
            self.prefs.skipped.clone()
        };
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let current = update::current_version();
            let next = match update::fetch_latest() {
                Ok(r) if !r.is_newer_than(&current) => State::UpToDate,
                Ok(r) if skipped.as_deref() == Some(&r.version.to_string()) => State::UpToDate,
                Ok(r) => State::Available(r),
                Err(e) => {
                    tracing::info!("update check failed: {e:#}");
                    State::Failed(format!("{e:#}"))
                }
            };
            if let Ok(mut s) = state.lock() {
                *s = next;
            }
            ctx.request_repaint();
        });
    }

    fn start_install(&mut self, ctx: &egui::Context, release: Release) {
        let (Some(package), Some(exe)) = (self.package.clone(), self.exe.clone()) else {
            self.set_state(State::Failed(
                "updates are not supported on this system".into(),
            ));
            return;
        };
        let version = release.version.clone();
        // The user asked for this: report a failure too.
        self.manual = true;
        self.dismissed = None;
        self.set_state(State::Downloading(version.clone(), 0.0));
        let state = Arc::clone(&self.state);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let progress = |f: f32| {
                if let Ok(mut s) = state.lock() {
                    *s = State::Downloading(version.clone(), f);
                }
                ctx.request_repaint_after(Duration::from_millis(100));
            };
            let next = match update::install(&release, &package, &exe, &progress) {
                Ok(()) => {
                    tracing::info!("installed Nomus {}", release.version);
                    State::Installed(release.version.clone())
                }
                Err(e) => {
                    tracing::warn!("update failed: {e:#}");
                    State::Failed(format!("{e:#}"))
                }
            };
            if let Ok(mut s) = state.lock() {
                *s = next;
            }
            ctx.request_repaint();
        });
    }

    /// Starts the installed version. Call it as the app exits, after a [`Action::Restart`].
    pub fn relaunch(&self) {
        if let (Some(package), Some(exe)) = (&self.package, &self.exe)
            && let Err(e) = update::relaunch(package, exe)
        {
            tracing::warn!("could not restart Nomus: {e}");
        }
    }

    /// Draws the pop-up when there is something to show.
    pub fn ui(&mut self, ctx: &egui::Context) -> Action {
        let state = self.state();
        if self.stamp_pending && !matches!(state, State::Checking) {
            self.stamp_pending = false;
            if matches!(state, State::UpToDate | State::Available(_)) {
                self.prefs.last_check = now_secs();
                self.save_prefs();
            }
        }
        let wants_popup = match &state {
            State::Idle => false,
            State::Available(_) | State::Downloading(..) | State::Installed(_) => true,
            State::Checking | State::UpToDate | State::Failed(_) => self.manual,
        };
        if !wants_popup || self.dismissed == Some(std::mem::discriminant(&state)) {
            return Action::None;
        }

        let mut action = Action::None;
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::unique("nomus_update")).show(ctx, |ui| {
            ui.set_width(380.0);
            match &state {
                State::Idle => {}
                State::Checking => {
                    ui.heading(tr("Checking for updates"));
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(tr("Asking GitHub for the latest release…"));
                    });
                }
                State::UpToDate => {
                    ui.heading(tr("Nomus is up to date"));
                    ui.label(tr_with(
                        "Version {} is the latest release.",
                        &[&update::current_version()],
                    ));
                    close = buttons(ui, |ui| ui.button("OK").clicked());
                }
                State::Available(release) => close = self.available(ui, release),
                State::Downloading(version, done) => {
                    ui.heading(tr_with("Updating to Nomus {}", &[&version]));
                    ui.add(egui::ProgressBar::new(*done).show_percentage());
                    ui.label(
                        RichText::new(tr("You can keep working while it downloads."))
                            .weak()
                            .small(),
                    );
                    close = buttons(ui, |ui| ui.button(tr("Hide")).clicked());
                }
                State::Installed(version) => {
                    ui.heading(tr("Update installed"));
                    ui.label(tr_with(
                        "Nomus {} is ready. Restart Nomus to start using it.",
                        &[&version],
                    ));
                    close = buttons(ui, |ui| {
                        if ui
                            .button(RichText::new(tr("Restart now")).strong())
                            .clicked()
                        {
                            action = Action::Restart;
                        }
                        ui.button(tr("Later")).clicked()
                    });
                }
                State::Failed(err) => {
                    ui.heading(tr("Could not update Nomus"));
                    ui.label(err);
                    close = buttons(ui, |ui| {
                        if ui.button(tr("Open download page")).clicked() {
                            ui.ctx()
                                .open_url(egui::OpenUrl::new_tab(update::DOWNLOAD_PAGE));
                            return true;
                        }
                        ui.button(tr("Close")).clicked()
                    });
                }
            }
        });
        let dismissible = !matches!(state, State::Checking);
        if close || (dismissible && modal.should_close()) {
            self.dismissed = Some(std::mem::discriminant(&state));
            self.manual = false;
            // A finished check that the user dismissed is done with.
            if !matches!(state, State::Downloading(..) | State::Installed(_)) {
                self.set_state(State::Idle);
            }
        }
        action
    }
}

impl Updater {
    /// The "new version" pop-up body. Returns whether to close it.
    fn available(&mut self, ui: &mut egui::Ui, release: &Release) -> bool {
        ui.heading(tr("A new version of Nomus is available"));
        ui.label(tr_with(
            "Nomus {} is out. You have {}.",
            &[&release.version, &update::current_version()],
        ));
        if !release.notes.trim().is_empty() {
            ui.add_space(6.0);
            egui::ScrollArea::vertical()
                .max_height(180.0)
                .show(ui, |ui| ui.label(release.notes.trim()));
        }
        ui.add_space(8.0);
        let can_install = self
            .package
            .as_ref()
            .is_some_and(|p| release.package_asset(p).is_some());
        let mut install = false;
        let mut skip = false;
        let close = buttons(ui, |ui| {
            if can_install {
                install = ui
                    .button(RichText::new(tr("Update now")).strong())
                    .clicked();
            } else if ui.button(tr("Open download page")).clicked() {
                ui.ctx()
                    .open_url(egui::OpenUrl::new_tab(update::DOWNLOAD_PAGE));
                return true;
            }
            skip = ui.button(tr("Skip this version")).clicked();
            ui.button(tr("Later")).clicked() || skip
        });
        if skip {
            self.prefs.skipped = Some(release.version.to_string());
            self.save_prefs();
        }
        if install {
            self.start_install(ui.ctx(), release.clone());
        }
        close
    }
}

/// A right-aligned row of buttons. Returns whatever `add` returns.
fn buttons(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> bool) -> bool {
    ui.add_space(8.0);
    ui.with_layout(Layout::right_to_left(Align::Center), add)
        .inner
}
