//! Undoable edits.
//!
//! Every mutation of a [`Project`] is expressed as a [`Command`]. Applying a command
//! returns its exact inverse, so `apply(inverse)` restores the previous state
//! bit-for-bit. UI-level gestures such as "toggle step" or "clone pattern" are thin
//! constructors that build ordinary commands.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::model::{
    Channel, ChannelId, Clip, Color, FX_SLOTS, Instrument, MAX_BPM, MAX_STEPS, MIN_BPM,
    MIXER_INSERTS, MixerTrack, Note, NoteRow, PLAYLIST_TRACKS, Pattern, PatternId, PlaylistTrack,
    Project, Step, StepRow, TimeSignature, normalize_clips, normalize_notes, variation_label,
};

/// Reasons a command can be rejected. A rejected command leaves the project untouched.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CoreError {
    /// No channel with this id exists.
    #[error("unknown channel {0:?}")]
    UnknownChannel(ChannelId),
    /// No pattern with this id exists.
    #[error("unknown pattern {0:?}")]
    UnknownPattern(PatternId),
    /// A channel or pattern with this id already exists.
    #[error("id {0} is already in use")]
    DuplicateId(u32),
    /// No mixer track with this number.
    #[error("unknown mixer track {0}")]
    UnknownInsert(u8),
    /// A range's start is not before its end.
    #[error("range start must be before its end")]
    InvalidRange,
    /// A numeric argument was NaN or infinite.
    #[error("value is not a finite number")]
    NotFinite,
    /// A step index or length was out of range.
    #[error("index {0} is out of range")]
    OutOfRange(u32),
    /// The last pattern of a project cannot be removed.
    #[error("a project needs at least one pattern")]
    LastPattern,
}

