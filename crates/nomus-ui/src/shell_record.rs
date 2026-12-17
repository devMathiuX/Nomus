//! MIDI recording: with record armed and the transport playing in pattern mode, notes
//! played on the MIDI keyboard are written into the current pattern on the selected
//! channel. The take loops with the pattern (overdub) and becomes one undo step when
//! recording ends.

use nomus_core::{ChannelId, Command, Note, PatternId, TICKS_PER_STEP, normalize_notes};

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

#[derive(Debug)]
pub(super) struct RecordState {
    /// Record arm.
    pub armed: bool,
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

    /// Toggles record arm; disarming ends the current take.
    pub(super) fn toggle_record(&mut self) {
        self.record.armed = !self.record.armed;
        if !self.record.armed {
            self.commit_take();
        }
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
    fn notes_crossing_the_loop_end_keep_their_length() {
        let loop_ticks = 16 * TICKS_PER_STEP;
        let n = recorded_note(loop_ticks - 12, 12, loop_ticks, 60, 100);
        assert_eq!((n.start, n.length), (loop_ticks - 12, 24));
        let n = recorded_note(48, 48, loop_ticks, 60, 100);
        assert_eq!(n.length, 1);
    }
}
