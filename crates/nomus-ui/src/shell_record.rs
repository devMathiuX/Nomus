//! Recording. With record armed:
//!
//! - in pattern mode, notes played on the MIDI keyboard are written into the current
//!   pattern on the selected channel. The take loops with the pattern (overdub) and
//!   becomes one undo step when recording ends;
//! - in song mode, the audio input is recorded from the song position marker while the
//!   transport runs (after an optional one-bar count-in), and the take is placed as an
//!   audio clip there, on the chosen track. The app does the device and file work
//!   ([`RecordRequest`]); the shell only decides when and where. The transport starts
//!   once the input is open ([`Shell::audio_take_started`]), so the take lines up.

use crate::i18n::tr;
use std::path::Path;

use nomus_core::{
    ChannelId, Clip, ClipSource, Command, Note, PLAYLIST_TRACKS, PatternId, TICKS_PER_STEP,
    normalize_notes,
};

use super::Shell;

/// A note received from the engine, already reduced to what the recorder needs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct LiveNote {
    pub key: u8,
    /// `0` for a note-off.
    pub velocity: u8,
    pub steps: f64,
    pub playing: bool,
}

/// Notes recorded since the take started, and the notes the row held before it.
#[derive(Debug)]
struct Take {
    pattern: PatternId,
    channel: ChannelId,
    original: Vec<Note>,
    recorded: Vec<Note>,
}

/// What the app should do with the audio input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordRequest {
    /// Open the input and start writing a take.
    Start,
    /// Stop the take; pass it to [`Shell::add_recorded_clip`].
    Stop,
}

/// The recording input picker's state.
#[derive(Debug, Default)]
pub(super) struct InputChoice {
    /// Input devices the app reported.
    names: Vec<String>,
    /// The chosen input (`None` = system default).
    chosen: Option<String>,
    /// The user asked to list the inputs again.
    refresh: bool,
    /// The user picked another input (for the app to remember it).
    changed: bool,
    /// Whether inputs were requested at least once (listing is lazy: it can be slow).
    listed: bool,
}

#[derive(Debug)]
pub(super) struct RecordState {
    /// Record arm.
    pub armed: bool,
    /// Song step where the running audio take started.
    audio_start: Option<u32>,
    /// Track the running take is drawn on and placed on, if free.
    take_track: u16,
    /// The take was requested; the transport starts when the app opens the input.
    waiting: bool,
    /// Seconds of count-in at the start of the input, left out of the take.
    skip_seconds: f64,
    /// Input level of the running take: (steps since its start, peak).
    levels: Vec<(f32, f32)>,
    request: Option<RecordRequest>,
    /// Recording input choice.
    io: InputChoice,
    /// Keys held down: start tick and velocity.
    held: [Option<(u32, u8)>; 128],
    /// Last pattern-local tick seen, used to close notes still held when the take ends.
    last_tick: u32,
    take: Option<Take>,
}

impl Default for RecordState {
    fn default() -> Self {
        Self {
            armed: false,
            audio_start: None,
            take_track: 0,
            waiting: false,
            skip_seconds: 0.0,
            levels: Vec::new(),
            request: None,
            io: InputChoice::default(),
            held: [None; 128],
            last_tick: 0,
            take: None,
        }
    }
}

/// Position in steps since play started, as a tick inside a loop of `loop_ticks`.
fn loop_tick(steps: f64, loop_ticks: u32) -> u32 {
    let ticks = (steps.max(0.0) * f64::from(TICKS_PER_STEP)).round() as u64;
    (ticks % u64::from(loop_ticks.max(1))) as u32
}

/// A note held from `start` to `end` (pattern-local ticks). A note that crosses the loop
/// end keeps playing past it rather than wrapping, so `end < start` adds one loop.
fn recorded_note(start: u32, end: u32, loop_ticks: u32, key: u8, velocity: u8) -> Note {
    let length = if end >= start {
        end - start
    } else {
        end + loop_ticks - start
    };
    Note {
        start,
        length: length.max(1),
        key,
        velocity,
    }
}