/// An edit to a [`Project`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Command {
    /// Set the tempo (clamped to [`MIN_BPM`]..=[`MAX_BPM`]).
    SetBpm(f32),
    /// Sets the tempo together with the Playlist clips, which are usually the current ones
    /// passed through [`retime_clips`](crate::retime_clips) so audio is not cut.
    SetTempo {
        /// Beats per minute.
        bpm: f32,
        /// All clips of the Playlist.
        clips: Vec<Clip>,
    },
    /// Set global swing (clamped to `0.0..=1.0`).
    SetSwing(f32),
    /// Set the time signature.
    SetTimeSignature(TimeSignature),
    /// Replace a whole step row of a pattern; `None` removes the row.
    SetRow {
        /// Target pattern.
        pattern: PatternId,
        /// Target channel.
        channel: ChannelId,
        /// New steps (must have exactly the pattern length) or `None`.
        steps: Option<Vec<Step>>,
    },
    /// Set one step. Its inverse is a [`Command::SetRow`].
    SetStep {
        /// Target pattern.
        pattern: PatternId,
        /// Target channel.
        channel: ChannelId,
        /// Step index.
        index: u16,
        /// New step value.
        step: Step,
    },
    /// Change the number of steps of a pattern (rows are truncated or padded).
    SetPatternLength {
        /// Target pattern.
        pattern: PatternId,
        /// New length, `1..=MAX_STEPS`.
        length: u16,
    },
    /// Replace a pattern wholesale, keeping its position.
    ReplacePattern(Pattern),
    /// Rename a pattern.
    RenamePattern {
        /// Target pattern.
        pattern: PatternId,
        /// New name.
        name: String,
    },
    /// Recolour a pattern.
    SetPatternColor {
        /// Target pattern.
        pattern: PatternId,
        /// New colour.
        color: Color,
    },
    /// Insert a pattern at `index` (clamped to the list length).
    AddPattern {
        /// Display position.
        index: usize,
        /// The pattern; its id must be unused.
        pattern: Pattern,
    },
    /// Remove a pattern.
    RemovePattern {
        /// Pattern to remove.
        pattern: PatternId,
        /// When set, also restores the id counter (used by undo of [`Command::AddPattern`]).
        next_id: Option<u32>,
    },
    /// Insert a channel at `index`, together with its pattern rows.
    AddChannel {
        /// Display position.
        index: usize,
        /// The channel; its id must be unused.
        channel: Channel,
        /// Step rows to restore, per pattern.
        rows: Vec<(PatternId, StepRow)>,
        /// Piano-roll notes to restore, per pattern.
        #[serde(default)]
        notes: Vec<(PatternId, Vec<Note>)>,
    },
    /// Replace all piano-roll notes of one channel in one pattern (normalized: sorted,
    /// clamped, duplicates at the same start and key removed).
    SetNotes {
        /// Target pattern.
        pattern: PatternId,
        /// Target channel.
        channel: ChannelId,
        /// The new notes (empty removes the row).
        notes: Vec<Note>,
    },
    /// Route a channel to a mixer track (`0` = master, `1..=MIXER_INSERTS`).
    SetChannelInsert {
        /// Target channel.
        channel: ChannelId,
        /// Mixer track number.
        insert: u8,
    },
    /// Replace a whole mixer track (`0` = master) — volume, pan, mute, solo, effects.
    SetMixerTrack {
        /// Mixer track number.
        index: u8,
        /// New settings (sanitized).
        track: Box<MixerTrack>,
    },
    /// Move an effect within its mixer track's chain. The effects in between shift by one
    /// slot, and automation of plugin parameters follows its plugin.
    MoveEffect {
        /// Mixer track number (`0` = master).
        track: u8,
        /// Slot the effect is in.
        from: u8,
        /// Slot it goes to.
        to: u8,
    },
    /// Set the master limiter ceiling in dBFS (clamped to −24..0).
    SetLimiterCeiling(f32),
    /// Replace all Playlist clips (normalized: sorted, clamped, exact duplicates removed).
    SetClips(Vec<Clip>),
    /// Set or clear the Playlist loop region (`start < end`, in steps).
    SetLoopRegion(Option<(u32, u32)>),
    /// Rename a Playlist track or change its mute and solo switches.
    SetPlaylistTrack {
        /// Track index, `0..PLAYLIST_TRACKS`.
        track: u16,
        /// New settings.
        settings: PlaylistTrack,
    },
    /// Remove a channel and all its step rows and notes.
    RemoveChannel {
        /// Channel to remove.
        channel: ChannelId,
        /// When set, also restores the id counter (used by undo of [`Command::AddChannel`]).
        next_id: Option<u32>,
    },
    /// Replace a channel's instrument (e.g. change synth settings or the sample).
    SetInstrument {
        /// Target channel.
        channel: ChannelId,
        /// New instrument.
        instrument: Instrument,
    },
    /// Rename a channel.
    RenameChannel {
        /// Target channel.
        channel: ChannelId,
        /// New name.
        name: String,
    },
    /// Set channel volume (clamped to `0.0..=1.25`).
    SetChannelVolume {
        /// Target channel.
        channel: ChannelId,
        /// Linear gain.
        volume: f32,
    },
    /// Set channel pan (clamped to `-1.0..=1.0`).
    SetChannelPan {
        /// Target channel.
        channel: ChannelId,
        /// Stereo position.
        pan: f32,
    },
    /// Mute or unmute a channel.
    SetChannelMute {
        /// Target channel.
        channel: ChannelId,
        /// Muted?
        mute: bool,
    },
    /// Solo or unsolo a channel.
    SetChannelSolo {
        /// Target channel.
        channel: ChannelId,
        /// Soloed?
        solo: bool,
    },
}

fn finite(v: f32) -> Result<f32, CoreError> {
    if v.is_finite() {
        Ok(v)
    } else {
        Err(CoreError::NotFinite)
    }
}

fn pattern_mut(p: &mut Project, id: PatternId) -> Result<&mut Pattern, CoreError> {
    p.patterns
        .iter_mut()
        .find(|x| x.id == id)
        .ok_or(CoreError::UnknownPattern(id))
}

fn channel_mut(p: &mut Project, id: ChannelId) -> Result<&mut Channel, CoreError> {
    p.channels
        .iter_mut()
        .find(|x| x.id == id)
        .ok_or(CoreError::UnknownChannel(id))
}

