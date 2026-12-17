//! The main window: top bar, browser, and the tabbed workspace.

use std::time::Duration;

use egui::{
    Align2, CornerRadius, FontId, Key, KeyboardShortcut, Modifiers, RichText, Stroke, Ui, vec2,
};
use nomus_core::{Command, History, PatternId, Project};
use nomus_engine::{EngineCommand, EngineEvent, EngineHandle, RenderPlan};

use crate::logo;
use crate::theme::{self, Palette};
use crate::widgets::{self, Glyph, KnobEdit};

const PLAY: KeyboardShortcut = KeyboardShortcut::new(Modifiers::NONE, Key::Space);
const UNDO: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::Z);
const REDO: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::Z);
const REDO_ALT: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::Y);
const TOGGLE_BROWSER: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::B);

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
        match self {
            Self::ChannelRack => "Channel Rack",
            Self::PianoRoll => "Piano Roll",
            Self::Playlist => "Playlist",
            Self::Mixer => "Mixer",
        }
    }

    fn shortcut(self) -> Key {
        match self {
            Self::ChannelRack => Key::F6,
            Self::PianoRoll => Key::F7,
            Self::Playlist => Key::F5,
            Self::Mixer => Key::F9,
        }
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
    reduce_motion: bool,
    transport: Transport,
    engine: Option<EngineHandle>,
    /// The project changed in a way the current render plan does not reflect.
    plan_dirty: bool,
    sent_revision: u64,
    sent_pattern: Option<PatternId>,
    meter: [f32; 2],
    dsp_load: f32,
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
            tab: Tab::ChannelRack,
            pattern,
            browser_open: true,
            about_open: false,
            reduce_motion: false,
            transport: Transport::default(),
            engine,
            plan_dirty: true,
            sent_revision: 0,
            sent_pattern: None,
            meter: [0.0; 2],
            dsp_load: 0.0,
        }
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
        let plan = RenderPlan::compile(&self.project, self.pattern);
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
        engine.drain_events(|e| match e {
            EngineEvent::Position { playing, steps } => latest = Some((playing, steps)),
            EngineEvent::Meter { left, right } => {
                peak[0] = peak[0].max(left);
                peak[1] = peak[1].max(right);
            }
        });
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
        let playing = !self.transport.playing;
        self.transport = Transport {
            playing,
            started_at: now,
            steps_at: 0.0,
        };
        if playing {
            self.sync_engine();
            self.send(EngineCommand::Play);
        } else {
            self.send(EngineCommand::Stop);
        }
    }

    fn handle_shortcuts(&mut self, ui: &mut Ui, now: f64) {
        let (play, undo, redo, browser, tab) = ui.input_mut(|i| {
            let tab = Tab::ALL
                .into_iter()
                .find(|t| i.consume_key(Modifiers::NONE, t.shortcut()));
            (
                i.consume_shortcut(&PLAY),
                i.consume_shortcut(&UNDO),
                i.consume_shortcut(&REDO) || i.consume_shortcut(&REDO_ALT),
                i.consume_shortcut(&TOGGLE_BROWSER),
                tab,
            )
        });
        if play {
            self.toggle_play(now);
        }
        if redo {
            self.history.redo(&mut self.project);
        } else if undo {
            self.history.undo(&mut self.project);
        }
        self.plan_dirty |= undo || redo;
        if browser {
            self.browser_open = !self.browser_open;
        }
        if let Some(t) = tab {
            self.tab = t;
        }
    }

    /// Draws one frame. Requests repaints only while something moves.
    pub fn ui(&mut self, ui: &mut Ui) {
        let now = ui.input(|i| i.time);
        self.poll_engine(now);
        self.handle_shortcuts(ui, now);
        let beat = self.beat_position(now);

        egui::Panel::top("top_bar")
            .frame(
                egui::Frame::new()
                    .fill(self.palette.bg_base)
                    .inner_margin(vec2(10.0, 6.0)),
            )
            .show(ui, |ui| self.top_bar(ui, now, beat));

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
                egui::Frame::new()
                    .fill(self.palette.bg_surface)
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(12.0)
                    .show(ui, |ui| {
                        ui.set_min_size(ui.available_size());
                        match self.tab {
                            Tab::ChannelRack => self.channel_rack(ui, beat),
                            other => self.placeholder(ui, other),
                        }
                    });
            });

        if self.about_open {
            self.about(ui, beat);
        }

        self.sync_engine();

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

    fn top_bar(&mut self, ui: &mut Ui, now: f64, beat: f64) {
        let p = self.palette;
        ui.horizontal(|ui| {
            let lit = logo::lit_cells(self.transport.playing, beat, self.reduce_motion);
            let r = logo::mark(ui, 26.0, &p, lit).interact(egui::Sense::click());
            if r.on_hover_text("About Nomus").clicked() {
                self.about_open = true;
            }
            ui.add_space(12.0);

            let play = widgets::glyph_button(ui, &p, Glyph::Play, self.transport.playing, 26.0)
                .on_hover_text("Play / pause (Space)");
            if play.clicked() && !self.transport.playing {
                self.toggle_play(now);
            }
            let stop = widgets::glyph_button(ui, &p, Glyph::Stop, false, 26.0)
                .on_hover_text("Stop (Space)");
            if stop.clicked() && self.transport.playing {
                self.toggle_play(now);
            }
            widgets::glyph_button(ui, &p, Glyph::Record, false, 26.0)
                .on_hover_text("Record arm (available with audio recording)");
            ui.add_space(12.0);

            let mut bpm = self.project.bpm;
            let drag = ui
                .add(
                    egui::DragValue::new(&mut bpm)
                        .range(nomus_core::MIN_BPM..=nomus_core::MAX_BPM)
                        .speed(0.25)
                        .fixed_decimals(1)
                        .suffix(" BPM"),
                )
                .on_hover_text("Tempo. Drag or type a value.");
            if drag.changed() {
                self.edit(Command::SetBpm(bpm));
            }

            let steps = (beat * 4.0).floor() as u64;
            let bar = steps / 16 + 1;
            let beat_in_bar = (steps / 4) % 4 + 1;
            let step = steps % 4 + 1;
            ui.label(
                RichText::new(format!("{bar:>3}:{beat_in_bar}:{step}"))
                    .font(FontId::monospace(18.0))
                    .color(p.text_primary),
            )
            .on_hover_text("Bar : beat : step");

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let (dsp, tip) = if self.engine.is_some() {
                    (
                        format!("DSP {:>3.0}%", self.dsp_load * 100.0),
                        "Audio engine load",
                    )
                } else {
                    ("DSP  off".to_owned(), "No audio output device found")
                };
                ui.label(
                    RichText::new(dsp)
                        .font(FontId::monospace(12.0))
                        .color(p.text_muted),
                )
                .on_hover_text(tip);
                ui.add_space(8.0);
                widgets::peak_meter(ui, &p, self.meter, vec2(64.0, 12.0))
                    .on_hover_text("Master peak level");
                ui.add_space(12.0);
                let name = self
                    .project
                    .pattern(self.pattern)
                    .map_or("–", |x| x.name.as_str())
                    .to_owned();
                egui::ComboBox::from_id_salt("pattern_selector")
                    .selected_text(name)
                    .show_ui(ui, |ui| {
                        let mut chosen = self.pattern;
                        for pat in &self.project.patterns {
                            ui.selectable_value(&mut chosen, pat.id, &pat.name);
                        }
                        self.pattern = chosen;
                    })
                    .response
                    .on_hover_text("Current pattern");
                if ui.button("+").on_hover_text("New pattern").clicked() {
                    let cmd = Command::new_pattern(&self.project);
                    if let Command::AddPattern { pattern, .. } = &cmd {
                        self.pattern = pattern.id;
                    }
                    self.edit(cmd);
                }
            });
        });
    }

    fn browser(&mut self, ui: &mut Ui) {
        let p = self.palette;
        ui.label(RichText::new("BROWSER").size(11.0).color(p.text_muted));
        ui.add_space(4.0);
        ui.label(RichText::new("Sample browser arrives with the sampler.").color(p.text_muted));
        ui.add_space(12.0);
        ui.checkbox(&mut self.reduce_motion, "Reduce motion");
        let mut light = !self.palette.dark;
        if ui
            .checkbox(&mut light, "Light theme (Nomus Paper)")
            .changed()
        {
            self.palette = if light {
                Palette::PAPER
            } else {
                Palette::NIGHT
            };
            theme::apply(ui.ctx(), &self.palette);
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
                    .on_hover_text(format!("{} ({:?})", t.label(), t.shortcut()));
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
                if r.clicked() {
                    self.tab = t;
                }
            }
        });
    }

    fn channel_rack(&mut self, ui: &mut Ui, beat: f64) {
        let p = self.palette;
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
        let mut auditions = Vec::new();
        for (index, ch) in self.project.channels.iter().enumerate() {
            ui.horizontal(|ui| {
                let audible = !ch.mute && (!any_solo || ch.solo);
                if widgets::led(ui, audible, p.accent_pulse, &p, 14.0)
                    .on_hover_text("Mute (click) / solo (Ctrl+click)")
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
                let (r, edit) = widgets::knob(ui, &p, (ch.pan + 1.0) * 0.5, 0.0..=1.0, 0.5, 22.0);
                r.on_hover_text(format!(
                    "Pan {:+.0}  (drag, double-click = centre)",
                    ch.pan * 100.0
                ));
                knob_edit(edit, &mut preview, &mut cmds, |v| Command::SetChannelPan {
                    channel: id,
                    pan: v * 2.0 - 1.0,
                });
                let name = egui::Button::new(RichText::new(&ch.name).color(p.text_primary))
                    .min_size(vec2(96.0, 24.0))
                    .fill(p.bg_raised);
                ui.add(name).on_hover_text("Channel");
                ui.add_space(6.0);
                for i in 0..pattern.length {
                    let step = pattern.step(ch.id, i);
                    let alt = (i / 4) % 2 == 0;
                    let r = widgets::step_cell(
                        ui,
                        &p,
                        vec2(22.0, 24.0),
                        step.on,
                        step.velocity,
                        alt,
                        playhead == Some(i),
                    );
                    if r.clicked() {
                        if !step.on {
                            auditions.push((index, f32::from(step.velocity) / 127.0));
                        }
                        cmds.push(Command::SetStep {
                            pattern: pattern.id,
                            channel: ch.id,
                            index: i,
                            step: nomus_core::Step {
                                on: !step.on,
                                ..step
                            },
                        });
                    }
                }
            });
        }
        self.apply_rack_edits(preview, cmds, auditions);
        if self.project.channels.is_empty() {
            ui.label(RichText::new("No channels yet.").color(p.text_muted));
        }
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
                self.send(EngineCommand::Audition { channel, velocity });
            }
        }
        for c in cmds {
            self.edit(c);
        }
    }

    fn placeholder(&self, ui: &mut Ui, tab: Tab) {
        let p = self.palette;
        let rect = ui.max_rect();
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            format!("{} — coming in v0.1", tab.label()),
            FontId::proportional(16.0),
            p.text_muted,
        );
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
            });
        self.about_open = open;
    }
}
