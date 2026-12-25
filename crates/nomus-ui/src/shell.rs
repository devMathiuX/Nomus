//! The main window: top bar, browser, and the tabbed workspace.

use std::time::Duration;

use egui::{Align2, CornerRadius, FontId, Key, Modifiers, RichText, Stroke, Ui, vec2};
use nomus_core::{Command, History, PatternId, Project};
use nomus_engine::{EngineCommand, EngineEvent, EngineHandle, FxSync, MIXER_TRACKS};

pub use file::{FileRequest, LostTake};
pub use unsaved::{Leave, UnsavedAnswer};

use crate::i18n::{self, tr};
use crate::logo;
use crate::theme::{self, Palette};
use crate::widgets::{self, Glyph, KnobEdit, StepEdit};

#[path = "shell_instrument.rs"]
mod instrument;

#[path = "shell_file.rs"]
mod file;

#[path = "shell_browser.rs"]
mod browser;

#[path = "shell_export.rs"]
mod export;

#[path = "shell_piano_roll.rs"]
mod piano_roll;

#[path = "shell_playlist.rs"]
mod playlist;

#[path = "shell_view.rs"]
mod view;

#[path = "shell_mixer.rs"]
mod mixer;

#[path = "shell_pattern.rs"]
mod pattern;

#[path = "shell_record.rs"]
mod record;

#[path = "shell_plugins.rs"]
mod plugins;

#[path = "shell_automation.rs"]
mod automation;

#[path = "shell_palette.rs"]
mod command_palette;

#[path = "shell_keys.rs"]
mod keys;

#[path = "shell_unsaved.rs"]
mod unsaved;

#[path = "shell_window.rs"]
mod window;

pub use browser::SampleBackend;
pub use export::{ExportFormat, ExportSettings};
pub use plugins::{ExportPlugins, ParamListing, PluginBackend, PluginListing};
pub use record::RecordRequest;

/// The channel name button in the rack; the selected channel gets an accent outline.
/// Fixed width (long names are cut with an ellipsis) so step grids line up. `color` is
/// the colour of the mixer insert the channel feeds, shown as a bar on the left.
fn channel_name_button(
    ui: &mut Ui,
    p: &Palette,
    name: &str,
    selected: bool,
    color: Option<nomus_core::Color>,
) -> egui::Response {
    let button = egui::Button::new(RichText::new(name).color(p.text_primary))
        .truncate()
        .fill(p.bg_raised)
        .stroke(if selected {
            egui::Stroke::new(1.0, p.accent_pulse)
        } else {
            egui::Stroke::NONE
        });
    let r = ui.add_sized(vec2(104.0, 24.0), button);
    if let Some(c) = color {
        let bar = egui::Rect::from_min_size(r.rect.min, vec2(4.0, r.rect.height()));
        let radius = CornerRadius {
            nw: 6,
            sw: 6,
            ne: 0,
            se: 0,
        };
        ui.painter().rect_filled(bar, radius, mixer::color32(c));
    }
    r.on_hover_text(format!(
        "{name}\nSelect for MIDI and the Piano Roll, open instrument settings (click) · more \
         (right-click)"
    ))
}

/// What the channel context menu asked for.
enum MenuAction {
    Edit(Box<Command>),
    PianoRoll,
    Automate(nomus_core::AutomationTarget),
}

/// The channel name button's context menu.
fn channel_menu(ui: &mut Ui, project: &Project, ch: &nomus_core::Channel) -> Option<MenuAction> {
    let mut action =
        Shell::route_menu(ui, project, ch.insert, ch.id).map(|c| MenuAction::Edit(Box::new(c)));
    if ui.button(crate::i18n::tr("Open in Piano Roll")).clicked() {
        action = Some(MenuAction::PianoRoll);
        ui.close();
    }
    ui.menu_button(crate::i18n::tr("Automate"), |ui| {
        if ui.button(crate::i18n::tr("Volume")).clicked() {
            action = Some(MenuAction::Automate(
                nomus_core::AutomationTarget::ChannelVolume(ch.id),
            ));
            ui.close();
        }
        if ui.button(crate::i18n::tr("Pan")).clicked() {
            action = Some(MenuAction::Automate(
                nomus_core::AutomationTarget::ChannelPan(ch.id),
            ));
            ui.close();
        }
    });
    if ui.button(crate::i18n::tr("Delete channel")).clicked() {
        action = Some(MenuAction::Edit(Box::new(Command::RemoveChannel {
            channel: ch.id,
            next_id: None,
        })));
        ui.close();
    }
    action
}

/// Routes a knob gesture: previews go straight to the model, commits go through history.
fn knob_edit(
    edit: KnobEdit,
    preview: &mut Vec<Command>,
    cmds: &mut Vec<Command>,
    make: impl Fn(f32) -> Command,
) {
    match edit {
        KnobEdit::Preview(v) => preview.push(make(v)),
        KnobEdit::Commit { from, to } => {
            preview.push(make(from));
            cmds.push(make(to));
        }
        KnobEdit::None => {}
    }
}

/// Where a row of step cells puts its edits.
struct RackEdits<'a> {
    cmds: &'a mut Vec<Command>,
    preview: &'a mut Vec<Command>,
    auditions: &'a mut Vec<(usize, f32)>,
}

/// Draws one channel's step cells and turns gestures into commands.
fn step_row(
    ui: &mut Ui,
    p: &Palette,
    pattern: &nomus_core::Pattern,
    channel: nomus_core::ChannelId,
    index: usize,
    playhead: Option<u16>,
    out: &mut RackEdits<'_>,
) {
    for i in 0..pattern.length {
        let step = pattern.step(channel, i);
        let alt = (i / 4) % 2 == 0;
        let (r, edit) = widgets::step_cell(
            ui,
            p,
            vec2(22.0, 24.0),
            step.on,
            step.velocity,
            alt,
            playhead == Some(i),
        );
        let set = |step: nomus_core::Step| Command::SetStep {
            pattern: pattern.id,
            channel,
            index: i,
            step,
        };
        match edit {
            StepEdit::Toggle => {
                if !step.on {
                    out.auditions
                        .push((index, f32::from(step.velocity) / 127.0));
                }
                out.cmds.push(set(nomus_core::Step {
                    on: !step.on,
                    ..step
                }));
            }
            StepEdit::PreviewVelocity(v) => out.preview.push(set(nomus_core::Step {
                velocity: v,
                ..step
            })),
            StepEdit::CommitVelocity { from, to } => {
                out.preview.push(set(nomus_core::Step {
                    velocity: from,
                    ..step
                }));
                out.cmds.push(set(nomus_core::Step {
                    velocity: to,
                    ..step
                }));
            }
            StepEdit::None => {}
        }
        if r.hovered() && step.on {
            r.on_hover_text(format!(
                "Velocity {}  (right-drag to change)",
                step.velocity
            ));
        }
    }
}

