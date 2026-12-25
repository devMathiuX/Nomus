//! Nomus: order from noise.
//!
//! The binary wires the core model, UI and (soon) audio engine together.

// Release builds on Windows are GUI apps: no console window opens with Nomus. Debug
// builds keep the console for logs.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(target_os = "macos")]
mod mac_quit;
mod plugins;
mod session;
mod update;
mod updater;
#[cfg(windows)]
mod window_icon;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::Result;
use nomus_core::{Command, Project};
use nomus_io::{AudioOutput, MidiInputs, Recording, TakeStart};
use nomus_ui::i18n::{tr, tr_with};
use nomus_ui::{
    ExportFormat, ExportSettings, FileRequest, Leave, LostTake, RecordRequest, SampleBackend,
    SampleData, Shell, UnsavedAnswer,
};
use session::{AUTOSAVE_SECONDS, Session};
use updater::Updater;

/// Time between attempts to open an audio output once the one in use is gone.
const AUDIO_RETRY: Duration = Duration::from_secs(2);

/// Longest wait for sound from a recording input that has just been opened.
const INPUT_TIMEOUT: Duration = Duration::from_secs(3);

struct NomusApp {
    shell: Shell,
    /// Keeps the audio stream alive; `None` when no output device is available.
    audio: Option<AudioOutput>,
    /// When to try to open the audio output again, after its device went away.
    retry_audio: Option<Instant>,
    /// Keeps the MIDI input connections open.
    _midi: Option<MidiInputs>,
    /// The audio take being recorded.
    recording: Option<Recording>,
    /// The input of the take is open but still waking up; the song starts by then at the
    /// latest.
    take_opening: Option<Instant>,
    /// Engine sample rate (samples are decoded at it; exports render at it).
    sample_rate: u32,
    session: Session,
    autosaved_revision: u64,
    last_autosave: f64,
    updater: Updater,
    /// Start the updated version once this one has exited.
    relaunch_on_exit: bool,
    /// Nothing is left to ask: the window may close.
    closing: bool,
}

impl NomusApp {
    fn project_dialog() -> rfd::FileDialog {
        rfd::FileDialog::new().add_filter("Nomus project", &[nomus_project::EXTENSION])
    }

    /// Leaves the open project, asking first when it has unsaved changes.
    fn leave(&mut self, ctx: &egui::Context, leave: Leave) {
        if self.shell.has_unsaved_changes() {
            self.shell.ask_unsaved(leave);
        } else {
            self.leave_now(ctx, leave);
        }
    }

    /// The user answered the question about unsaved changes.
    fn leave_answered(&mut self, ctx: &egui::Context, leave: Leave, answer: UnsavedAnswer) {
        // Ends a take still being recorded, so that saving includes it (and that its file
        // is complete either way).
        self.shell.stop_recording();
        if let Some(req) = self.shell.take_record_request() {
            self.handle_record_request(req);
        }
        if answer == UnsavedAnswer::Discard || self.save(false) {
            self.leave_now(ctx, leave);
        }
    }

