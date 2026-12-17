//! Plain data types describing a project.

use serde::{Deserialize, Serialize};

/// Lowest tempo Nomus accepts, in beats per minute.
pub const MIN_BPM: f32 = 20.0;
/// Highest tempo Nomus accepts, in beats per minute.
pub const MAX_BPM: f32 = 999.0;
/// Number of steps in a freshly created pattern.
pub const DEFAULT_STEPS: u16 = 16;
/// Upper bound on the number of steps in a pattern.
pub const MAX_STEPS: u16 = 256;

/// Stable identifier of a [`Channel`] within a project.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ChannelId(pub u32);

/// Stable identifier of a [`Pattern`] within a project.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct PatternId(pub u32);

/// An sRGB colour used to tag patterns and channels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Color(pub u8, pub u8, pub u8);

impl Color {
    /// The Nomus primary accent, `accent.pulse` (`#3DFFB5`).
    pub const PULSE: Self = Self(0x3D, 0xFF, 0xB5);
    /// The Nomus secondary accent, `accent.ion` (`#8B6CFF`).
    pub const ION: Self = Self(0x8B, 0x6C, 0xFF);
}

/// Musical time signature.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimeSignature {
    /// Beats per bar.
    pub numerator: u8,
    /// Note value that gets one beat (4 = quarter note).
    pub denominator: u8,
}

impl Default for TimeSignature {
    fn default() -> Self {
        Self {
            numerator: 4,
            denominator: 4,
        }
    }
}

/// Which built-in drum sound a drum-synth channel plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DrumVoice {
    /// Pitched sine kick with a click transient.
    Kick,
    /// Tone plus noise snare.
    Snare,
    /// Short filtered-noise closed hat.
    Hat,
}

/// Oscillator waveform of the built-in synth.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Waveform {
    /// Band-limited sawtooth.
    Saw,
    /// Band-limited square.
    Square,
    /// Triangle.
    Triangle,
    /// Sine.
    Sine,
}

/// One oscillator of the built-in synth.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Oscillator {
    /// Waveform.
    pub wave: Waveform,
    /// Octave offset, `-3..=3`.
    pub octave: i8,
    /// Fine tune in cents, `-100.0..=100.0`.
    pub detune: f32,
    /// Level, `0.0..=1.0`.
    pub level: f32,
}

impl Default for Oscillator {
    fn default() -> Self {
        Self {
            wave: Waveform::Saw,
            octave: 0,
            detune: 0.0,
            level: 0.8,
        }
    }
}

/// Settings of the built-in two-oscillator subtractive synth.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SynthParams {
    /// Oscillator 1.
    pub osc1: Oscillator,
    /// Oscillator 2.
    pub osc2: Oscillator,
    /// Low-pass cutoff in Hz, `20.0..=20000.0`.
    pub cutoff: f32,
    /// Filter resonance, `0.0..=1.0`.
    pub resonance: f32,
    /// Attack in seconds.
    pub attack: f32,
    /// Decay in seconds.
    pub decay: f32,
    /// Sustain level, `0.0..=1.0`.
    pub sustain: f32,
    /// Release in seconds.
    pub release: f32,
}

impl Default for SynthParams {
    fn default() -> Self {
        Self {
            osc1: Oscillator::default(),
            osc2: Oscillator {
                wave: Waveform::Square,
                octave: -1,
                detune: 7.0,
                level: 0.5,
            },
            cutoff: 2_400.0,
            resonance: 0.2,
            attack: 0.005,
            decay: 0.25,
            sustain: 0.6,
            release: 0.25,
        }
    }
}

impl SynthParams {
    /// Returns a copy with every value clamped into its valid range (NaN → default).
    #[must_use]
    pub fn sanitized(self) -> Self {
        let d = Self::default();
        let f =
            |v: f32, lo: f32, hi: f32, def: f32| if v.is_finite() { v.clamp(lo, hi) } else { def };
        let osc = |o: Oscillator, def: Oscillator| Oscillator {
            wave: o.wave,
            octave: o.octave.clamp(-3, 3),
            detune: f(o.detune, -100.0, 100.0, def.detune),
            level: f(o.level, 0.0, 1.0, def.level),
        };
        Self {
            osc1: osc(self.osc1, d.osc1),
            osc2: osc(self.osc2, d.osc2),
            cutoff: f(self.cutoff, 20.0, 20_000.0, d.cutoff),
            resonance: f(self.resonance, 0.0, 1.0, d.resonance),
            attack: f(self.attack, 0.0, 10.0, d.attack),
            decay: f(self.decay, 0.0, 10.0, d.decay),
            sustain: f(self.sustain, 0.0, 1.0, d.sustain),
            release: f(self.release, 0.0, 10.0, d.release),
        }
    }
}