impl Shell {
    /// Feeds live MIDI notes from the engine to the recorder.
    pub(super) fn record_midi(&mut self, notes: &[LiveNote]) {
        for n in notes {
            if !self.record.armed || self.song_mode || !n.playing {
                continue;
            }
            let (Some(channel), Some(pattern)) =
                (self.selected_channel(), self.project.pattern(self.pattern))
            else {
                continue;
            };
            let loop_ticks = u32::from(pattern.length.max(1)) * TICKS_PER_STEP;
            let tick = loop_tick(n.steps, loop_ticks);
            self.record.last_tick = tick;
            let key = usize::from(n.key.min(127));
            if n.velocity > 0 {
                self.record.held[key] = Some((tick, n.velocity));
                continue;
            }
            let Some((start, velocity)) = self.record.held[key].take() else {
                continue;
            };
            let note = recorded_note(start, tick, loop_ticks, n.key, velocity);
            self.add_recorded(channel, note);
        }
    }

    fn add_recorded(&mut self, channel: ChannelId, note: Note) {
        let pattern = self.pattern;
        if self
            .record
            .take
            .as_ref()
            .is_some_and(|t| t.pattern != pattern || t.channel != channel)
        {
            self.commit_take();
        }
        let take = self.record.take.get_or_insert_with(|| Take {
            pattern,
            channel,
            original: self
                .project
                .pattern(pattern)
                .map(|p| p.notes(channel).to_vec())
                .unwrap_or_default(),
            recorded: Vec::new(),
        });
        take.recorded.push(note);
        let mut notes = take.original.clone();
        notes.extend_from_slice(&take.recorded);
        normalize_notes(&mut notes);
        let _ = Command::SetNotes {
            pattern,
            channel,
            notes,
        }
        .apply(&mut self.project);
        self.plan_dirty = true;
    }

    /// Ends the current take: notes still held end at the last position seen, and the
    /// whole take becomes one undo step.
    pub(super) fn commit_take(&mut self) {
        let held: Vec<(u8, u32, u8)> = self
            .record
            .held
            .iter_mut()
            .enumerate()
            .filter_map(|(k, h)| h.take().map(|(s, v)| (k as u8, s, v)))
            .collect();
        if !held.is_empty()
            && let (Some(channel), Some(pattern)) =
                (self.selected_channel(), self.project.pattern(self.pattern))
        {
            let loop_ticks = u32::from(pattern.length.max(1)) * TICKS_PER_STEP;
            let end = self.record.last_tick;
            for (key, start, velocity) in held {
                self.add_recorded(
                    channel,
                    recorded_note(start, end, loop_ticks, key, velocity),
                );
            }
        }
        let Some(take) = self.record.take.take() else {
            return;
        };
        let Some(notes) = self
            .project
            .pattern(take.pattern)
            .map(|p| p.notes(take.channel).to_vec())
        else {
            return;
        };
        // Restore the pre-take notes, then apply the take through history.
        let _ = Command::SetNotes {
            pattern: take.pattern,
            channel: take.channel,
            notes: take.original,
        }
        .apply(&mut self.project);
        self.edit(Command::SetNotes {
            pattern: take.pattern,
            channel: take.channel,
            notes,
        });
    }

    /// Toggles record arm; disarming ends the current takes.
    pub(super) fn toggle_record(&mut self) {
        self.record.armed = !self.record.armed;
        if !self.record.armed {
            self.commit_take();
            self.stop_audio_take();
        }
    }

    /// Asks the app to open the audio input for a take at the song position marker. The
    /// transport starts when the input is open ([`Shell::audio_take_started`]).
    pub(super) fn begin_audio_take(&mut self) {
        if self.record.audio_start.is_some() {
            return;
        }
        self.stop_preview();
        self.song_mode = true;
        self.record.armed = true;
        // Takes start on a step (clips sit on the step grid).
        let start = self.playlist.marker.floor() as u32;
        self.playlist.marker = f64::from(start);
        self.playlist.play_from = start;
        let bar = u32::from(self.project.time_signature.numerator.max(1)) * 4;
        self.record.take_track = self.take_track_for(start, start + bar);
        self.record.skip_seconds = if self.playlist.count_in {
            f64::from(bar) * 15.0 / f64::from(self.project.bpm.max(1.0))
        } else {
            0.0
        };
        self.record.levels.clear();
        self.record.audio_start = Some(start);
        self.record.waiting = true;
        self.record.request = Some(RecordRequest::Start);
        self.plan_dirty = true;
    }