    fn leave_now(&mut self, ctx: &egui::Context, leave: Leave) {
        match leave {
            Leave::New => {
                let mut p = Project::with_default_kit();
                p.name = "Untitled".to_owned();
                self.shell.replace_project(p, None);
            }
            Leave::Open => self.open(),
            Leave::Restore => {
                if self.shell.restore_recovered() {
                    self.session.recovery_answered(Some(&self.shell.project));
                }
            }
            Leave::Close | Leave::Restart => {
                self.relaunch_on_exit = leave == Leave::Restart;
                self.closing = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    /// Asks for a project file and opens it.
    fn open(&mut self) {
        let Some(path) = Self::project_dialog().pick_file() else {
            return;
        };
        match nomus_project::load(&path) {
            Ok(project) => {
                self.shell
                    .notify(tr_with("Opened {}", &[&path.display()]), false);
                self.shell.replace_project(project, Some(path));
            }
            Err(e) => self
                .shell
                .notify(tr_with("Could not open: {}", &[&e]), true),
        }
    }

    /// Saves, asking for a path when needed. Returns whether the project was saved.
    fn save(&mut self, save_as: bool) -> bool {
        let path = match (save_as, self.shell.project_path()) {
            (false, Some(p)) => Some(p.to_path_buf()),
            _ => Self::project_dialog()
                .set_file_name(format!(
                    "{}.{}",
                    self.shell.project.name,
                    nomus_project::EXTENSION
                ))
                .save_file()
                .map(with_extension),
        };
        let Some(path) = path else { return false };
        self.shell.capture_plugin_states();
        match nomus_project::save(&self.shell.project, &path) {
            Ok(()) => {
                self.shell
                    .notify(tr_with("Saved {}", &[&path.display()]), false);
                self.shell.mark_saved(path);
                true
            }
            Err(e) => {
                self.shell
                    .notify(tr_with("Could not save: {}", &[&e]), true);
                false
            }
        }
    }

    fn handle_file_request(&mut self, ctx: &egui::Context, req: FileRequest) {
        match req {
            FileRequest::New => self.leave(ctx, Leave::New),
            FileRequest::Open => self.leave(ctx, Leave::Open),
            FileRequest::Restore => self.leave(ctx, Leave::Restore),
            FileRequest::Save => {
                self.save(false);
            }
            FileRequest::SaveAs => {
                self.save(true);
            }
            FileRequest::Export(settings) => self.export(settings),
            FileRequest::ImportMidi => {
                let Some(path) = rfd::FileDialog::new()
                    .add_filter("MIDI file", &["mid", "midi"])
                    .pick_file()
                else {
                    return;
                };
                let name = path
                    .file_stem()
                    .map_or_else(|| "MIDI".into(), |s| s.to_string_lossy().into_owned());
                match std::fs::read(&path) {
                    Ok(data) => self.shell.import_midi(&name, &data),
                    Err(e) => self
                        .shell
                        .notify(tr_with("Could not read {}: {}", &[&name, &e]), true),
                }
            }
            FileRequest::ChooseSampleFolder => {
                if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                    self.shell.add_sample_folder(dir);
                }
            }
            FileRequest::ExportMidi { name, data } => {
                let Some(mut path) = rfd::FileDialog::new()
                    .add_filter("MIDI file", &["mid"])
                    .set_file_name(format!("{name}.mid"))
                    .save_file()
                else {
                    return;
                };
                if path.extension().is_none() {
                    path.set_extension("mid");
                }
                match std::fs::write(&path, data) {
                    Ok(()) => self
                        .shell
                        .notify(tr_with("Exported {}", &[&path.display()]), false),
                    Err(e) => self
                        .shell
                        .notify(tr_with("Could not export MIDI: {}", &[&e]), true),
                }
            }
        }
    }

    /// Folder for new audio takes: "<project> recordings" next to a saved project, else
    /// the app's data folder.
    fn recordings_dir(&self) -> Option<PathBuf> {
        match self.shell.project_path() {
            Some(p) => {
                let stem = p.file_stem().map_or_else(
                    || "Untitled".to_owned(),
                    |s| s.to_string_lossy().into_owned(),
                );
                Some(p.with_file_name(format!("{stem} recordings")))
            }
            None => self.session.recordings_dir(),
        }
    }

    fn handle_record_request(&mut self, req: RecordRequest) {
        match req {
            RecordRequest::Start => {
                let Some(dir) = self.recordings_dir() else {
                    self.shell.cancel_audio_take();
                    self.shell.notify(tr("No folder for recordings"), true);
                    return;
                };
                // "Take 1.wav", "Take 2.wav", …: short names that read well on clips.
                let path = (1..100_000)
                    .map(|n| dir.join(format!("Take {n}.wav")))
                    .find(|p| !p.exists())
                    .unwrap_or_else(|| dir.join("Take.wav"));
                let started = std::fs::create_dir_all(&dir)
                    .map_err(|e| e.to_string())
                    .and_then(|()| {
                        let start = TakeStart {
                            heard: self.audio.as_ref().map(AudioOutput::heard_start),
                            count_in: self.shell.record_skip_seconds(),
                        };
                        Recording::start_at(&path, self.shell.input_device(), start)
                            .map_err(|e| e.to_string())
                    });
                match started {
                    Ok(rec) => {
                        self.recording = Some(rec);
                        if let Some(start) = self.shell.take_start() {
                            self.session.take_started(&path, start);
                        }
                        self.take_opening = Some(Instant::now() + INPUT_TIMEOUT);
                    }
                    Err(e) => {
                        self.shell.cancel_audio_take();
                        self.shell
                            .notify(tr_with("Recording failed: {}", &[&e]), true);
                    }
                }
            }
            RecordRequest::Stop => {
                let Some(rec) = self.recording.take() else {
                    self.shell.cancel_audio_take();
                    return;
                };
                let finished = rec.finish();
                self.session.take_ended();
                let never_started = self.take_opening.take().is_some();
                match finished {
                    // Stopped during the count-in (or right away): nothing was recorded,
                    // so no clip that would point at an empty file.
                    Ok(take) if never_started || take.seconds() < 0.05 => {
                        let _ = std::fs::remove_file(&take.path);
                        self.shell.cancel_audio_take();
                        self.shell
                            .notify(tr("Stopped before recording started: nothing saved"), false);
                    }
                    Ok(take) => {
                        self.shell.add_recorded_clip(&take.path, take.seconds());
                        let mut msg = tr_with(
                            "Recorded {} s to {}",
                            &[&format!("{:.1}", take.seconds()), &take.path.display()],
                        );
                        if take.overruns > 0 {
                            msg.push_str(tr(" (some audio was dropped: the disk was too slow)"));
                        }
                        self.shell.notify(msg, take.overruns > 0);
                    }
                    Err(e) => {
                        self.shell.cancel_audio_take();
                        self.shell
                            .notify(tr_with("Recording failed: {}", &[&e]), true);
                    }
                }
            }
        }
    }

    /// Starts the transport once sound comes in from the input, so the take does not miss
    /// its beginning.
    fn start_take_when_ready(&mut self, ctx: &egui::Context) {
        let (Some(rec), Some(deadline)) = (&self.recording, self.take_opening) else {
            return;
        };
        if rec.is_capturing() || Instant::now() >= deadline {
            self.take_opening = None;
            self.shell.audio_take_started();
        }
        ctx.request_repaint();
    }

    /// Renders the current pattern to a WAV file chosen by the user.
    fn export(&mut self, settings: ExportSettings) {
        let stem = self
            .shell
            .project_path()
            .and_then(Path::file_stem)
            .map_or_else(
                || "nomus-export".to_owned(),
                |s| s.to_string_lossy().into_owned(),
            );
        let (filter, ext) = if settings.format.is_flac() {
            ("FLAC audio", "flac")
        } else {
            ("WAV audio", "wav")
        };
        let target = if settings.stems {
            rfd::FileDialog::new()
                .set_title("Folder for the stems")
                .pick_folder()
        } else {
            rfd::FileDialog::new()
                .add_filter(filter, &[ext])
                .set_file_name(format!("{stem}.{ext}"))
                .save_file()
        };
        let Some(path) = target else {
            return;
        };
        let job = nomus_io::ExportJob {
            plan: self.shell.export_plan(),
            sample_rate: self.sample_rate,
            loops: settings.loops,
            tail_seconds: 2.0,
            depth: match settings.format {
                ExportFormat::Wav16 | ExportFormat::Flac16 => nomus_io::BitDepth::Int16,
                ExportFormat::Wav24 | ExportFormat::Flac24 => nomus_io::BitDepth::Int24,
                ExportFormat::Wav32Float => nomus_io::BitDepth::Float32,
            },
            container: if settings.format.is_flac() {
                nomus_io::Container::Flac
            } else {
                nomus_io::Container::Wav
            },
        };
        let names: Vec<String> = (0..=nomus_core::MIXER_INSERTS)
            .map(|t| {
                self.shell
                    .project
                    .mixer
                    .track(t)
                    .map_or_else(String::new, |m| m.name.clone())
            })
            .collect();
        let mut plugins = self.shell.export_plugins();
        let result = if settings.stems {
            let name_of = |t: u8| names.get(usize::from(t)).cloned().unwrap_or_default();
            nomus_io::export_stems_with(&path, &stem, &job, name_of, &mut plugins)
                .map(|files| tr_with("Exported {} stems to {}", &[&files.len(), &path.display()]))
        } else {
            nomus_io::export_with(&path, &job, &mut plugins).map(|frames| {
                tr_with(
                    "Exported {} s to {}",
                    &[
                        &format!("{:.1}", frames as f64 / f64::from(self.sample_rate)),
                        &path.display(),
                    ],
                )
            })
        };
        let errors = std::mem::take(&mut plugins.errors);
        for e in errors {
            self.shell.notify(e, true);
        }
        match result {
            Ok(done) => self.shell.notify(done, false),
            Err(e) => self.shell.notify(tr_with("Export failed: {}", &[&e]), true),
        }
    }

    /// Moves the sound to the new default output when the device in use goes away.
    fn keep_audio(&mut self, ctx: &egui::Context) {
        let Some(audio) = self.audio.as_mut().filter(|a| a.is_lost()) else {
            return;
        };
        let now = Instant::now();
        if self.retry_audio.is_none_or(|at| now >= at) {
            match audio.reopen() {
                Ok(()) => {
                    self.retry_audio = None;
                    self.shell.notify(
                        tr("The audio output changed: playing on the new one"),
                        false,
                    );
                    return;
                }
                Err(e) => {
                    tracing::warn!("audio output lost: {e}");
                    if self.retry_audio.is_none() {
                        self.shell.notify(
                            tr_with("No sound: the audio output was disconnected ({})", &[&e]),
                            true,
                        );
                    }
                    self.retry_audio = Some(now + AUDIO_RETRY);
                }
            }
        }
        ctx.request_repaint_after(AUDIO_RETRY);
    }

    fn maybe_autosave(&mut self, ctx: &egui::Context) {
        let revision = self.shell.history.revision();
        if revision == self.autosaved_revision {
            return;
        }
        let now = ctx.input(|i| i.time);
        let due = self.last_autosave + AUTOSAVE_SECONDS;
        if now >= due {
            self.shell.capture_plugin_states();
            self.session.autosave(&self.shell.project);
            self.autosaved_revision = revision;
            self.last_autosave = now;
        } else {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(due - now));
        }
    }
}

fn with_extension(path: PathBuf) -> PathBuf {
    if path.extension().is_some() {
        path
    } else {
        path.with_extension(nomus_project::EXTENSION)
    }
}

impl eframe::App for NomusApp {
    /// Runs even while the window is minimized, when it can still be closed (from the
    /// taskbar, for example).
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Every way of closing the window ends up here: its button, ours, Alt+F4, …
        if !self.closing
            && ctx.input(|i| i.viewport().close_requested())
            && self.shell.has_unsaved_changes()
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            self.shell.ask_unsaved(Leave::Close);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.keep_audio(ui.ctx());
        if let Some(audio) = &self.audio {
            self.shell.set_dsp_load(audio.load());
        }
        self.shell.ui(ui);
        if let Some(req) = self.shell.take_file_request() {
            self.handle_file_request(ui.ctx(), req);
        }
        if let Some((leave, answer)) = self.shell.take_unsaved_answer() {
            self.leave_answered(ui.ctx(), leave, answer);
        }
        let cut = self.recording.as_ref().is_some_and(Recording::is_lost);
        if cut {
            self.shell.stop_recording();
        }
        if let Some(req) = self.shell.take_record_request() {
            self.handle_record_request(req);
        }
        if cut {
            self.shell.notify(
                tr("The recording input was disconnected: the take ends there"),
                true,
            );
        }
        self.start_take_when_ready(ui.ctx());
        if let Some(rec) = &self.recording {
            self.shell.set_input_level(rec.take_peak());
        }
        if self.shell.take_recovery_discarded() {
            self.session.recovery_answered(None);
        }
        if self.shell.take_lost_take_answer() {
            self.session.take_ended();
        }
        if self.shell.take_update_check_request() {
            self.updater.check(ui.ctx(), true);
        }
        if self.updater.ui(ui.ctx()) == updater::Action::Restart {
            self.leave(ui.ctx(), Leave::Restart);
        }
        if self.shell.take_input_refresh() {
            self.shell.set_input_devices(Recording::input_names());
        }
        if self.shell.take_input_changed() {
            self.session.save_input_device(self.shell.input_device());
        }
        if let Some(text) = self.shell.take_keymap_change() {
            self.session.save_keymap(&text);
        }
        if let Some(text) = self.shell.take_settings_change() {
            self.session.save_settings(&text);
        }
        self.maybe_autosave(ui.ctx());
    }