/// The sound source of a channel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Instrument {
    /// Built-in drum synthesizer.
    Drum(DrumVoice),
    /// Built-in two-oscillator subtractive synthesizer.
    Synth(SynthParams),
    /// Built-in sampler playing the audio file at `path` (relative to the project when possible).
    Sampler {
        /// Path of the sample file.
        path: String,
    },
}

/// A row in the Channel Rack: one instrument with its own volume and pan.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Channel {
    /// Stable id.
    pub id: ChannelId,
    /// Display name.
    pub name: String,
    /// Sound source.
    pub instrument: Instrument,
    /// Linear gain, `0.0..=1.25`.
    pub volume: f32,
    /// Stereo position, `-1.0` (left) ..= `1.0` (right).
    pub pan: f32,
    /// Muted channels produce no sound.
    pub mute: bool,
    /// When any channel is soloed, only soloed channels are heard.
    pub solo: bool,
}

impl Channel {
    /// Creates a channel with unity gain, centred pan and no mute/solo.
    pub fn new(id: ChannelId, name: impl Into<String>, instrument: Instrument) -> Self {
        Self {
            id,
            name: name.into(),
            instrument,
            volume: 0.8,
            pan: 0.0,
            mute: false,
            solo: false,
        }
    }
}

/// One cell of the step sequencer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    /// Whether the step triggers a note.
    pub on: bool,
    /// MIDI-style velocity, `1..=127`.
    pub velocity: u8,
}

impl Default for Step {
    fn default() -> Self {
        Self {
            on: false,
            velocity: 100,
        }
    }
}

/// The steps a pattern holds for one channel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StepRow {
    /// Channel the row triggers.
    pub channel: ChannelId,
    /// Exactly `Pattern::length` steps.
    pub steps: Vec<Step>,
}

/// Piano-roll time resolution: ticks per sixteenth-note step (96 PPQ).
pub const TICKS_PER_STEP: u32 = 24;

/// Highest MIDI key a note may use.
pub const MAX_KEY: u8 = 127;

/// One piano-roll note.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Note {
    /// Start, in ticks from the pattern start ([`TICKS_PER_STEP`] per step).
    pub start: u32,
    /// Length in ticks (at least 1).
    pub length: u32,
    /// MIDI key (60 = C4).
    pub key: u8,
    /// Velocity `1..=127`.
    pub velocity: u8,
}

/// The piano-roll notes a pattern holds for one channel, sorted by `(start, key)`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NoteRow {
    /// Channel the notes play on.
    pub channel: ChannelId,
    /// Notes in canonical order.
    pub notes: Vec<Note>,
}

/// Sorts notes canonically and clamps their fields to valid ranges.
pub fn normalize_notes(notes: &mut Vec<Note>) {
    for n in notes.iter_mut() {
        n.length = n.length.max(1);
        n.key = n.key.min(MAX_KEY);
        n.velocity = n.velocity.clamp(1, 127);
    }
    notes.sort_unstable_by_key(|n| (n.start, n.key, n.length, n.velocity));
    notes.dedup_by_key(|n| (n.start, n.key));
}

/// Number of Playlist tracks.
pub const PLAYLIST_TRACKS: u16 = 16;

/// What a Playlist clip plays.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ClipSource {
    /// A pattern, looped to fill the clip.
    Pattern(PatternId),
    /// An audio file, played once from the clip start.
    Audio {
        /// Path of the audio file (relative to the project when possible).
        path: String,
    },
}

/// A clip on the Playlist.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Clip {
    /// Track index, `0..PLAYLIST_TRACKS`.
    pub track: u16,
    /// Start, in steps from the song start.
    pub start: u32,
    /// Length in steps (at least 1).
    pub length: u32,
    /// What the clip plays.
    pub source: ClipSource,
}

impl Clip {
    /// First step after the clip.
    pub fn end(&self) -> u32 {
        self.start.saturating_add(self.length)
    }
}

/// The song arrangement.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Playlist {
    /// Clips, sorted by `(track, start)`.
    pub clips: Vec<Clip>,
    /// Loop region `(start, end)` in steps, `start < end`; `None` plays the whole song.
    pub loop_region: Option<(u32, u32)>,
}

/// Sorts clips canonically and clamps their fields to valid ranges.
pub fn normalize_clips(clips: &mut Vec<Clip>) {
    for c in clips.iter_mut() {
        c.length = c.length.max(1);
        c.track = c.track.min(PLAYLIST_TRACKS - 1);
    }
    clips.sort_by_key(|a| (a.track, a.start, a.length));
    clips.dedup();
}