    /// The chosen record track if it is free over `start..end`, else the first free
    /// track from it downwards (wrapping), else the chosen one.
    fn take_track_for(&self, start: u32, end: u32) -> u16 {
        let first = self.playlist.record_track.unwrap_or(0);
        let clips = &self.project.playlist.clips;
        let free = |t: u16| {
            !clips
                .iter()
                .any(|c| c.track == t && c.start < end && c.end() > start)
        };
        (first..PLAYLIST_TRACKS)
            .chain(0..first)
            .find(|t| free(*t))
            .unwrap_or(first)
    }

    /// The app opened the audio input: start the transport (with the count-in).
    pub fn audio_take_started(&mut self) {
        if !std::mem::take(&mut self.record.waiting) {
            return;
        }
        let count_in = if self.playlist.count_in {
            u32::from(self.project.time_signature.numerator.max(1)) * 4
        } else {
            0
        };
        let now = self.frame_time;
        self.start_transport(now, count_in);
    }

    /// Seconds at the start of the input to leave out of the take (the count-in).
    pub fn record_skip_seconds(&self) -> f64 {
        self.record.skip_seconds
    }

    /// Reports the input peak (`0.0..=1.0`) of the running take, for its live drawing.
    pub fn set_input_level(&mut self, peak: f32) {
        if self.record.audio_start.is_none() || !self.transport.playing {
            return;
        }
        let steps = self.beat_position(self.frame_time) * 4.0;
        if steps >= 0.0 {
            self.record
                .levels
                .push((steps as f32, peak.clamp(0.0, 1.0)));
        }
    }

    /// Draws the take being recorded as a growing red clip with its input level.
    pub(super) fn paint_live_take(&self, painter: &egui::Painter, o: egui::Vec2, beat: f64) {
        let Some(start) = self.record.audio_start else {
            return;
        };
        if !self.transport.playing {
            return;
        }
        let steps = (beat * 4.0).max(0.0) as f32;
        let step_w = self.playlist_step_w();
        let (x0, y0) = self.playlist_cell(self.record.take_track, start);
        let r = egui::Rect::from_min_max(
            egui::pos2(x0, y0 + 2.0),
            egui::pos2(
                x0 + (steps * step_w).max(2.0),
                y0 + self.playlist_track_h() - 2.0,
            ),
        );
        let red = self.palette.state_clip;
        painter.rect_filled(
            r.translate(o),
            egui::CornerRadius::same(4),
            red.gamma_multiply(0.3),
        );
        painter.rect_stroke(
            r.translate(o),
            egui::CornerRadius::same(4),
            egui::Stroke::new(1.5, red),
            egui::StrokeKind::Inside,
        );
        let mid = r.center().y + 6.0;
        let half = (r.height() - 16.0) / 2.0;
        for (at, peak) in &self.record.levels {
            let x = x0 + at * step_w;
            let h = (peak * half).max(0.5);
            painter.line_segment(
                [egui::pos2(x, mid - h) + o, egui::pos2(x, mid + h) + o],
                egui::Stroke::new(1.5, red),
            );
        }
        painter.text(
            egui::pos2(r.left() + 5.0, r.top() + 2.0) + o,
            egui::Align2::LEFT_TOP,
            "Recording",
            egui::FontId::proportional(11.0),
            self.palette.text_primary,
        );
    }