/// Workspace tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    /// Step sequencer.
    ChannelRack,
    /// Note editor.
    PianoRoll,
    /// Arrangement.
    Playlist,
    /// Mixer.
    Mixer,
}

impl Tab {
    const ALL: [Self; 4] = [
        Self::ChannelRack,
        Self::PianoRoll,
        Self::Playlist,
        Self::Mixer,
    ];

    fn label(self) -> &'static str {
        tr(match self {
            Self::ChannelRack => "Channel Rack",
            Self::PianoRoll => "Piano Roll",
            Self::Playlist => "Playlist",
            Self::Mixer => "Mixer",
        })
    }

    /// Name used in the settings file.
    fn key(self) -> &'static str {
        match self {
            Self::ChannelRack => "channel_rack",
            Self::PianoRoll => "piano_roll",
            Self::Playlist => "playlist",
            Self::Mixer => "mixer",
        }
    }

    fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.key() == key)
    }
}

/// Transport state as the UI sees it.
///
/// With an engine, the playhead comes from engine position events and is extrapolated
/// between them. Without one (no audio device), a UI clock stands in.
#[derive(Debug, Clone, Copy, Default)]
struct Transport {
    playing: bool,
    /// `egui` input time of the reference point, in seconds.
    started_at: f64,
    /// Engine position in steps at `started_at`.
    steps_at: f64,
}

/// Everything the main window needs.
#[derive(Debug)]
#[allow(clippy::struct_excessive_bools)] // independent UI toggles, not a state machine
pub struct Shell {
    /// The open project.
    pub project: Project,
    /// Its undo history.
    pub history: History,
    palette: Palette,
    tab: Tab,
    pattern: PatternId,
    browser_open: bool,
    about_open: bool,
    settings_open: bool,
    /// View shown in the bottom panel under the main one (`None` = closed).
    dock: Option<Tab>,
    /// Height of the bottom panel, remembered between sessions.
    dock_h: f32,
    /// The Playlist and Piano Roll scroll to keep the playhead in view.
    follow: bool,
    /// Show the velocity graph of the selected channel in the Channel Rack.
    velocity_graph: bool,
    /// `egui` time of the current frame.
    frame_time: f64,
    /// The user asked to check for updates (from the About window).
    update_check_requested: bool,
    reduce_motion: bool,
    palette_state: command_palette::PaletteState,
    metronome: bool,
    /// Transport plays the Playlist (song) instead of the current pattern.
    song_mode: bool,
    /// Tempo when the current BPM drag started (the whole drag is one undo step).
    bpm_drag_start: Option<(f32, Vec<nomus_core::Clip>)>,
    transport: Transport,
    engine: Option<EngineHandle>,
    /// The project changed in a way the current render plan does not reflect.
    plan_dirty: bool,
    sent_revision: u64,
    sent_pattern: Option<PatternId>,
    meter: [f32; 2],
    /// Decaying post-fader peaks per mixer track (`[0]` = master).
    track_meters: [[f32; 2]; MIXER_TRACKS],
    /// Effect kinds the engine has instances for.
    fx_sync: FxSync,
    dsp_load: f32,
    files: file::FileState,
    /// Channel whose instrument editor window is open.
    editing: Option<nomus_core::ChannelId>,
    browser: browser::BrowserState,
    export: export::ExportState,
    piano: piano_roll::PianoState,
    playlist: playlist::PlaylistState,
    mixer: mixer::MixerState,
    /// Mixer slot whose effect editor is open: (track, slot).
    fx_editing: Option<(u8, usize)>,
    patterns: pattern::PatternState,
    record: record::RecordState,
    plugins: plugins::PluginState,
    automation: automation::AutomationState,
    keymap: keys::Keymap,
    keys: keys::KeysState,
    unsaved: unsaved::UnsavedState,
    /// The window has no system title bar: the top bar moves, resizes and closes it.
    own_frame: bool,
}

/// `seconds` as `m:ss.cc` (minutes, seconds, hundredths).
pub(crate) fn format_time(seconds: f64) -> String {
    let cs = (seconds.max(0.0) * 100.0).round() as u64;
    format!("{}:{:02}.{:02}", cs / 6000, (cs / 100) % 60, cs % 100)
}

/// Consumes a bare key press used as a shortcut, unless a text field (or another widget
/// that takes typing) has keyboard focus.
pub(crate) fn plain_key(ui: &Ui, key: Key) -> bool {
    !ui.memory(|m| m.focused().is_some()) && ui.input_mut(|i| i.consume_key(Modifiers::NONE, key))
}