fn id_in_use(p: &Project, id: u32) -> bool {
    p.channels.iter().any(|c| c.id.0 == id) || p.patterns.iter().any(|x| x.id.0 == id)
}

/// Inserts or replaces a row, keeping rows sorted by channel id (canonical order).
fn put_row(
    pattern: &mut Pattern,
    channel: ChannelId,
    steps: Option<Vec<Step>>,
) -> Option<Vec<Step>> {
    match pattern.rows.binary_search_by_key(&channel, |r| r.channel) {
        Ok(i) => match steps {
            Some(s) => Some(std::mem::replace(&mut pattern.rows[i].steps, s)),
            None => Some(pattern.rows.remove(i).steps),
        },
        Err(i) => {
            if let Some(s) = steps {
                pattern.rows.insert(i, StepRow { channel, steps: s });
            }
            None
        }
    }
}

/// Replaces a channel's note row (empty removes it), keeping rows sorted by channel id.
/// Returns the previous notes.
fn put_notes(pattern: &mut Pattern, channel: ChannelId, notes: Vec<Note>) -> Vec<Note> {
    match pattern.notes.binary_search_by_key(&channel, |r| r.channel) {
        Ok(i) if notes.is_empty() => pattern.notes.remove(i).notes,
        Ok(i) => std::mem::replace(&mut pattern.notes[i].notes, notes),
        Err(_) if notes.is_empty() => Vec::new(),
        Err(i) => {
            pattern.notes.insert(i, NoteRow { channel, notes });
            Vec::new()
        }
    }
}

impl Command {
    /// Builds a command that flips one step on or off.
    pub fn toggle_step(
        project: &Project,
        pattern: PatternId,
        channel: ChannelId,
        index: u16,
    ) -> Result<Self, CoreError> {
        let pat = project
            .pattern(pattern)
            .ok_or(CoreError::UnknownPattern(pattern))?;
        let mut step = pat.step(channel, index);
        step.on = !step.on;
        Ok(Self::SetStep {
            pattern,
            channel,
            index,
            step,
        })
    }

    /// Builds a command that inserts a copy of `source` right after it.
    pub fn clone_pattern(project: &Project, source: PatternId) -> Result<Self, CoreError> {
        let index = project
            .patterns
            .iter()
            .position(|p| p.id == source)
            .ok_or(CoreError::UnknownPattern(source))?;
        let mut pattern = project.patterns[index].clone();
        pattern.id = PatternId(project.next_id);
        pattern.name = format!("{} (copy)", pattern.name);
        Ok(Self::AddPattern {
            index: index + 1,
            pattern,
        })
    }

    /// Builds a command that adds a variation of `source`: a copy that joins its variation
    /// family, inserted after the family's last member and named after the family with
    /// its letter (`Verse · B`).
    pub fn new_variation(project: &Project, source: PatternId) -> Result<Self, CoreError> {
        let family = project.variations(source);
        let pat = project
            .pattern(source)
            .ok_or(CoreError::UnknownPattern(source))?;
        let last = *family.last().unwrap_or(&source);
        let index = project
            .patterns
            .iter()
            .position(|p| p.id == last)
            .map_or(project.patterns.len(), |i| i + 1);
        let base = project.pattern(family[0]).map_or(pat.name.as_str(), |p| {
            p.name
                .rsplit_once(" · ")
                .filter(|(_, tag)| tag.chars().all(|c| c.is_ascii_alphanumeric()))
                .map_or(p.name.as_str(), |(b, _)| b)
        });
        let mut pattern = pat.clone();
        pattern.id = PatternId(project.next_id);
        pattern.name = format!("{base} · {}", variation_label(family.len()));
        pattern.variation_of = Some(pat.family());
        Ok(Self::AddPattern { index, pattern })
    }