    /// A small pill in the Playlist toolbar while recording is armed in song mode or a
    /// take runs: where it records, and the input level and time while recording. The
    /// buttons live in the top bar and the input choice in the Mixer.
    pub(super) fn record_status(&mut self, ui: &mut egui::Ui, beat: f64) {
        let p = self.palette;
        let recording = self.is_recording_audio();
        if !(recording || (self.record.armed && self.song_mode)) {
            return;
        }
        egui::Frame::new()
            .fill(p.state_clip.gamma_multiply(0.14))
            .stroke(egui::Stroke::new(1.0, p.state_clip.gamma_multiply(0.5)))
            .corner_radius(egui::CornerRadius::same(12))
            .inner_margin(egui::Margin::symmetric(10, 2))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let (dot, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
                ui.painter().circle_filled(dot.center(), 4.0, p.state_clip);
                let track = self.playlist.record_track.map_or_else(
                    || tr("first free track").to_owned(),
                    |t| format!("{} {}", tr("Track"), t + 1),
                );
                if recording {
                    ui.label(
                        egui::RichText::new(tr("Recording"))
                            .size(11.0)
                            .color(p.text_primary),
                    );
                    if beat >= 0.0 {
                        let secs = beat * 60.0 / f64::from(self.project.bpm.max(1.0));
                        ui.label(
                            egui::RichText::new(format!("{secs:.1} s"))
                                .monospace()
                                .size(11.0)
                                .color(p.state_clip),
                        );
                    } else {
                        ui.label(
                            egui::RichText::new(tr("Count-in"))
                                .size(11.0)
                                .color(p.state_warn),
                        );
                    }
                    let level = self.record.levels.last().map_or(0.0, |l| l.1);
                    super::widgets::peak_meter(ui, &p, [level, level], egui::vec2(60.0, 8.0))
                        .on_hover_text(tr("Input level"));
                } else {
                    let secs = self.steps_to_seconds(self.playlist.marker);
                    ui.label(
                        egui::RichText::new(format!("{} {}", tr("from"), super::format_time(secs)))
                            .monospace()
                            .size(11.0)
                            .color(p.text_primary),
                    );
                }
                ui.label(
                    egui::RichText::new(format!("{} {track}", tr("onto")))
                        .size(11.0)
                        .color(p.text_muted),
                );
            });
    }

    /// Called when the transport stops.
    pub(super) fn transport_stopped(&mut self) {
        self.commit_take();
        self.stop_audio_take();
    }

    /// Stops the transport if a take is being recorded, which ends the take. The app then
    /// gets a [`RecordRequest::Stop`].
    pub fn stop_recording(&mut self) {
        if self.transport.playing && self.is_recording_audio() {
            self.toggle_play(self.frame_time);
        }
        self.stop_audio_take();
    }

    fn stop_audio_take(&mut self) {
        if self.record.audio_start.is_some() {
            self.record.request = Some(RecordRequest::Stop);
            self.plan_dirty = true;
        }
    }

    /// Sets the input devices offered in the Mixer.
    pub fn set_input_devices(&mut self, names: Vec<String>) {
        self.record.io.names = names;
    }

    /// Chooses the recording input (`None` = system default), e.g. a saved choice.
    pub fn set_input_device(&mut self, name: Option<String>) {
        self.record.io.chosen = name;
    }

    /// The chosen recording input (`None` = system default).
    pub fn input_device(&self) -> Option<&str> {
        self.record.io.chosen.as_deref()
    }

    /// Whether the user picked another input since the last call (cleared by the call).
    pub fn take_input_changed(&mut self) -> bool {
        std::mem::take(&mut self.record.io.changed)
    }

    /// Whether the user asked to list the input devices again (cleared by the call).
    pub fn take_input_refresh(&mut self) -> bool {
        std::mem::take(&mut self.record.io.refresh)
    }

    /// The recording input picker shown above the mixer strips.
    pub(super) fn input_picker(&mut self, ui: &mut egui::Ui) {
        let p = self.palette;
        if !self.record.io.listed {
            self.record.io.listed = true;
            self.record.io.refresh = true;
        }
        let before = self.record.io.chosen.clone();
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(tr("RECORD INPUT"))
                    .size(11.0)
                    .color(p.text_muted),
            );
            self.input_combo(ui, 260.0);
            if ui
                .small_button(tr("Refresh"))
                .on_hover_text(tr("List input devices again (after plugging one in)"))
                .clicked()
            {
                self.record.io.refresh = true;
            }
            if let Some(name) = &self.record.io.chosen
                && !self.record.io.names.contains(name)
            {
                ui.label(
                    egui::RichText::new(tr("Not connected: the default input will be used"))
                        .color(p.state_warn)
                        .size(11.0),
                );
            }
        });
        if self.record.io.chosen != before {
            self.record.io.changed = true;
        }
    }

    /// The input device list (microphone or line input).
    fn input_combo(&mut self, ui: &mut egui::Ui, width: f32) {
        if !self.record.io.listed {
            self.record.io.listed = true;
            self.record.io.refresh = true;
        }
        let before = self.record.io.chosen.clone();
        let current = self
            .record
            .io
            .chosen
            .clone()
            .unwrap_or_else(|| tr("System default input").to_owned());
        let id = ui.next_auto_id();
        egui::ComboBox::from_id_salt(("record-input", id))
            .width(width)
            .selected_text(current)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut self.record.io.chosen, None, tr("System default input"));
                for name in &self.record.io.names {
                    ui.selectable_value(&mut self.record.io.chosen, Some(name.clone()), name);
                }
            })
            .response
            .on_hover_text(tr("Microphone or line input used when recording audio"));
        if self.record.io.chosen != before {
            self.record.io.changed = true;
        }
    }

    /// Whether an audio take is running.
    pub fn is_recording_audio(&self) -> bool {
        self.record.audio_start.is_some()
    }

    /// The next audio-input action for the app, if any.
    pub fn take_record_request(&mut self) -> Option<RecordRequest> {
        self.record.request.take()
    }

    /// Places a finished audio take (`seconds` long) as a clip where its recording
    /// started, on the first playlist track that is free there. One undo step.
    pub fn add_recorded_clip(&mut self, path: &Path, seconds: f64) {
        let Some(start) = self.record.audio_start.take() else {
            return;
        };
        let preferred = self.playlist.record_track;
        self.playlist.record_track = Some(self.record.take_track);
        self.place_take(path, seconds, start);
        self.playlist.record_track = preferred;
        self.record.levels.clear();
    }

    /// Song step where the running audio take started.
    pub fn take_start(&self) -> Option<u32> {
        self.record.audio_start
    }

    /// Adds the take at `path` to the Playlist at step `start`, on the record track if it
    /// is free there. One undo step.
    pub(super) fn place_take(&mut self, path: &Path, seconds: f64, start: u32) {
        let steps_per_second = f64::from(self.project.bpm) / 60.0 * 4.0;
        let length = ((seconds * steps_per_second).ceil() as u32).max(1);
        let track = self.take_track_for(start, start + length);
        let mut out = self.project.playlist.clips.clone();
        out.push(Clip {
            track,
            start,
            length,
            source: ClipSource::Audio {
                path: path.to_string_lossy().into_owned(),
            },
            ..Default::default()
        });
        self.edit(Command::SetClips(out));
    }

    /// Forgets a running audio take that could not be recorded.
    pub fn cancel_audio_take(&mut self) {
        self.record.audio_start = None;
        self.record.waiting = false;
        self.record.levels.clear();
        self.plan_dirty = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loop_tick_wraps_at_the_pattern_end() {
        let loop_ticks = 16 * TICKS_PER_STEP;
        assert_eq!(loop_tick(0.0, loop_ticks), 0);
        assert_eq!(loop_tick(1.5, loop_ticks), 36);
        assert_eq!(loop_tick(17.0, loop_ticks), TICKS_PER_STEP);
        assert_eq!(loop_tick(-1.0, loop_ticks), 0);
    }

    fn live(key: u8, velocity: u8, steps: f64) -> LiveNote {
        LiveNote {
            key,
            velocity,
            steps,
            playing: true,
        }
    }

    #[test]
    fn a_take_records_notes_and_undoes_in_one_step() {
        let ctx = egui::Context::default();
        let mut shell = Shell::new(&ctx, nomus_core::Project::with_default_kit(), None);
        let channel = shell.selected_channel().expect("a channel");
        let notes = |s: &Shell| s.project.patterns[0].notes(channel).to_vec();

        // Not armed: ignored.
        shell.record_midi(&[live(60, 100, 0.0), live(60, 0, 1.0)]);
        assert!(notes(&shell).is_empty());

        shell.toggle_record();
        shell.record_midi(&[live(60, 100, 0.0), live(60, 0, 1.0)]);
        shell.record_midi(&[live(64, 90, 18.0), live(67, 80, 19.0)]);
        shell.record_midi(&[live(64, 0, 20.0)]);
        // 67 is still held when recording stops: it ends at the last position seen.
        shell.toggle_record();
        let got: Vec<_> = notes(&shell)
            .iter()
            .map(|n| (n.start, n.length, n.key, n.velocity))
            .collect();
        assert_eq!(
            got,
            vec![(0, 24, 60, 100), (48, 48, 64, 90), (72, 24, 67, 80)]
        );
        shell.history.undo(&mut shell.project);
        assert!(notes(&shell).is_empty(), "one undo removes the whole take");
    }

    #[test]
    fn audio_takes_start_at_the_marker_and_land_on_the_chosen_track() {
        let ctx = egui::Context::default();
        let mut shell = Shell::new(&ctx, nomus_core::Project::with_default_kit(), None);
        // Pattern mode: playing while armed records MIDI, not audio.
        shell.toggle_record();
        shell.toggle_play(0.0);
        assert_eq!(shell.take_record_request(), None);
        shell.toggle_play(0.0);

        shell.song_mode = true;
        let pattern = shell.project.patterns[0].id;
        shell.edit(Command::SetClips(vec![Clip {
            track: 2,
            start: 16,
            length: 16,
            source: ClipSource::Pattern(pattern),
            ..Default::default()
        }]));
        shell.playlist.marker = 16.0;
        shell.playlist.record_track = Some(2);
        shell.toggle_play(0.0);
        assert_eq!(shell.take_record_request(), Some(RecordRequest::Start));
        assert!(shell.is_recording_audio());
        assert!(!shell.transport.playing, "waits for the input to open");
        // 120 BPM: a one-bar count-in is 2 s of input to leave out.
        assert!((shell.record_skip_seconds() - 2.0).abs() < 1e-9);
        shell.audio_take_started();
        assert!(shell.transport.playing);
        assert!(shell.transport.steps_at < 0.0, "count-in first");
        assert_eq!(shell.song_range(), (16, 16 + nomus_engine::MAX_SONG_STEPS));
        shell.toggle_play(1.0);
        assert_eq!(shell.take_record_request(), Some(RecordRequest::Stop));
        // 2 s at 120 BPM = 16 steps; track 2 is taken there, so it lands on track 3.
        shell.add_recorded_clip(Path::new("/tmp/take.wav"), 2.0);
        assert!(!shell.is_recording_audio());
        let clip = shell.project.playlist.clips.last().unwrap().clone();
        assert_eq!((clip.track, clip.start, clip.length), (3, 16, 16));
        assert_eq!(shell.playlist.record_track, Some(2), "the choice stays");
        shell.history.undo(&mut shell.project);
        assert_eq!(shell.project.playlist.clips.len(), 1);
    }

    #[test]
    fn playback_starts_at_the_marker() {
        let ctx = egui::Context::default();
        let mut shell = Shell::new(&ctx, nomus_core::Project::with_default_kit(), None);
        shell.song_mode = true;
        shell.set_marker(32.0);
        shell.toggle_play(0.0);
        let (from, to) = shell.song_range();
        assert_eq!(from, 32);
        assert!(to > from);
        assert_eq!(shell.song_step(0.0), Some(32.0));
        assert_eq!(shell.song_step(1.0), Some(36.0));
    }

    #[test]
    fn notes_crossing_the_loop_end_keep_their_length() {
        let loop_ticks = 16 * TICKS_PER_STEP;
        let n = recorded_note(loop_ticks - 12, 12, loop_ticks, 60, 100);
        assert_eq!((n.start, n.length), (loop_ticks - 12, 24));
        let n = recorded_note(48, 48, loop_ticks, 60, 100);
        assert_eq!(n.length, 1);
    }

    #[test]
    fn the_song_exports_whole_wherever_the_marker_is() {
        let ctx = egui::Context::default();
        let mut shell = Shell::new(&ctx, nomus_core::Project::with_default_kit(), None);
        shell.song_mode = true;
        let source = ClipSource::Pattern(shell.project.patterns[0].id);
        shell.edit(Command::SetClips(vec![Clip::new(0, 0, 160, source)]));
        shell.set_marker(128.0);
        assert_eq!(shell.export_plan().length, 160);
        shell.edit(Command::SetLoopRegion(Some((16, 48))));
        assert_eq!(shell.export_plan().length, 32);
    }

    #[test]
    fn a_tempo_change_keeps_the_whole_take_in_one_undo_step() {
        let ctx = egui::Context::default();
        let mut shell = Shell::new(&ctx, nomus_core::Project::with_default_kit(), None);
        shell.begin_audio_take();
        shell.add_recorded_clip(Path::new("/tmp/take.wav"), 8.0);
        let before = shell.project.playlist.clips.clone();
        shell.set_tempo(150.0);
        let steps = shell.project.playlist.clips[0].length;
        assert!((shell.steps_to_seconds(f64::from(steps)) - 8.0).abs() < 1e-6);
        shell.undo();
        assert_eq!(shell.project.playlist.clips, before);
        assert!((shell.project.bpm - 120.0).abs() < 1e-6);
    }
}