impl Shell {
    /// Builds the shell around `project` and installs theme and fonts into `ctx`.
    ///
    /// `engine` is the handle of a running audio engine, or `None` when no audio device
    /// is available (the UI then runs on its own clock, silently).
    pub fn new(ctx: &egui::Context, project: Project, engine: Option<EngineHandle>) -> Self {
        theme::install_fonts(ctx);
        let palette = Palette::NIGHT;
        theme::apply(ctx, &palette);
        let pattern = project.patterns[0].id;
        Self {
            project,
            history: History::new(),
            palette,
            tab: Tab::Playlist,
            pattern,
            browser_open: true,
            about_open: false,
            settings_open: false,
            dock: Some(Tab::ChannelRack),
            dock_h: 260.0,
            follow: true,
            velocity_graph: false,
            frame_time: 0.0,
            update_check_requested: false,
            reduce_motion: false,
            palette_state: command_palette::PaletteState::default(),
            metronome: false,
            song_mode: false,
            bpm_drag_start: None,
            transport: Transport::default(),
            engine,
            plan_dirty: true,
            sent_revision: 0,
            sent_pattern: None,
            meter: [0.0; 2],
            track_meters: [[0.0; 2]; MIXER_TRACKS],
            fx_sync: FxSync::default(),
            dsp_load: 0.0,
            files: file::FileState::default(),
            editing: None,
            browser: browser::BrowserState::default(),
            export: export::ExportState::default(),
            piano: piano_roll::PianoState::default(),
            playlist: playlist::PlaylistState::default(),
            mixer: mixer::MixerState::default(),
            fx_editing: None,
            patterns: pattern::PatternState::default(),
            record: record::RecordState::default(),
            plugins: plugins::PluginState::default(),
            automation: automation::AutomationState::default(),
            keymap: keys::Keymap::default(),
            keys: keys::KeysState::default(),
            unsaved: unsaved::UnsavedState::default(),
            own_frame: false,
        }
    }

    /// Whether the user asked to check for updates since the last call.
    pub fn take_update_check_request(&mut self) -> bool {
        std::mem::take(&mut self.update_check_requested)
    }

    /// Reports the audio callback load (fraction of the real-time budget).
    pub fn set_dsp_load(&mut self, load: f32) {
        self.dsp_load = load;
    }

    fn send(&mut self, cmd: EngineCommand) {
        if let Some(engine) = &mut self.engine {
            // A full queue means the audio thread is not running; dropping is harmless.
            let _ = engine.send(cmd);
        }
    }

    /// Recompiles and sends the render plan when the project or pattern changed.
    fn sync_engine(&mut self) {
        let revision = self.history.revision();
        if !self.plan_dirty
            && revision == self.sent_revision
            && self.sent_pattern == Some(self.pattern)
        {
            return;
        }
        self.sync_plugins();
        let plan = self.current_plan();
        if let Some(sr) = self.engine.as_ref().map(EngineHandle::sample_rate) {
            // Effect units are created here (UI thread) and must arrive before the plan.
            for cmd in self.fx_sync.commands(&plan, sr) {
                self.send(cmd);
            }
        }
        self.send(EngineCommand::SetPlan(Box::new(plan)));
        self.plan_dirty = false;
        self.sent_revision = revision;
        self.sent_pattern = Some(self.pattern);
    }

    fn poll_engine(&mut self, now: f64) {
        let Some(engine) = &mut self.engine else {
            return;
        };
        let mut latest = None;
        let mut peak = [0.0f32; 2];
        let mut tracks = [[0.0f32; 2]; MIXER_TRACKS];
        let mut live = Vec::new();
        engine.drain_events(|e| match e {
            EngineEvent::Position { playing, steps } => latest = Some((playing, steps)),
            EngineEvent::Meter { left, right } => {
                peak[0] = peak[0].max(left);
                peak[1] = peak[1].max(right);
            }
            EngineEvent::TrackMeters(m) => {
                for (acc, v) in tracks.iter_mut().zip(m) {
                    acc[0] = acc[0].max(v[0]);
                    acc[1] = acc[1].max(v[1]);
                }
            }
            EngineEvent::MidiNote {
                key,
                velocity,
                steps,
                playing,
            } => live.push(record::LiveNote {
                key,
                velocity,
                steps,
                playing,
            }),
        });
        if !live.is_empty() {
            self.record_midi(&live);
        }
        self.retire_plugins();
        for (m, p) in self.track_meters.iter_mut().zip(tracks) {
            m[0] = p[0].max(m[0] * 0.8);
            m[1] = p[1].max(m[1] * 0.8);
        }
        if let Some((true, steps)) = latest
            && self.transport.playing
        {
            self.transport.started_at = now;
            self.transport.steps_at = steps;
        }
        // Simple peak-hold with decay so meters fall smoothly between UI frames.
        for (m, p) in self.meter.iter_mut().zip(peak) {
            *m = p.max(*m * 0.8);
        }
    }

    /// Audio files dropped outside the Playlist: new sampler channels on the Channel
    /// Rack, Playlist clips at the song end anywhere else.
    fn handle_dropped_files(&mut self, ui: &Ui) {
        let dropped: Vec<std::path::PathBuf> = ui.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        if dropped.is_empty() {
            return;
        }
        if self.tab == Tab::ChannelRack {
            for path in &dropped {
                if self.is_audio_file(path) {
                    self.add_sampler_channel(path);
                }
            }
        } else {
            self.drop_audio_files(&dropped, None);
            self.tab = Tab::Playlist;
        }
    }

    fn edit(&mut self, cmd: Command) {
        self.plan_dirty = true;
        // Commands built from the current UI state are valid by construction; a rejected
        // command leaves the project untouched, so it is safe to ignore here.
        let _ = self.history.apply(&mut self.project, cmd);
    }

    /// Current playback position in beats (0 when stopped).
    fn beat_position(&self, now: f64) -> f64 {
        if self.transport.playing {
            let elapsed = (now - self.transport.started_at).max(0.0);
            self.transport.steps_at / 4.0 + elapsed * f64::from(self.project.bpm) / 60.0
        } else {
            0.0
        }
    }

    fn toggle_play(&mut self, now: f64) {
        if self.transport.playing {
            self.transport = Transport {
                playing: false,
                started_at: now,
                steps_at: 0.0,
            };
            self.transport_stopped();
            self.stop_preview();
            self.send(EngineCommand::Stop);
        } else if self.is_recording_audio() {
            // The input is still opening: end the take before it starts.
            self.stop_recording();
        } else if self.record.armed && self.song_mode {
            self.begin_audio_take();
        } else {
            self.stop_preview();
            if self.song_mode {
                self.playlist.play_from = self.playlist.marker.floor() as u32;
                self.plan_dirty = true;
            }
            self.start_transport(now, 0);
        }
    }