    fn on_exit(&mut self) {
        if !self.closing && self.shell.has_unsaved_changes() {
            // The system ended Nomus without letting it ask (logging out of macOS, for
            // example). Keep the work: the next start offers it back.
            self.shell.capture_plugin_states();
            self.session.autosave(&self.shell.project);
        } else {
            self.session.close();
        }
        if self.relaunch_on_exit {
            self.updater.relaunch();
        }
    }
}

/// A short original 4-bar starter beat for the default kit.
fn demo_project() -> Project {
    let mut p = Project::with_default_kit();
    p.name = "First Beat".to_owned();
    let pat = p.patterns[0].id;
    let ids: Vec<_> = p.channels.iter().map(|c| c.id).collect();
    let (kick, snare, hat) = (ids[0], ids[1], ids[2]);
    let mut steps = vec![];
    steps.extend([0u16, 6, 10].map(|i| (kick, i)));
    steps.extend([4u16, 12].map(|i| (snare, i)));
    steps.extend((0..16u16).step_by(2).map(|i| (hat, i)));
    for (ch, i) in steps {
        if let Ok(cmd) = Command::toggle_step(&p, pat, ch, i) {
            let _ = cmd.apply(&mut p);
        }
    }
    p
}

/// Decodes samples with `nomus-io` at the output device's rate.
struct Samples {
    sample_rate: u32,
}

