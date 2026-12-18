//! Recording. With record armed:
//!
//! - in pattern mode, notes played on the MIDI keyboard are written into the current
//!   pattern on the selected channel. The take loops with the pattern (overdub) and
//!   becomes one undo step when recording ends;
//! - in song mode, the audio input is recorded while the transport runs, and the take is
//!   placed as an audio clip where playback started. The app does the device and file
//!   work ([`RecordRequest`]); the shell only decides when and where.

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

    /// Called when the transport starts: begins an audio take in song mode.
    pub(super) fn transport_started(&mut self) {
        if self.record.armed && self.song_mode && self.record.audio_start.is_none() {
            let start = self
                .project
                .playlist
                .loop_region
                .map_or(0, |(from, _)| from);
            self.record.audio_start = Some(start);
            self.record.request = Some(RecordRequest::Start);
        }
    }

    /// Called when the transport stops.
    pub(super) fn transport_stopped(&mut self) {
        self.commit_take();
        self.stop_audio_take();
    }

    fn stop_audio_take(&mut self) {
        if self.record.audio_start.is_some() {
            self.record.request = Some(RecordRequest::Stop);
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
                egui::RichText::new("RECORD INPUT")
                    .size(11.0)
                    .color(p.text_muted),
            );
            let current = self.record.io.chosen.as_deref().unwrap_or("System default");
            egui::ComboBox::from_id_salt("record-input")
                .width(260.0)
                .selected_text(current)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.record.io.chosen, None, "System default");
                    for name in &self.record.io.names {
                        ui.selectable_value(&mut self.record.io.chosen, Some(name.clone()), name);
                    }
                })
                .response
                .on_hover_text("Microphone or line input used when recording audio");
            if ui
                .small_button("Refresh")
                .on_hover_text("List input devices again (after plugging one in)")
                .clicked()
            {
                self.record.io.refresh = true;
            }
            if let Some(name) = &self.record.io.chosen
                && !self.record.io.names.contains(name)
            {
                ui.label(
                    egui::RichText::new("Not connected: the default input will be used")
                        .color(p.state_warn)
                        .size(11.0),
                );
            }
        });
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
        let steps_per_second = f64::from(self.project.bpm) / 60.0 * 4.0;
        let length = ((seconds * steps_per_second).ceil() as u32).max(1);
        let end = start + length;
        let clips = &self.project.playlist.clips;
        let track = (0..PLAYLIST_TRACKS)
            .find(|t| {
                !clips
                    .iter()
                    .any(|c| c.track == *t && c.start < end && c.end() > start)
            })
            .unwrap_or(PLAYLIST_TRACKS - 1);
        let mut out = clips.clone();
        out.push(Clip {
            track,
            start,
            length,
            source: ClipSource::Audio {
                path: path.to_string_lossy().into_owned(),
            },
        });
        self.edit(Command::SetClips(out));
    }

    /// Forgets a running audio take that could not be recorded.
    pub fn cancel_audio_take(&mut self) {
        self.record.audio_start = None;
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
    fn audio_takes_start_in_song_mode_and_land_on_a_free_track() {
        let ctx = egui::Context::default();
        let mut shell = Shell::new(&ctx, nomus_core::Project::with_default_kit(), None);
        // Pattern mode: no audio take.
        shell.toggle_record();
        shell.transport_started();
        assert_eq!(shell.take_record_request(), None);
        shell.transport_stopped();

        shell.song_mode = true;
        let pattern = shell.project.patterns[0].id;
        shell.edit(Command::SetClips(vec![Clip {
            track: 0,
            start: 0,
            length: 16,
            source: ClipSource::Pattern(pattern),
        }]));
        shell.transport_started();
        assert_eq!(shell.take_record_request(), Some(RecordRequest::Start));
        assert!(shell.is_recording_audio());
        shell.transport_stopped();
        assert_eq!(shell.take_record_request(), Some(RecordRequest::Stop));
        // 2 s at 120 BPM = 16 steps; track 0 is taken there, so it lands on track 1.
        shell.add_recorded_clip(Path::new("/tmp/take.wav"), 2.0);
        assert!(!shell.is_recording_audio());
        let clip = shell.project.playlist.clips.last().unwrap().clone();
        assert_eq!((clip.track, clip.start, clip.length), (1, 0, 16));
        shell.history.undo(&mut shell.project);
        assert_eq!(shell.project.playlist.clips.len(), 1);
    }

    #[test]
    fn notes_crossing_the_loop_end_keep_their_length() {
        let loop_ticks = 16 * TICKS_PER_STEP;
        let n = recorded_note(loop_ticks - 12, 12, loop_ticks, 60, 100);
        assert_eq!((n.start, n.length), (loop_ticks - 12, 24));
        let n = recorded_note(48, 48, loop_ticks, 60, 100);
        assert_eq!(n.length, 1);
    }
}