/// A pattern: a reusable block of steps for any number of channels.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pattern {
    /// Stable id.
    pub id: PatternId,
    /// Display name.
    pub name: String,
    /// Tag colour.
    pub color: Color,
    /// Number of sixteenth-note steps.
    pub length: u16,
    /// Rows, at most one per channel. Missing rows mean "all steps off".
    pub rows: Vec<StepRow>,
    /// Piano-roll notes, at most one row per channel, sorted by channel id.
    #[serde(default)]
    pub notes: Vec<NoteRow>,
}

impl Pattern {
    /// Creates an empty pattern of [`DEFAULT_STEPS`] steps.
    pub fn new(id: PatternId, name: impl Into<String>) -> Self {
        Self {
            id,
            name: name.into(),
            color: Color::PULSE,
            length: DEFAULT_STEPS,
            rows: Vec::new(),
            notes: Vec::new(),
        }
    }

    /// Returns the row for `channel`, if the pattern has one.
    pub fn row(&self, channel: ChannelId) -> Option<&StepRow> {
        self.rows.iter().find(|r| r.channel == channel)
    }

    /// Returns the piano-roll notes of `channel` (empty if none).
    pub fn notes(&self, channel: ChannelId) -> &[Note] {
        self.notes
            .iter()
            .find(|r| r.channel == channel)
            .map_or(&[], |r| r.notes.as_slice())
    }

    /// Returns the step at `index` for `channel` (an "off" step if no row exists).
    pub fn step(&self, channel: ChannelId, index: u16) -> Step {
        self.row(channel)
            .and_then(|r| r.steps.get(index as usize).copied())
            .unwrap_or_default()
    }
}

/// A complete Nomus project.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Project {
    /// Project title.
    pub name: String,
    /// Tempo in beats per minute.
    pub bpm: f32,
    /// Time signature.
    pub time_signature: TimeSignature,
    /// Global swing amount, `0.0..=1.0` (0 = straight).
    pub swing: f32,
    /// Channel Rack, in display order.
    pub channels: Vec<Channel>,
    /// Patterns, in display order.
    pub patterns: Vec<Pattern>,
    /// Song arrangement.
    #[serde(default)]
    pub playlist: Playlist,
    /// Next id handed out for a new channel or pattern.
    pub next_id: u32,
}

impl Default for Project {
    fn default() -> Self {
        Self::new()
    }
}

impl Project {
    /// An empty project at 120 BPM with one empty pattern.
    pub fn new() -> Self {
        Self {
            name: "Untitled".to_owned(),
            bpm: 120.0,
            time_signature: TimeSignature::default(),
            swing: 0.0,
            channels: Vec::new(),
            patterns: vec![Pattern::new(PatternId(0), "Pattern 1")],
            playlist: Playlist::default(),
            next_id: 1,
        }
    }

    /// A project with the default drum kit (kick, snare, hat) and one pattern.
    pub fn with_default_kit() -> Self {
        let mut p = Self::new();
        for (name, voice) in [
            ("Kick", DrumVoice::Kick),
            ("Snare", DrumVoice::Snare),
            ("Hat", DrumVoice::Hat),
        ] {
            let id = p.alloc_channel_id();
            p.channels
                .push(Channel::new(id, name, Instrument::Drum(voice)));
        }
        p
    }

    /// Song length in steps: the end of the last clip whose source exists, rounded up to
    /// a whole bar (at least one bar).
    pub fn song_length(&self) -> u32 {
        let bar = u32::from(self.time_signature.numerator.max(1)) * 4;
        let end = self
            .playlist
            .clips
            .iter()
            .filter(|c| match &c.source {
                ClipSource::Pattern(id) => self.pattern(*id).is_some(),
                ClipSource::Audio { .. } => true,
            })
            .map(Clip::end)
            .max()
            .unwrap_or(0);
        end.div_ceil(bar).max(1) * bar
    }

    /// Reserves a fresh channel id.
    pub fn alloc_channel_id(&mut self) -> ChannelId {
        let id = ChannelId(self.next_id);
        self.next_id += 1;
        id
    }

    /// Reserves a fresh pattern id.
    pub fn alloc_pattern_id(&mut self) -> PatternId {
        let id = PatternId(self.next_id);
        self.next_id += 1;
        id
    }

    /// Looks up a channel by id.
    pub fn channel(&self, id: ChannelId) -> Option<&Channel> {
        self.channels.iter().find(|c| c.id == id)
    }

    /// Looks up a pattern by id.
    pub fn pattern(&self, id: PatternId) -> Option<&Pattern> {
        self.patterns.iter().find(|p| p.id == id)
    }

    /// Whether `channel` should currently be audible, given mute and solo states.
    pub fn is_audible(&self, channel: &Channel) -> bool {
        if channel.mute {
            return false;
        }
        let any_solo = self.channels.iter().any(|c| c.solo);
        !any_solo || channel.solo
    }
}