impl SampleBackend for Samples {
    fn load(&self, path: &Path) -> Result<SampleData, String> {
        nomus_io::load_sample(path, self.sample_rate).map_err(|e| e.to_string())
    }

    fn is_audio_file(&self, path: &Path) -> bool {
        nomus_io::is_audio_file(path)
    }
}

/// Folder the sample browser opens in: the user's music folder, else their home.
fn sample_root() -> Option<PathBuf> {
    let dirs = directories::UserDirs::new()?;
    Some(
        dirs.audio_dir()
            .unwrap_or_else(|| dirs.home_dir())
            .to_path_buf(),
    )
}

/// Common folders for the browser's folder menu.
fn sample_places(recordings: Option<PathBuf>) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    if let Some(dirs) = directories::UserDirs::new() {
        let named = [
            ("Music", dirs.audio_dir()),
            ("Downloads", dirs.download_dir()),
            ("Desktop", dirs.desktop_dir()),
            ("Documents", dirs.document_dir()),
            ("Home", Some(dirs.home_dir())),
        ];
        for (name, dir) in named {
            if let Some(d) = dir {
                out.push((name.to_owned(), d.to_path_buf()));
            }
        }
    }
    if let Some(r) = recordings {
        out.push(("Recordings".to_owned(), r));
    }
    out
}