    /// Builds a command that appends a new empty pattern.
    pub fn new_pattern(project: &Project) -> Self {
        let id = PatternId(project.next_id);
        let name = format!("Pattern {}", project.patterns.len() + 1);
        Self::AddPattern {
            index: project.patterns.len(),
            pattern: Pattern::new(id, name),
        }
    }

    /// Applies the command to `project` and returns the command that undoes it.
    ///
    /// On error the project is unchanged.
    #[allow(clippy::too_many_lines)]
    pub fn apply(self, project: &mut Project) -> Result<Self, CoreError> {
        Ok(match self {
            Self::SetBpm(bpm) => {
                let bpm = finite(bpm)?.clamp(MIN_BPM, MAX_BPM);
                Self::SetBpm(std::mem::replace(&mut project.bpm, bpm))
            }
            Self::SetTempo { bpm, mut clips } => {
                let bpm = finite(bpm)?.clamp(MIN_BPM, MAX_BPM);
                normalize_clips(&mut clips);
                Self::SetTempo {
                    bpm: std::mem::replace(&mut project.bpm, bpm),
                    clips: std::mem::replace(&mut project.playlist.clips, clips),
                }
            }
            Self::SetSwing(s) => {
                let s = finite(s)?.clamp(0.0, 1.0);
                Self::SetSwing(std::mem::replace(&mut project.swing, s))
            }
            Self::SetTimeSignature(ts) => {
                if ts.numerator == 0 || !ts.denominator.is_power_of_two() || ts.denominator > 32 {
                    return Err(CoreError::OutOfRange(u32::from(ts.denominator)));
                }
                Self::SetTimeSignature(std::mem::replace(&mut project.time_signature, ts))
            }
            Self::SetRow {
                pattern,
                channel,
                steps,
            } => {
                if project.channel(channel).is_none() {
                    return Err(CoreError::UnknownChannel(channel));
                }
                let pat = pattern_mut(project, pattern)?;
                if let Some(s) = &steps
                    && s.len() != pat.length as usize
                {
                    return Err(CoreError::OutOfRange(s.len() as u32));
                }
                let old = put_row(pat, channel, steps);
                Self::SetRow {
                    pattern,
                    channel,
                    steps: old,
                }
            }
            Self::SetStep {
                pattern,
                channel,
                index,
                mut step,
            } => {
                if project.channel(channel).is_none() {
                    return Err(CoreError::UnknownChannel(channel));
                }
                let pat = pattern_mut(project, pattern)?;
                if index >= pat.length {
                    return Err(CoreError::OutOfRange(u32::from(index)));
                }
                step.velocity = step.velocity.clamp(1, 127);
                let mut row = pat.row(channel).map_or_else(
                    || vec![Step::default(); pat.length as usize],
                    |r| r.steps.clone(),
                );
                row[index as usize] = step;
                let old = put_row(pat, channel, Some(row));
                Self::SetRow {
                    pattern,
                    channel,
                    steps: old,
                }
            }
            Self::SetPatternLength { pattern, length } => {
                if length == 0 || length > MAX_STEPS {
                    return Err(CoreError::OutOfRange(u32::from(length)));
                }
                let pat = pattern_mut(project, pattern)?;
                let old = pat.clone();
                pat.length = length;
                for row in &mut pat.rows {
                    row.steps.resize(length as usize, Step::default());
                }
                Self::ReplacePattern(old)
            }
            Self::ReplacePattern(new) => {
                let pat = pattern_mut(project, new.id)?;
                Self::ReplacePattern(std::mem::replace(pat, new))
            }
            Self::RenamePattern { pattern, name } => {
                let pat = pattern_mut(project, pattern)?;
                Self::RenamePattern {
                    pattern,
                    name: std::mem::replace(&mut pat.name, name),
                }
            }
            Self::SetPatternColor { pattern, color } => {
                let pat = pattern_mut(project, pattern)?;
                Self::SetPatternColor {
                    pattern,
                    color: std::mem::replace(&mut pat.color, color),
                }
            }
            Self::AddPattern { index, pattern } => {
                if id_in_use(project, pattern.id.0) {
                    return Err(CoreError::DuplicateId(pattern.id.0));
                }
                for row in &pattern.rows {
                    if project.channel(row.channel).is_none() {
                        return Err(CoreError::UnknownChannel(row.channel));
                    }
                }
                let old_next = project.next_id;
                project.next_id = project.next_id.max(pattern.id.0 + 1);
                let id = pattern.id;
                let index = index.min(project.patterns.len());
                project.patterns.insert(index, pattern);
                Self::RemovePattern {
                    pattern: id,
                    next_id: Some(old_next),
                }
            }
            Self::RemovePattern { pattern, next_id } => {
                let index = project
                    .patterns
                    .iter()
                    .position(|p| p.id == pattern)
                    .ok_or(CoreError::UnknownPattern(pattern))?;
                if project.patterns.len() == 1 {
                    return Err(CoreError::LastPattern);
                }
                let removed = project.patterns.remove(index);
                if let Some(n) = next_id {
                    project.next_id = n;
                }
                Self::AddPattern {
                    index,
                    pattern: removed,
                }
            }
            Self::AddChannel {
                index,
                channel,
                rows,
                notes,
            } => {
                if id_in_use(project, channel.id.0) {
                    return Err(CoreError::DuplicateId(channel.id.0));
                }
                for pid in rows.iter().map(|r| r.0).chain(notes.iter().map(|n| n.0)) {
                    if project.pattern(pid).is_none() {
                        return Err(CoreError::UnknownPattern(pid));
                    }
                }
                let old_next = project.next_id;
                project.next_id = project.next_id.max(channel.id.0 + 1);
                let id = channel.id;
                let index = index.min(project.channels.len());
                project.channels.insert(index, channel);
                for (pid, mut row) in rows {
                    row.channel = id;
                    let pat = pattern_mut(project, pid)?;
                    row.steps.resize(pat.length as usize, Step::default());
                    put_row(pat, id, Some(row.steps));
                }
                for (pid, mut list) in notes {
                    normalize_notes(&mut list);
                    put_notes(pattern_mut(project, pid)?, id, list);
                }
                Self::RemoveChannel {
                    channel: id,
                    next_id: Some(old_next),
                }
            }
            Self::RemoveChannel { channel, next_id } => {
                let index = project
                    .channels
                    .iter()
                    .position(|c| c.id == channel)
                    .ok_or(CoreError::UnknownChannel(channel))?;
                let removed = project.channels.remove(index);
                let mut rows = Vec::new();
                let mut notes = Vec::new();
                for pat in &mut project.patterns {
                    if let Some(steps) = put_row(pat, channel, None) {
                        rows.push((pat.id, StepRow { channel, steps }));
                    }
                    let old = put_notes(pat, channel, Vec::new());
                    if !old.is_empty() {
                        notes.push((pat.id, old));
                    }
                }
                if let Some(n) = next_id {
                    project.next_id = n;
                }
                Self::AddChannel {
                    index,
                    channel: removed,
                    rows,
                    notes,
                }
            }
            Self::SetChannelInsert { channel, insert } => {
                if insert > MIXER_INSERTS {
                    return Err(CoreError::UnknownInsert(insert));
                }
                let ch = channel_mut(project, channel)?;
                Self::SetChannelInsert {
                    channel,
                    insert: std::mem::replace(&mut ch.insert, insert),
                }
            }
            Self::SetMixerTrack { index, track } => {
                let slot = project
                    .mixer
                    .track_mut(index)
                    .ok_or(CoreError::UnknownInsert(index))?;
                Self::SetMixerTrack {
                    index,
                    track: Box::new(std::mem::replace(slot, track.sanitized())),
                }
            }
            Self::MoveEffect { track, from, to } => {
                let worst = from.max(to);
                if usize::from(worst) >= FX_SLOTS {
                    return Err(CoreError::OutOfRange(u32::from(worst)));
                }
                project
                    .mixer
                    .track_mut(track)
                    .ok_or(CoreError::UnknownInsert(track))?
                    .move_effect(usize::from(from), usize::from(to));
                for clip in &mut project.playlist.clips {
                    clip.remap_slot(track, |s| {
                        if s == from {
                            to
                        } else if from < s && s <= to {
                            s - 1
                        } else if to <= s && s < from {
                            s + 1
                        } else {
                            s
                        }
                    });
                }
                Self::MoveEffect {
                    track,
                    from: to,
                    to: from,
                }
            }
            Self::SetLimiterCeiling(db) => {
                let db = finite(db)?.clamp(-24.0, 0.0);
                Self::SetLimiterCeiling(std::mem::replace(
                    &mut project.mixer.limiter_ceiling_db,
                    db,
                ))
            }
            Self::SetClips(mut clips) => {
                normalize_clips(&mut clips);
                Self::SetClips(std::mem::replace(&mut project.playlist.clips, clips))
            }
            Self::SetLoopRegion(region) => {
                if let Some((a, b)) = region
                    && a >= b
                {
                    return Err(CoreError::InvalidRange);
                }
                Self::SetLoopRegion(std::mem::replace(&mut project.playlist.loop_region, region))
            }
            Self::SetPlaylistTrack { track, settings } => {
                if track >= PLAYLIST_TRACKS {
                    return Err(CoreError::OutOfRange(u32::from(track)));
                }
                if settings.insert > MIXER_INSERTS {
                    return Err(CoreError::UnknownInsert(settings.insert));
                }
                let tracks = &mut project.playlist.tracks;
                if tracks.len() <= usize::from(track) {
                    tracks.resize(usize::from(track) + 1, PlaylistTrack::default());
                }
                let old = std::mem::replace(&mut tracks[usize::from(track)], settings);
                // Keep the list as short as it needs to be.
                while tracks
                    .last()
                    .is_some_and(|t| *t == PlaylistTrack::default())
                {
                    tracks.pop();
                }
                Self::SetPlaylistTrack {
                    track,
                    settings: old,
                }
            }
            Self::SetNotes {
                pattern,
                channel,
                mut notes,
            } => {
                if project.channel(channel).is_none() {
                    return Err(CoreError::UnknownChannel(channel));
                }
                normalize_notes(&mut notes);
                let old = put_notes(pattern_mut(project, pattern)?, channel, notes);
                Self::SetNotes {
                    pattern,
                    channel,
                    notes: old,
                }
            }
            Self::SetInstrument {
                channel,
                instrument,
            } => {
                let instrument = match instrument {
                    Instrument::Synth(p) => Instrument::Synth(p.sanitized()),
                    other => other,
                };
                let ch = channel_mut(project, channel)?;
                Self::SetInstrument {
                    channel,
                    instrument: std::mem::replace(&mut ch.instrument, instrument),
                }
            }
            Self::RenameChannel { channel, name } => {
                let ch = channel_mut(project, channel)?;
                Self::RenameChannel {
                    channel,
                    name: std::mem::replace(&mut ch.name, name),
                }
            }
            Self::SetChannelVolume { channel, volume } => {
                let v = finite(volume)?.clamp(0.0, 1.25);
                let ch = channel_mut(project, channel)?;
                Self::SetChannelVolume {
                    channel,
                    volume: std::mem::replace(&mut ch.volume, v),
                }
            }
            Self::SetChannelPan { channel, pan } => {
                let v = finite(pan)?.clamp(-1.0, 1.0);
                let ch = channel_mut(project, channel)?;
                Self::SetChannelPan {
                    channel,
                    pan: std::mem::replace(&mut ch.pan, v),
                }
            }
            Self::SetChannelMute { channel, mute } => {
                let ch = channel_mut(project, channel)?;
                Self::SetChannelMute {
                    channel,
                    mute: std::mem::replace(&mut ch.mute, mute),
                }
            }
            Self::SetChannelSolo { channel, solo } => {
                let ch = channel_mut(project, channel)?;
                Self::SetChannelSolo {
                    channel,
                    solo: std::mem::replace(&mut ch.solo, solo),
                }
            }
        })
    }
}