    /// Starts the engine from the beginning of the plan after `count_in` steps of clicks.
    /// In song mode playback starts exactly at the marker (between steps too), unless a
    /// loop region or a take decides the start.
    fn start_transport(&mut self, now: f64, count_in: u32) {
        let into = if self.song_mode
            && self.project.playlist.loop_region.is_none()
            && !self.is_recording_audio()
        {
            (self.playlist.marker - f64::from(self.playlist.play_from)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.transport = Transport {
            playing: true,
            started_at: now,
            steps_at: into - f64::from(count_in),
        };
        self.sync_engine();
        if count_in > 0 {
            self.send(EngineCommand::CountIn(count_in));
        }
        if into > 0.0 {
            self.send(EngineCommand::PlayFrom(into));
        } else {
            self.send(EngineCommand::Play);
        }
    }

    fn undo(&mut self) {
        self.commit_take();
        self.history.undo(&mut self.project);
        self.plan_dirty = true;
    }

    fn redo(&mut self) {
        self.commit_take();
        self.history.redo(&mut self.project);
        self.plan_dirty = true;
    }

    fn toggle_metronome(&mut self) {
        self.metronome = !self.metronome;
        self.send(EngineCommand::SetMetronome(self.metronome));
    }

    /// Draws one frame. Requests repaints only while something moves.
    pub fn ui(&mut self, ui: &mut Ui) {
        let now = ui.input(|i| i.time);
        self.frame_time = now;
        self.poll_engine(now);
        self.unsaved_escape(ui);
        if !self.asking_unsaved() {
            self.handle_palette_shortcut(ui);
            if !self.palette_state_open() {
                self.handle_shortcuts(ui);
            }
        }
        self.update_title(ui);
        let beat = self.beat_position(now);

        egui::Panel::top("top_bar")
            .frame(
                egui::Frame::new()
                    .fill(self.palette.bg_surface)
                    .stroke(Stroke::new(1.0, self.palette.line_subtle))
                    .inner_margin(vec2(10.0, 7.0)),
            )
            .show(ui, |ui| {
                if self.own_frame {
                    self.title_bar(ui, |s, ui| s.top_bar(ui, now, beat));
                } else {
                    self.top_bar(ui, now, beat);
                }
            });

        if self.browser_open {
            egui::Panel::left("browser")
                .default_size(220.0)
                .frame(
                    egui::Frame::new()
                        .fill(self.palette.bg_surface)
                        .inner_margin(10.0),
                )
                .show(ui, |ui| self.browser(ui));
        }

        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(self.palette.bg_base)
                    .inner_margin(10.0),
            )
            .show(ui, |ui| {
                self.tabs(ui);
                ui.add_space(6.0);
                self.dock_panel(ui, beat);
                let framed = egui::Frame::new()
                    .fill(self.palette.bg_surface)
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(10.0)
                    .show(ui, |ui| {
                        ui.set_min_size(ui.available_size());
                        self.view(ui, self.tab, beat);
                    });
                // A file dragged from the browser onto the Channel Rack: a sampler channel.
                if self.tab == Tab::ChannelRack
                    && let Some(payload) = framed
                        .response
                        .dnd_release_payload::<browser::DraggedSample>()
                {
                    self.add_sampler_channel(&payload.0);
                }
            });

        if self.tab != Tab::Playlist {
            self.handle_dropped_files(ui);
        }
        if self.about_open {
            self.about(ui, beat);
        }
        self.banners(ui, now);
        self.instrument_window(ui);
        self.export_window(ui);
        self.effect_window(ui);
        self.automation_window(ui);
        self.command_palette(ui);
        self.settings_window(ui);
        self.shortcuts_window(ui);
        self.unsaved_question(ui);
        if self.own_frame {
            window::resize_borders(ui.ctx());
        }

        self.sync_engine();
        self.open_pending_effect();
        self.sync_midi_target();
        if let Some(wait) = self.tick_plugins() {
            // Open plugin editors need their timers serviced on this thread.
            ui.ctx().request_repaint_after(wait);
        }

        if self.transport.playing {
            // Wake up at the next sixteenth-note boundary, or for the next meter tick
            // (≤ 30 Hz) when audio is running. Never redraw continuously.
            let steps = beat * 4.0;
            let to_next = (steps.floor() + 1.0 - steps) / 4.0 * 60.0 / f64::from(self.project.bpm);
            let wait = if self.engine.is_some() {
                to_next.min(1.0 / 30.0)
            } else {
                to_next
            };
            ui.ctx()
                .request_repaint_after(Duration::from_secs_f64(wait.max(0.001)));
        } else if self.meter.iter().any(|m| *m > 0.001) {
            // Let meters fall back to zero after stopping (voices ring out).
            ui.ctx()
                .request_repaint_after(Duration::from_secs_f64(1.0 / 30.0));
        }
    }

    /// Play, stop, record-arm, metronome and count-in buttons.
    fn transport_buttons(&mut self, ui: &mut Ui, now: f64) {
        let p = self.palette;
        let keys = |a| {
            let k = self.keymap.hint(ui.ctx(), a);
            if k.is_empty() {
                String::new()
            } else {
                format!(" ({k})")
            }
        };
        let (play_keys, rec_keys, metro_keys) = (
            keys(command_palette::Action::PlayStop),
            keys(command_palette::Action::ToggleRecord),
            keys(command_palette::Action::ToggleMetronome),
        );
        let play = widgets::glyph_button(ui, &p, Glyph::Play, self.transport.playing, 28.0)
            .on_hover_text(format!("{}{play_keys}", tr("Play / pause")));
        if play.clicked() && !self.transport.playing {
            self.toggle_play(now);
        }
        let stop = widgets::glyph_button(ui, &p, Glyph::Stop, false, 28.0)
            .on_hover_text(format!("{}{play_keys}", tr("Stop")));
        if stop.clicked() && self.transport.playing {
            self.toggle_play(now);
        }
        let rec = widgets::glyph_button(ui, &p, Glyph::Record, self.record.armed, 28.0)
            .on_hover_text(format!(
                "{}{rec_keys}. {}",
                tr("Record arm"),
                tr(
                    "Pattern mode: MIDI notes into the pattern. Song mode: the audio input, \
                    as a clip where playback starts."
                )
            ));
        if rec.clicked() {
            self.toggle_record();
        }
        let metro = widgets::glyph_button(ui, &p, Glyph::Metronome, self.metronome, 28.0)
            .on_hover_text(format!("{}{metro_keys}", tr("Metronome")));
        if metro.clicked() {
            self.toggle_metronome();
        }
        let count = widgets::glyph_button(ui, &p, Glyph::CountIn, self.playlist.count_in, 28.0)
            .on_hover_text(tr("Count-in: one bar of clicks before recording starts"));
        if count.clicked() {
            self.playlist.count_in = !self.playlist.count_in;
        }
    }

    fn top_bar(&mut self, ui: &mut Ui, now: f64, beat: f64) {
        let p = self.palette;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            // 1. File and transport.
            let lit = logo::lit_cells(self.transport.playing, beat, self.reduce_motion);
            let r = logo::mark(ui, 26.0, &p, lit).interact(egui::Sense::click());
            if r.on_hover_text(tr("About Nomus")).clicked() {
                self.about_open = true;
            }
            ui.add_space(4.0);
            self.file_menu(ui);
            widgets::divider(ui, &p, 26.0);
            self.transport_buttons(ui, now);
            widgets::divider(ui, &p, 26.0);

            // 2. Time and tempo.
            self.mode_toggle(ui);
            ui.add_space(4.0);
            let mut bpm = self.project.bpm;
            let drag = ui
                .add(
                    egui::DragValue::new(&mut bpm)
                        .range(nomus_core::MIN_BPM..=nomus_core::MAX_BPM)
                        .speed(0.25)
                        .fixed_decimals(1)
                        .custom_formatter(|v, _| format!("{v:.1}")),
                )
                .on_hover_text(tr("Tempo. Drag or type a value."));
            ui.label(RichText::new("BPM").size(10.0).color(p.text_muted));
            self.bpm_edit(&drag, bpm);
            self.time_signature(ui);
            // In a narrow window the clock gives way to the settings button.
            if ui.available_width() >= 190.0 {
                ui.add_space(4.0);
                self.position_display(ui, beat);
            }

            // 3. System.
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if widgets::glyph_button(ui, &p, Glyph::Gear, self.settings_open, 28.0)
                    .on_hover_text(tr("Settings: language, theme, sample folders, shortcuts"))
                    .clicked()
                {
                    self.settings_open = !self.settings_open;
                }
                ui.add_space(6.0);
                let tip = if self.engine.is_some() {
                    tr("Master peak level")
                } else {
                    tr("No audio output device found")
                };
                if ui.available_width() >= 72.0 {
                    widgets::peak_meter(ui, &p, self.meter, vec2(72.0, 10.0)).on_hover_text(tip);
                }
                if self.own_frame {
                    self.window_title(ui);
                }
            });
        });
    }

    /// The song position in a dark capsule: minutes:seconds, then bar:beat:step.
    fn position_display(&self, ui: &mut Ui, beat: f64) {
        let p = self.palette;
        let at = if self.song_mode {
            self.song_step(beat)
                .unwrap_or(f64::from(self.playlist.play_from))
        } else {
            (beat * 4.0).max(0.0)
        };
        let steps = at.floor() as u64;
        let time = self.project.time_signature;
        let per_bar = u64::from(time.steps_per_bar());
        let per_beat = u64::from(time.steps_per_beat());
        let bar = steps / per_bar + 1;
        let beat_in_bar = (steps % per_bar) / per_beat + 1;
        let step = steps % per_bar % per_beat + 1;
        egui::Frame::new()
            .fill(p.bg_deep)
            .corner_radius(CornerRadius::same(6))
            .inner_margin(egui::Margin::symmetric(10, 3))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                // Monospaced digits keep the clock from jumping while it runs.
                ui.label(
                    RichText::new(format_time(self.steps_to_seconds(at)))
                        .font(FontId::monospace(18.0))
                        .color(p.text_primary),
                )
                .on_hover_text(tr("Song position (minutes : seconds)"));
                ui.label(
                    RichText::new(format!("{bar}:{beat_in_bar}:{step}"))
                        .font(FontId::monospace(12.0))
                        .color(p.text_muted),
                )
                .on_hover_text(tr("Bar : beat : step"));
            });
    }

    /// Live tempo preview while dragging; one undoable edit per gesture or typed value.
    fn bpm_edit(&mut self, drag: &egui::Response, bpm: f32) {
        if drag.drag_started() {
            self.bpm_drag_start = Some((self.project.bpm, self.project.playlist.clips.clone()));
        }
        if drag.changed() {
            self.set_tempo(bpm);
        }
        if drag.drag_stopped()
            && let Some((bpm, clips)) = self.bpm_drag_start.take()
        {
            let end = Command::SetTempo {
                bpm: self.project.bpm,
                clips: self.project.playlist.clips.clone(),
            };
            let _ = Command::SetTempo { bpm, clips }.apply(&mut self.project);
            self.edit(end);
        }
    }

    fn swing_knob(&mut self, ui: &mut Ui) {
        let p = self.palette;
        let (r, edit) = widgets::knob(ui, &p, self.project.swing, 0.0..=1.0, 0.0, 22.0);
        r.on_hover_text(format!(
            "Swing {:.0}%  ({})",
            self.project.swing * 100.0,
            tr("drag, double-click = straight")
        ));
        match edit {
            KnobEdit::Preview(v) => {
                let _ = Command::SetSwing(v).apply(&mut self.project);
                self.plan_dirty = true;
            }
            KnobEdit::Commit { from, to } => {
                let _ = Command::SetSwing(from).apply(&mut self.project);
                self.edit(Command::SetSwing(to));
            }
            KnobEdit::None => {}
        }
        ui.label(RichText::new("SWING").size(10.0).color(p.text_muted));
    }

    fn time_signature(&mut self, ui: &mut Ui) {
        let ts = self.project.time_signature;
        let mut chosen = ts;
        egui::ComboBox::from_id_salt("time_signature")
            .width(52.0)
            .selected_text(
                RichText::new(format!("{}/{}", ts.numerator, ts.denominator))
                    .font(FontId::monospace(13.0)),
            )
            .show_ui(ui, |ui| {
                for (n, d) in [(2, 4), (3, 4), (4, 4), (5, 4), (6, 8), (7, 8), (12, 8)] {
                    let value = nomus_core::TimeSignature {
                        numerator: n,
                        denominator: d,
                    };
                    ui.selectable_value(&mut chosen, value, format!("{n}/{d}"));
                }
            })
            .response
            .on_hover_text(tr("Time signature"));
        if chosen != ts {
            self.edit(Command::SetTimeSignature(chosen));
        }
    }

    fn browser(&mut self, ui: &mut Ui) {
        let p = self.palette;
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr("BROWSER")).size(11.0).color(p.text_muted));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let showing = &mut self.plugins.showing;
                ui.selectable_value(showing, true, tr("Plugins"));
                ui.selectable_value(showing, false, tr("Samples"));
            });
        });
        ui.add_space(4.0);
        if self.plugins.showing {
            self.plugin_browser(ui);
        } else {
            self.sample_browser(ui);
        }
    }

    /// The Settings window, centred: language, appearance, folders and shortcuts.
    fn settings_window(&mut self, ui: &mut Ui) {
        if !self.settings_open {
            return;
        }
        let mut open = true;
        egui::Window::new(tr("Settings"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .min_width(380.0)
            .show(ui.ctx(), |ui| {
                let p = self.palette;
                let heading = |ui: &mut Ui, text: &str| {
                    ui.add_space(4.0);
                    ui.label(RichText::new(text).size(11.0).color(p.text_muted));
                };
                heading(ui, tr("LANGUAGE"));
                let mut lang = i18n::language();
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut lang, i18n::Language::English, "English");
                    ui.selectable_value(&mut lang, i18n::Language::Spanish, "Español");
                });
                if lang != i18n::language() {
                    i18n::set_language(lang);
                    self.keys.settings_changed = true;
                }
                ui.add_space(6.0);
                heading(ui, tr("APPEARANCE"));
                let mut light = !self.palette.dark;
                ui.horizontal(|ui| {
                    ui.label(tr("Theme"));
                    ui.selectable_value(&mut light, false, tr("Dark"));
                    ui.selectable_value(&mut light, true, tr("Light (Nomus Paper)"));
                });
                if light == self.palette.dark {
                    self.set_light_theme(ui.ctx(), light);
                }
                if ui
                    .checkbox(&mut self.reduce_motion, tr("Reduce motion"))
                    .changed()
                {
                    self.keys.settings_changed = true;
                }
                ui.add_space(6.0);
                heading(ui, tr("SAMPLE FOLDERS"));
                self.sample_folder_settings(ui);
                ui.add_space(6.0);
                heading(ui, tr("KEYBOARD"));
                if ui.button(tr("Keyboard shortcuts…")).clicked() {
                    self.keys.open = true;
                }
            });
        self.settings_open = open;
    }

    fn view(&mut self, ui: &mut Ui, tab: Tab, beat: f64) {
        match tab {
            Tab::ChannelRack => self.channel_rack(ui, beat),
            Tab::PianoRoll => self.piano_roll(ui, beat),
            Tab::Playlist => self.playlist(ui, beat),
            Tab::Mixer => self.mixer(ui),
        }
    }

    /// The bottom panel: a second view under the main one (like the Channel Rack under
    /// the Playlist), so both can be used at once. Resizable; its height and view are
    /// remembered. The view never grows the panel: what does not fit scrolls.
    fn dock_panel(&mut self, ui: &mut Ui, beat: f64) {
        let Some(mut dock) = self.dock else {
            return;
        };
        if dock == self.tab {
            // Show another view for now; the choice comes back with the next main view.
            dock = [Tab::ChannelRack, Tab::Playlist, Tab::Mixer, Tab::PianoRoll]
                .into_iter()
                .find(|t| *t != self.tab)
                .unwrap_or(Tab::ChannelRack);
        }
        let p = self.palette;
        let max_h = (ui.available_height() - 160.0).max(140.0);
        let shown = egui::Panel::bottom("dock")
            .resizable(true)
            .default_size(self.dock_h.clamp(120.0, max_h))
            .min_size(120.0)
            .max_size(max_h)
            .frame(
                egui::Frame::new()
                    .fill(p.bg_surface)
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(egui::Margin {
                        left: 10,
                        right: 10,
                        top: 6,
                        bottom: 8,
                    })
                    .outer_margin(egui::Margin {
                        top: 6,
                        ..Default::default()
                    }),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    for t in Tab::ALL.into_iter().filter(|t| *t != self.tab) {
                        let on = t == dock;
                        // `dock` is what is shown (it may stand in for the choice).
                        let text = RichText::new(t.label()).size(11.0).color(if on {
                            p.text_primary
                        } else {
                            p.text_muted
                        });
                        if ui.selectable_label(on, text).clicked() {
                            self.dock = Some(t);
                            self.keys.settings_changed = true;
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .small_button("×")
                            .on_hover_text(tr("Close the bottom panel"))
                            .clicked()
                        {
                            self.dock = None;
                            self.keys.settings_changed = true;
                        }
                    });
                });
                ui.add_space(4.0);
                // A fixed area: the view inside cannot make the panel taller.
                let rect = ui.available_rect_before_wrap();
                ui.allocate_rect(rect, egui::Sense::hover());
                let mut child = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(rect)
                        .layout(egui::Layout::top_down(egui::Align::Min)),
                );
                child.set_clip_rect(rect.intersect(ui.clip_rect()));
                if let Some(chosen) = self.dock {
                    let shown = if chosen == self.tab { dock } else { chosen };
                    self.view(&mut child, shown, beat);
                }
            });
        let h = shown.response.rect.height();
        if (h - self.dock_h).abs() > 1.0 && !ui.input(|i| i.pointer.any_down()) {
            self.dock_h = h;
            self.keys.settings_changed = true;
        }
        if dock == Tab::ChannelRack
            && let Some(payload) = shown
                .response
                .dnd_release_payload::<browser::DraggedSample>()
        {
            self.add_sampler_channel(&payload.0);
        }
    }

    fn tabs(&mut self, ui: &mut Ui) {
        let p = self.palette;
        ui.horizontal(|ui| {
            for t in Tab::ALL {
                let selected = self.tab == t;
                let text = RichText::new(t.label()).color(if selected {
                    p.text_primary
                } else {
                    p.text_muted
                });
                let r = ui
                    .add(egui::Button::new(text).fill(if selected {
                        p.bg_surface
                    } else {
                        p.bg_base
                    }))
                    .on_hover_text({
                        let keys = self
                            .keymap
                            .hint(ui.ctx(), command_palette::Action::ShowTab(t));
                        if keys.is_empty() {
                            t.label().to_owned()
                        } else {
                            format!("{} ({keys})", t.label())
                        }
                    });
                if selected {
                    let rect = r.rect;
                    ui.painter().line_segment(
                        [
                            rect.left_bottom() + vec2(6.0, 0.0),
                            rect.right_bottom() - vec2(6.0, 0.0),
                        ],
                        Stroke::new(2.0, p.accent_pulse),
                    );
                }
                if r.clicked() && self.tab != t {
                    self.tab = t;
                    self.keys.settings_changed = true;
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let open = self.dock.is_some();
                if widgets::glyph_button(ui, &p, Glyph::Dock, open, 26.0)
                    .on_hover_text(tr("Bottom panel: a second view under this one"))
                    .clicked()
                {
                    self.dock = if open { None } else { Some(Tab::ChannelRack) };
                    self.keys.settings_changed = true;
                }
            });
        });
    }

    /// The Channel Rack toolbar: the pattern being edited, its variations, length and
    /// swing, and the velocity graph switch.
    fn rack_toolbar(&mut self, ui: &mut Ui) {
        let p = self.palette;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let name = self
                .project
                .pattern(self.pattern)
                .map_or("–", |x| x.name.as_str())
                .to_owned();
            egui::ComboBox::from_id_salt("pattern_selector")
                .selected_text(name)
                .width(130.0)
                .show_ui(ui, |ui| {
                    let mut chosen = self.pattern;
                    for pat in &self.project.patterns {
                        ui.selectable_value(&mut chosen, pat.id, &pat.name);
                    }
                    self.pattern = chosen;
                })
                .response
                .on_hover_text(tr("Pattern being edited"));
            if widgets::glyph_button(ui, &p, Glyph::Plus, false, 24.0)
                .on_hover_text(tr("New pattern"))
                .clicked()
            {
                let cmd = Command::new_pattern(&self.project);
                if let Command::AddPattern { pattern, .. } = &cmd {
                    self.pattern = pattern.id;
                }
                self.edit(cmd);
            }
            self.pattern_menu(ui);
            self.variation_strip(ui);
            widgets::divider(ui, &p, 22.0);
            self.steps_control(ui);
            widgets::divider(ui, &p, 22.0);
            self.swing_knob(ui);
            widgets::divider(ui, &p, 22.0);
            if widgets::glyph_button(ui, &p, Glyph::Graph, self.velocity_graph, 24.0)
                .on_hover_text(tr(
                    "Velocity graph: the level of every step of the selected channel",
                ))
                .clicked()
            {
                self.velocity_graph = !self.velocity_graph;
            }
        });
    }

    /// FL Studio's graph editor: one bar per step of the selected channel; drag over the
    /// bars to set each step's velocity (its level). One undo step per gesture.
    fn velocity_graph(&mut self, ui: &mut Ui, pattern: &nomus_core::Pattern, steps_x: f32) {
        let p = self.palette;
        let Some(channel) = self.selected_channel() else {
            return;
        };
        let name = self
            .project
            .channel(channel)
            .map(|c| c.name.clone())
            .unwrap_or_default();
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr("VELOCITY")).size(10.0).color(p.text_muted));
            ui.label(RichText::new(name).size(11.0).color(p.text_primary));
        });
        // Bars line up with the step cells above (22 points wide, 6 apart).
        let offset = (steps_x - ui.cursor().left()).max(0.0);
        let width = f32::from(pattern.length) * 28.0;
        ui.horizontal(|ui| {
            ui.add_space(offset);
            let (rect, resp) = ui.allocate_exact_size(vec2(width, 64.0), egui::Sense::drag());
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, CornerRadius::same(6), p.bg_deep);
            let mut steps: Vec<nomus_core::Step> = (0..pattern.length)
                .map(|i| pattern.step(channel, i))
                .collect();
            if let Some(q) = resp.interact_pointer_pos() {
                let i = ((q.x - rect.left()) / 28.0).floor();
                if i >= 0.0 && (i as usize) < steps.len() {
                    let v = (1.0 - (q.y - rect.top()) / rect.height()).clamp(0.0, 1.0);
                    let step = &mut steps[i as usize];
                    if step.on {
                        step.velocity = (v * 126.0).round() as u8 + 1;
                        let _ = Command::SetStep {
                            pattern: pattern.id,
                            channel,
                            index: i as u16,
                            step: *step,
                        }
                        .apply(&mut self.project);
                        self.plan_dirty = true;
                    }
                }
            }
            if resp.drag_started() {
                self.patterns.graph_start = pattern.row(channel).map(|r| r.steps.clone());
            }
            if resp.drag_stopped()
                && let Some(before) = self.patterns.graph_start.take()
            {
                let after = self
                    .project
                    .pattern(pattern.id)
                    .and_then(|x| x.row(channel))
                    .map(|r| r.steps.clone());
                if after.as_ref() != Some(&before) {
                    let _ = Command::SetRow {
                        pattern: pattern.id,
                        channel,
                        steps: Some(before),
                    }
                    .apply(&mut self.project);
                    self.edit(Command::SetRow {
                        pattern: pattern.id,
                        channel,
                        steps: after,
                    });
                }
            }
            for (i, step) in steps.iter().enumerate() {
                let x = rect.left() + i as f32 * 28.0;
                // Off steps show as a stub: they have no level to set.
                let h = if step.on {
                    f32::from(step.velocity) / 127.0 * (rect.height() - 6.0)
                } else {
                    3.0
                };
                let bar = egui::Rect::from_min_max(
                    egui::pos2(x + 6.0, rect.bottom() - 3.0 - h),
                    egui::pos2(x + 22.0, rect.bottom() - 3.0),
                );
                let color = if step.on {
                    p.accent_ion
                } else {
                    p.line_subtle.gamma_multiply(0.6)
                };
                painter.rect_filled(bar, CornerRadius::same(2), color);
            }
            resp.on_hover_text(tr(
                "Drag up or down over the bars to change each step's level",
            ));
        });
    }

    #[allow(clippy::too_many_lines)] // one row per channel, then the graph
    fn channel_rack(&mut self, ui: &mut Ui, beat: f64) {
        let p = self.palette;
        self.rack_toolbar(ui);
        ui.add_space(6.0);
        let Some(pattern) = self.project.pattern(self.pattern).cloned() else {
            self.pattern = self.project.patterns[0].id;
            return;
        };
        let playhead = self
            .transport
            .playing
            .then(|| ((beat * 4.0).floor() as u64 % u64::from(pattern.length)) as u16);
        let mut cmds = Vec::new();
        let mut preview = Vec::new();
        let any_solo = self.project.channels.iter().any(|c| c.solo);
        let selected = self.selected_channel();
        let mut auditions = Vec::new();
        let mut open_editor = None;
        let mut open_piano = None;
        let mut automate = None;
        let mut steps_x = 0.0;
        let graph = self.velocity_graph;
        egui::ScrollArea::vertical()
            .id_salt("rack")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (index, ch) in self.project.channels.iter().enumerate() {
                    ui.horizontal(|ui| {
                        let audible = !ch.mute && (!any_solo || ch.solo);
                        if widgets::led(ui, audible, p.accent_pulse, &p, 14.0)
                            .on_hover_text(tr("Mute (click) / solo (Ctrl+click)"))
                            .clicked()
                        {
                            if ui.input(|i| i.modifiers.command) {
                                cmds.push(Command::SetChannelSolo {
                                    channel: ch.id,
                                    solo: !ch.solo,
                                });
                            } else {
                                cmds.push(Command::SetChannelMute {
                                    channel: ch.id,
                                    mute: !ch.mute,
                                });
                            }
                        }
                        let (r, edit) = widgets::knob(ui, &p, ch.volume, 0.0..=1.25, 0.8, 22.0);
                        r.on_hover_text(format!(
                            "Volume {:.0}%  (drag, Shift = fine, double-click = reset)",
                            ch.volume * 100.0
                        ));
                        let id = ch.id;
                        knob_edit(edit, &mut preview, &mut cmds, |v| {
                            Command::SetChannelVolume {
                                channel: id,
                                volume: v,
                            }
                        });
                        let (r, edit) =
                            widgets::knob(ui, &p, (ch.pan + 1.0) * 0.5, 0.0..=1.0, 0.5, 22.0);
                        r.on_hover_text(format!(
                            "Pan {:+.0}  (drag, double-click = centre)",
                            ch.pan * 100.0
                        ));
                        knob_edit(edit, &mut preview, &mut cmds, |v| Command::SetChannelPan {
                            channel: id,
                            pan: v * 2.0 - 1.0,
                        });
                        let r = {
                            let track = self.project.mixer.track(ch.insert);
                            let color = track.filter(|_| ch.insert > 0).and_then(|t| t.color);
                            channel_name_button(ui, &p, &ch.name, selected == Some(ch.id), color)
                        };
                        if r.clicked() {
                            open_editor = Some(ch.id);
                        }
                        r.context_menu(|ui| match channel_menu(ui, &self.project, ch) {
                            Some(MenuAction::Edit(c)) => cmds.push(*c),
                            Some(MenuAction::PianoRoll) => open_piano = Some(ch.id),
                            Some(MenuAction::Automate(t)) => automate = Some(t),
                            None => {}
                        });
                        ui.add_space(6.0);
                        steps_x = ui.cursor().left();
                        let mut edits = RackEdits {
                            cmds: &mut cmds,
                            preview: &mut preview,
                            auditions: &mut auditions,
                        };
                        step_row(ui, &p, &pattern, ch.id, index, playhead, &mut edits);
                    });
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| self.add_channel_menu(ui));
                if graph {
                    self.velocity_graph(ui, &pattern, steps_x);
                }
            });
        if let Some(id) = open_piano {
            self.open_piano_roll(id);
        }
        if let Some(target) = automate {
            self.add_automation_clip(target);
        }
        if let Some(id) = open_editor {
            self.select_channel(id);
        }
        if open_editor.is_some() {
            self.editing = open_editor;
        }
        self.apply_rack_edits(preview, cmds, auditions);
    }

    fn apply_rack_edits(
        &mut self,
        preview: Vec<Command>,
        cmds: Vec<Command>,
        auditions: Vec<(usize, f32)>,
    ) {
        // Live previews change the model directly; only the final value enters history.
        self.plan_dirty |= !preview.is_empty();
        for c in preview {
            let _ = c.apply(&mut self.project);
        }
        if !self.transport.playing {
            for (channel, velocity) in auditions {
                self.sync_engine();
                self.send(EngineCommand::Audition {
                    channel,
                    key: nomus_engine::STEP_KEY,
                    velocity,
                });
            }
        }
        for c in cmds {
            self.edit(c);
        }
    }

    fn about(&mut self, ui: &mut Ui, beat: f64) {
        let p = self.palette;
        let mut open = self.about_open;
        egui::Window::new("About Nomus")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .show(ui.ctx(), |ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(300.0, 64.0), egui::Sense::hover());
                let lit = logo::lit_cells(self.transport.playing, beat, self.reduce_motion);
                logo::paint_lockup(
                    ui.painter(),
                    rect.left_top() + vec2(8.0, 8.0),
                    48.0,
                    &p,
                    lit,
                );
                ui.label(RichText::new("Order from noise.").color(p.text_muted));
                ui.label(
                    RichText::new(concat!("Version ", env!("CARGO_PKG_VERSION")))
                        .font(FontId::monospace(12.0)),
                );
                ui.label("GPL-3.0-or-later. Fonts: Space Grotesk, JetBrains Mono (SIL OFL 1.1).");
                ui.add_space(6.0);
                if ui.button(crate::i18n::tr("Check for updates")).clicked() {
                    self.update_check_requested = true;
                }
            });
        self.about_open = open;
    }
}