/// Offers the take that a crashed session was recording, if it can be opened.
fn offer_lost_take(shell: &mut Shell, session: &Session, sample_rate: u32) {
    let Some((path, start)) = session.lost_take() else {
        return;
    };
    let _ = nomus_io::center_one_sided(&path);
    match nomus_io::load_sample(&path, sample_rate) {
        Ok(take) if take.seconds() >= 0.05 => shell.offer_lost_take(LostTake {
            seconds: f64::from(take.seconds()),
            path,
            start,
        }),
        _ => session.take_ended(),
    }
}

/// Opens the audio output, or goes on without sound.
fn start_audio(ctx: &egui::Context) -> (Option<AudioOutput>, Option<nomus_ui::EngineHandle>) {
    let ctx = ctx.clone();
    match AudioOutput::start(move || ctx.request_repaint()) {
        Ok((audio, handle)) => (Some(audio), Some(handle)),
        Err(e) => {
            tracing::warn!("audio disabled: {e}");
            (None, None)
        }
    }
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "nomus=info".into()),
        )
        .init();
    tracing::info!(version = env!("CARGO_PKG_VERSION"), "starting Nomus");

    // On Windows `window_icon` sets it; an empty icon keeps eframe from replacing that.
    let icon = if cfg!(windows) {
        egui::IconData::default()
    } else {
        egui::IconData {
            rgba: nomus_ui::logo::icon_rgba(64),
            width: 64,
            height: 64,
        }
    };
    // On Windows the top bar is also the title bar. Elsewhere the system draws the frame;
    // NOMUS_OWN_FRAME=1 turns ours on there, to work on it without a Windows machine.
    let own_frame = cfg!(windows) || std::env::var_os("NOMUS_OWN_FRAME").is_some_and(|v| v == "1");
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        viewport: egui::ViewportBuilder::default()
            .with_title("Nomus")
            .with_app_id("nomus")
            .with_inner_size([1280.0, 760.0])
            .with_min_inner_size([720.0, 420.0])
            .with_decorations(!own_frame)
            .with_icon(icon),
        ..Default::default()
    };
    eframe::run_native(
        "Nomus",
        options,
        Box::new(move |cc| {
            #[cfg(windows)]
            window_icon::set(cc);
            #[cfg(target_os = "macos")]
            mac_quit::close_window_on_quit(cc);
            let (audio, mut engine) = start_audio(&cc.egui_ctx);
            let sample_rate = audio.as_ref().map_or(48_000, AudioOutput::sample_rate);
            let midi = engine
                .as_mut()
                .and_then(nomus_ui::EngineHandle::take_midi_input)
                .map(MidiInputs::connect_all);
            let (session, recovered) = Session::open();
            let mut shell = Shell::new(&cc.egui_ctx, demo_project(), engine);
            shell.set_own_frame(own_frame);
            shell.set_input_device(session.input_device());
            if let Some(keymap) = session.keymap() {
                shell.load_keymap(&keymap);
            }
            shell.load_settings(&cc.egui_ctx, session.settings().as_deref());
            shell.set_sample_backend(Box::new(Samples { sample_rate }), sample_root());
            shell.set_sample_places(sample_places(session.recordings_dir()));
            shell.set_plugin_backend(Box::new(plugins::ClapBackend::new(
                session.plugin_list_path(),
            )));
            // A project given on the command line (double-click on a .nomus file) opens
            // first; work recovered from a crash is offered either way.
            let opened = std::env::args_os()
                .nth(1)
                .map(PathBuf::from)
                .filter(|p| p.extension().is_some_and(|e| e == nomus_project::EXTENSION));
            if let Some(path) = opened {
                match nomus_project::load(&path) {
                    Ok(project) => shell.replace_project(project, Some(path)),
                    Err(e) => shell.notify(tr_with("Could not open: {}", &[&e]), true),
                }
            } else if recovered.is_none()
                && let Some(m) = midi.as_ref().filter(|m| !m.port_names().is_empty())
            {
                shell.notify(
                    tr_with("MIDI input: {}", &[&m.port_names().join(", ")]),
                    false,
                );
            }
            if let Some(project) = recovered {
                shell.offer_recovery(project);
            }
            offer_lost_take(&mut shell, &session, sample_rate);
            let mut updater = Updater::new(session.data_dir().map(Path::to_path_buf));
            updater.check_on_startup(&cc.egui_ctx);
            Ok(Box::new(NomusApp {
                shell,
                audio,
                retry_audio: None,
                _midi: midi,
                recording: None,
                take_opening: None,
                sample_rate,
                session,
                autosaved_revision: 0,
                last_autosave: 0.0,
                updater,
                relaunch_on_exit: false,
                closing: false,
            }))
        }),
    )
    .map_err(|e| anyhow::anyhow!("failed to start the window: {e}"))
}
