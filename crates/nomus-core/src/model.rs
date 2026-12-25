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
    /// The interface violet (`#7C6AF7`), the colour of new patterns.
    pub const VIOLET: Self = Self(0x7C, 0x6A, 0xF7);
}

/// Musical time signature.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimeSignature {
    /// Beats per bar.
    pub numerator: u8,
    /// Note value that gets one beat (4 = quarter note).
    pub denominator: u8,
}

impl TimeSignature {
    /// Steps (sixteenth notes) in one beat: 4 for x/4, 2 for x/8.
    pub fn steps_per_beat(self) -> u32 {
        (16 / u32::from(self.denominator.max(1))).max(1)
    }

    /// Steps (sixteenth notes) in one bar: 16 for 4/4, 12 for 6/8.
    pub fn steps_per_bar(self) -> u32 {
        (u32::from(self.numerator.max(1)) * 16 / u32::from(self.denominator.max(1))).max(1)
    }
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
    /// An external CLAP plugin instrument.
    Plugin {
        /// CLAP plugin id (e.g. `org.example.synth`).
        id: String,
        /// Display name, kept so the project reads well when the plugin is missing.
        name: String,
        /// The plugin's saved state (opaque bytes), captured when the project is saved.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        state: Option<PluginState>,
    },
}

/// Opaque plugin state bytes, stored as base64 text in project files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginState(pub Vec<u8>);

impl Serialize for PluginState {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use base64::Engine as _;
        s.serialize_str(&base64::engine::general_purpose::STANDARD.encode(&self.0))
    }
}

impl<'de> Deserialize<'de> for PluginState {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use base64::Engine as _;
        let text = String::deserialize(d)?;
        base64::engine::general_purpose::STANDARD
            .decode(text.as_bytes())
            .map(Self)
            .map_err(serde::de::Error::custom)
    }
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
    /// Mixer insert the channel feeds: `0` = master, `1..=MIXER_INSERTS` = an insert.
    #[serde(default)]
    pub insert: u8,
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
            insert: 0,
        }
    }
}

/// Number of mixer inserts (besides the master).
pub const MIXER_INSERTS: u8 = 16;

/// Effect slots per mixer track.
pub const FX_SLOTS: usize = 10;

/// An effect slot's content and settings, as stored in the project: a built-in effect or
/// a CLAP effect plugin.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Effect {
    /// 3-band EQ: low shelf 200 Hz, peak 1 kHz, high shelf 5 kHz; gains in dB (±18).
    Eq3 {
        /// Low gain, dB.
        low_db: f32,
        /// Mid gain, dB.
        mid_db: f32,
        /// High gain, dB.
        high_db: f32,
    },
    /// Peak compressor.
    Compressor {
        /// Threshold, dBFS (−60..0).
        threshold_db: f32,
        /// Ratio (1..20).
        ratio: f32,
        /// Attack, seconds.
        attack: f32,
        /// Release, seconds.
        release: f32,
        /// Make-up gain, dB (0..24).
        makeup_db: f32,
        /// Sidechain key: the insert whose signal drives the gain reduction instead of
        /// this track's own. It must be a lower-numbered insert than the track holding
        /// the compressor (inserts are processed in order); otherwise it is ignored.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sidechain: Option<u8>,
    },
    /// Tempo-synced stereo feedback delay.
    Delay {
        /// Delay time in beats (e.g. 0.75 = dotted eighth).
        beats: f32,
        /// Feedback `0.0..0.95`.
        feedback: f32,
        /// Wet/dry mix.
        mix: f32,
    },
    /// Algorithmic reverb.
    Reverb {
        /// Room size `0.0..=1.0`.
        size: f32,
        /// Damping `0.0..=1.0`.
        damping: f32,
        /// Wet/dry mix.
        mix: f32,
    },
    /// An external CLAP audio-effect plugin.
    Plugin {
        /// CLAP plugin id.
        id: String,
        /// Display name, kept so the project reads well when the plugin is missing.
        name: String,
        /// The plugin's saved state (opaque bytes), captured when the project is saved.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        state: Option<PluginState>,
    },
}

impl Effect {
    /// Every effect kind with default settings, for pickers.
    pub const DEFAULTS: [Self; 4] = [
        Self::Eq3 {
            low_db: 0.0,
            mid_db: 0.0,
            high_db: 0.0,
        },
        Self::Compressor {
            threshold_db: -18.0,
            ratio: 4.0,
            attack: 0.005,
            release: 0.12,
            makeup_db: 0.0,
            sidechain: None,
        },
        Self::Delay {
            beats: 0.75,
            feedback: 0.35,
            mix: 0.3,
        },
        Self::Reverb {
            size: 0.6,
            damping: 0.4,
            mix: 0.25,
        },
    ];

    /// Display name.
    pub fn name(&self) -> &str {
        match self {
            Self::Eq3 { .. } => "EQ",
            Self::Compressor { .. } => "Compressor",
            Self::Delay { .. } => "Delay",
            Self::Reverb { .. } => "Reverb",
            Self::Plugin { name, .. } => name,
        }
    }

    /// Whether this is a CLAP plugin.
    pub fn is_plugin(&self) -> bool {
        matches!(self, Self::Plugin { .. })
    }

    /// Replaces NaN/infinite values with defaults and clamps to valid ranges.
    #[must_use]
    pub fn sanitized(self) -> Self {
        let f = |v: f32, lo: f32, hi: f32, d: f32| if v.is_finite() { v.clamp(lo, hi) } else { d };
        match self {
            Self::Eq3 {
                low_db,
                mid_db,
                high_db,
            } => Self::Eq3 {
                low_db: f(low_db, -18.0, 18.0, 0.0),
                mid_db: f(mid_db, -18.0, 18.0, 0.0),
                high_db: f(high_db, -18.0, 18.0, 0.0),
            },
            Self::Compressor {
                threshold_db,
                ratio,
                attack,
                release,
                makeup_db,
                sidechain,
            } => Self::Compressor {
                threshold_db: f(threshold_db, -60.0, 0.0, -18.0),
                ratio: f(ratio, 1.0, 20.0, 4.0),
                attack: f(attack, 0.0001, 1.0, 0.005),
                release: f(release, 0.005, 3.0, 0.12),
                makeup_db: f(makeup_db, 0.0, 24.0, 0.0),
                sidechain: sidechain.filter(|k| (1..=MIXER_INSERTS).contains(k)),
            },
            Self::Delay {
                beats,
                feedback,
                mix,
            } => Self::Delay {
                beats: f(beats, 0.0625, 4.0, 0.75),
                feedback: f(feedback, 0.0, 0.95, 0.35),
                mix: f(mix, 0.0, 1.0, 0.3),
            },
            Self::Reverb { size, damping, mix } => Self::Reverb {
                size: f(size, 0.0, 1.0, 0.6),
                damping: f(damping, 0.0, 1.0, 0.4),
                mix: f(mix, 0.0, 1.0, 0.25),
            },
            plugin @ Self::Plugin { .. } => plugin,
        }
    }
}

/// Sends per mixer track.
pub const MAX_SENDS: usize = 4;

/// A post-fader send from one insert to a higher-numbered insert (a bus), in addition to
/// the track's normal path to the master. Sends only go "down" the mixer so routing can
/// never loop.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TrackSend {
    /// Destination insert, `1..=MIXER_INSERTS`; must be higher than the sending insert.
    pub to: u8,
    /// Send level, linear `0.0..=1.0`.
    pub level: f32,
}

/// Settings of an effect slot that apply to whatever effect it holds.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SlotSettings {
    /// A switched-off effect stays in its slot, with its settings, but the signal passes
    /// it by.
    pub off: bool,
    /// How much of the effect is heard: `0.0` = the signal as it came in, `1.0` = only
    /// the effect's output.
    pub mix: f32,
    /// Identifies a plugin within its track while it moves between slots, so the running
    /// plugin follows it (`0` for built-in effects and empty slots).
    pub uid: u32,
}

impl Default for SlotSettings {
    fn default() -> Self {
        Self {
            off: false,
            mix: 1.0,
            uid: 0,
        }
    }
}

/// Reads an array that may have been saved with fewer entries (older projects had fewer
/// effect slots): the missing ones are defaults.
fn padded_array<'de, D, T, const N: usize>(d: D) -> Result<[T; N], D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    struct Padded<T, const N: usize>(std::marker::PhantomData<T>);
    impl<'de, T: Deserialize<'de> + Default, const N: usize> serde::de::Visitor<'de> for Padded<T, N> {
        type Value = [T; N];

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "at most {N} entries")
        }

        fn visit_seq<A: serde::de::SeqAccess<'de>>(
            self,
            mut seq: A,
        ) -> Result<Self::Value, A::Error> {
            let mut out = std::array::from_fn(|_| T::default());
            for slot in &mut out {
                let Some(v) = seq.next_element()? else { break };
                *slot = v;
            }
            Ok(out)
        }
    }
    d.deserialize_tuple(N, Padded(std::marker::PhantomData))
}

fn default_slots(slots: &[SlotSettings; FX_SLOTS]) -> bool {
    slots.iter().all(|s| *s == SlotSettings::default())
}

/// One mixer strip (an insert or the master).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MixerTrack {
    /// Display name.
    pub name: String,
    /// Tag colour (`None` = the theme's neutral strip).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<Color>,
    /// Linear gain, `0.0..=1.25`.
    pub volume: f32,
    /// Stereo balance, `-1.0..=1.0`.
    pub pan: f32,
    /// Muted tracks are silent.
    pub mute: bool,
    /// When any insert is soloed, only soloed inserts are heard (master unaffected).
    pub solo: bool,
    /// Effect slots, processed in order (`None` = empty).
    #[serde(deserialize_with = "padded_array")]
    pub effects: [Option<Effect>; FX_SLOTS],
    /// On/off switch and mix of each slot.
    #[serde(
        default,
        deserialize_with = "padded_array",
        skip_serializing_if = "default_slots"
    )]
    pub slots: [SlotSettings; FX_SLOTS],
    /// Switches the whole effect chain off without touching its slots.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fx_off: bool,
    /// Sends to buses (at most [`MAX_SENDS`], one per destination).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sends: Vec<TrackSend>,
}

impl MixerTrack {
    /// A track at unity gain with no effects.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            color: None,
            volume: 1.0,
            pan: 0.0,
            mute: false,
            solo: false,
            effects: [const { None }; FX_SLOTS],
            slots: [SlotSettings::default(); FX_SLOTS],
            fx_off: false,
            sends: Vec::new(),
        }
    }

    /// Puts `effect` in `slot` (or empties it), switched on and fully mixed. Slots out of
    /// range are ignored.
    pub fn set_effect(&mut self, slot: usize, effect: Option<Effect>) {
        if slot >= FX_SLOTS {
            return;
        }
        let uid = if effect.as_ref().is_some_and(Effect::is_plugin) {
            self.free_uid()
        } else {
            0
        };
        self.effects[slot] = effect;
        self.slots[slot] = SlotSettings {
            uid,
            ..SlotSettings::default()
        };
    }

    /// The first empty slot.
    pub fn free_slot(&self) -> Option<usize> {
        self.effects.iter().position(Option::is_none)
    }

    /// Moves the effect in slot `from` to slot `to`; the slots in between shift by one.
    pub(crate) fn move_effect(&mut self, from: usize, to: usize) {
        let (lo, hi) = (from.min(to), from.max(to));
        if from < to {
            self.effects[lo..=hi].rotate_left(1);
            self.slots[lo..=hi].rotate_left(1);
        } else {
            self.effects[lo..=hi].rotate_right(1);
            self.slots[lo..=hi].rotate_right(1);
        }
    }

    /// Whether the effect in `slot` is heard: present, switched on, chain not bypassed.
    pub fn slot_active(&self, slot: usize) -> bool {
        !self.fx_off && self.effects.get(slot).is_some_and(Option::is_some) && !self.slots[slot].off
    }

    fn free_uid(&self) -> u32 {
        self.slots
            .iter()
            .map(|s| s.uid)
            .max()
            .unwrap_or(0)
            .saturating_add(1)
    }

    /// Clamps numbers and sanitizes effects.
    #[must_use]
    pub fn sanitized(mut self) -> Self {
        self.volume = if self.volume.is_finite() {
            self.volume.clamp(0.0, 1.25)
        } else {
            1.0
        };
        self.pan = if self.pan.is_finite() {
            self.pan.clamp(-1.0, 1.0)
        } else {
            0.0
        };
        for e in self.effects.iter_mut().flatten() {
            *e = e.clone().sanitized();
        }
        for slot in 0..FX_SLOTS {
            let s = self.slots[slot];
            self.slots[slot] = match &self.effects[slot] {
                None => SlotSettings::default(),
                Some(e) => SlotSettings {
                    off: s.off,
                    mix: if s.mix.is_finite() {
                        s.mix.clamp(0.0, 1.0)
                    } else {
                        1.0
                    },
                    uid: if !e.is_plugin() {
                        0
                    } else if s.uid == 0 || self.slots[..slot].iter().any(|o| o.uid == s.uid) {
                        self.free_uid()
                    } else {
                        s.uid
                    },
                },
            };
        }
        let mut seen = Vec::with_capacity(MAX_SENDS);
        self.sends.retain(|s| {
            let ok = (1..=MIXER_INSERTS).contains(&s.to) && !seen.contains(&s.to);
            seen.push(s.to);
            ok
        });
        self.sends.truncate(MAX_SENDS);
        for s in &mut self.sends {
            s.level = if s.level.is_finite() {
                s.level.clamp(0.0, 1.0)
            } else {
                0.0
            };
        }
        self
    }
}

/// The mixer: inserts plus the master, which always ends in a limiter.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Mixer {
    /// Inserts `1..=MIXER_INSERTS` (index 0 here is insert 1).
    pub inserts: Vec<MixerTrack>,
    /// The master track.
    pub master: MixerTrack,
    /// Master limiter ceiling, dBFS (−24..0).
    pub limiter_ceiling_db: f32,
}

impl Default for Mixer {
    fn default() -> Self {
        Self {
            inserts: (1..=MIXER_INSERTS)
                .map(|i| MixerTrack::new(format!("Insert {i}")))
                .collect(),
            master: MixerTrack::new("Master"),
            limiter_ceiling_db: -0.3,
        }
    }
}

impl Mixer {
    /// Track by number: `0` = master, `1..=MIXER_INSERTS` = inserts.
    pub fn track(&self, index: u8) -> Option<&MixerTrack> {
        if index == 0 {
            Some(&self.master)
        } else {
            self.inserts.get(usize::from(index) - 1)
        }
    }

    /// Mutable track by number.
    pub fn track_mut(&mut self, index: u8) -> Option<&mut MixerTrack> {
        if index == 0 {
            Some(&mut self.master)
        } else {
            self.inserts.get_mut(usize::from(index) - 1)
        }
    }

    /// Whether insert `index` is heard (mute and solo); the master always is unless muted.
    pub fn is_audible(&self, index: u8) -> bool {
        self.audibility()
            .get(usize::from(index))
            .copied()
            .unwrap_or(false)
    }

    /// [`is_audible`](Self::is_audible) for every track, master first. A bus fed by an
    /// audible insert's send stays audible while other inserts are soloed, so soloing a
    /// track keeps its reverb.
    pub fn audibility(&self) -> Vec<bool> {
        let solo = self.inserts.iter().any(|i| i.solo);
        let mut out = Vec::with_capacity(self.inserts.len() + 1);
        out.push(!self.master.mute);
        for (k, t) in self.inserts.iter().enumerate() {
            let index = k + 1;
            let fed = self.inserts[..k].iter().enumerate().any(|(j, src)| {
                out[j + 1]
                    && src
                        .sends
                        .iter()
                        .any(|s| usize::from(s.to) == index && s.level > 0.0)
            });
            out.push(!t.mute && (!solo || t.solo || fed));
        }
        out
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
    /// A parameter curve: linear ramps between points, the last value held after them.
    Automation {
        /// The parameter it moves.
        target: AutomationTarget,
        /// Points sorted by tick (see [`normalize_points`]).
        points: Vec<AutomationPoint>,
    },
}

/// A parameter an automation clip can move.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AutomationTarget {
    /// A channel's volume (`0.0..=1.25`).
    ChannelVolume(ChannelId),
    /// A channel's pan (`-1.0..=1.0`).
    ChannelPan(ChannelId),
    /// A mixer track's volume (`0` = master).
    MixerVolume(u8),
    /// A CLAP plugin parameter, over the parameter's whole range.
    PluginParam {
        /// The plugin.
        owner: PluginOwner,
        /// CLAP parameter id.
        param: u32,
    },
}

/// Where a plugin lives: a plugin channel or an effect slot of the mixer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PluginOwner {
    /// The instrument of a plugin channel.
    Channel(ChannelId),
    /// The effect in a mixer slot.
    Slot {
        /// Mixer track (`0` = master).
        track: u8,
        /// Slot `0..FX_SLOTS`.
        slot: u8,
    },
}

impl AutomationTarget {
    /// The parameter value for a normalized automation value `0.0..=1.0`.
    pub fn value(self, normalized: f32) -> f32 {
        let n = normalized.clamp(0.0, 1.0);
        match self {
            Self::ChannelVolume(_) | Self::MixerVolume(_) => n * 1.25,
            Self::ChannelPan(_) => n * 2.0 - 1.0,
            Self::PluginParam { .. } => n,
        }
    }

    /// The normalized automation value `0.0..=1.0` for a parameter value.
    pub fn normalize(self, value: f32) -> f32 {
        match self {
            Self::ChannelVolume(_) | Self::MixerVolume(_) => value / 1.25,
            Self::ChannelPan(_) => f32::midpoint(value, 1.0),
            Self::PluginParam { .. } => value,
        }
        .clamp(0.0, 1.0)
    }
}

/// Largest [`AutomationPoint::value`].
pub const AUTOMATION_MAX: u16 = 1000;

/// One point of an automation curve.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct AutomationPoint {
    /// Position in ticks from the clip start ([`TICKS_PER_STEP`] per step).
    pub tick: u32,
    /// Normalized value, `0..=AUTOMATION_MAX`.
    pub value: u16,
}

impl AutomationPoint {
    /// The value as `0.0..=1.0`.
    pub fn normalized(self) -> f32 {
        f32::from(self.value.min(AUTOMATION_MAX)) / f32::from(AUTOMATION_MAX)
    }
}

/// Sorts points by tick, clamps values and keeps one point per tick (the last one).
pub fn normalize_points(points: &mut Vec<AutomationPoint>) {
    for p in points.iter_mut() {
        p.value = p.value.min(AUTOMATION_MAX);
    }
    points.sort_by_key(|p| p.tick);
    // `dedup_by_key` keeps the first of a run; keep the last instead.
    points.reverse();
    points.dedup_by_key(|p| p.tick);
    points.reverse();
}

impl Default for ClipSource {
    /// The first pattern of a fresh project (only used to fill struct literals).
    fn default() -> Self {
        Self::Pattern(PatternId(0))
    }
}

/// Quietest clip gain, in tenths of a dB (−60 dB).
pub const CLIP_GAIN_MIN: i16 = -600;
/// Loudest clip gain, in tenths of a dB (+12 dB).
pub const CLIP_GAIN_MAX: i16 = 120;

/// The part of a [`Clip`]'s position smaller than a step, in ticks (each less than
/// [`TICKS_PER_STEP`]). Always zero for pattern and automation clips.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct ClipFine {
    /// Ticks after [`Clip::start`].
    pub start: u8,
    /// Ticks on top of [`Clip::length`].
    pub length: u8,
    /// Ticks on top of [`Clip::offset`].
    pub offset: u8,
}

impl ClipFine {
    #[allow(clippy::trivially_copy_pass_by_ref)] // serde's skip_serializing_if signature
    fn is_zero(&self) -> bool {
        *self == Self::default()
    }
}

/// A clip on the Playlist.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Clip {
    /// Track index, `0..PLAYLIST_TRACKS`.
    pub track: u16,
    /// Start, in steps from the song start.
    pub start: u32,
    /// Length in steps (at least 1).
    pub length: u32,
    /// What the clip plays.
    pub source: ClipSource,
    /// Where in its source the clip starts, in steps: an audio clip skips this much of
    /// its file and a pattern clip starts this far into its pattern. Slicing a clip or
    /// trimming its left edge moves this.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub offset: u32,
    /// Ticks past the whole steps above, for audio clips cut between two steps. Read and
    /// write positions through [`Clip::start_tick`], [`Clip::end_tick`],
    /// [`Clip::length_ticks`], [`Clip::offset_ticks`] and [`Clip::place`].
    #[serde(default, skip_serializing_if = "ClipFine::is_zero")]
    pub fine: ClipFine,
    /// Fade-in length of an audio clip, in ticks ([`TICKS_PER_STEP`] per step).
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub fade_in: u32,
    /// Fade-out length of an audio clip, in ticks.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub fade_out: u32,
    /// Gain of an audio clip in tenths of a dB, [`CLIP_GAIN_MIN`]..=[`CLIP_GAIN_MAX`].
    #[serde(default, skip_serializing_if = "is_zero_i16")]
    pub gain: i16,
    /// Muted clips stay on the Playlist but make no sound.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub muted: bool,
}

#[allow(clippy::trivially_copy_pass_by_ref)] // serde's skip_serializing_if signature
fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}

#[allow(clippy::trivially_copy_pass_by_ref)] // serde's skip_serializing_if signature
fn is_zero_i16(v: &i16) -> bool {
    *v == 0
}

impl Clip {
    /// Follows an effect that moved between slots of mixer track `track`: automation of
    /// a plugin in slot `s` now drives slot `new_slot(s)`.
    pub(crate) fn remap_slot(&mut self, track: u8, new_slot: impl Fn(u8) -> u8) {
        if let ClipSource::Automation {
            target:
                AutomationTarget::PluginParam {
                    owner: PluginOwner::Slot { track: t, slot },
                    ..
                },
            ..
        } = &mut self.source
            && *t == track
        {
            *slot = new_slot(*slot);
        }
    }

    /// A clip with no offset, fades, gain change or mute.
    pub fn new(track: u16, start: u32, length: u32, source: ClipSource) -> Self {
        Self {
            track,
            start,
            length,
            source,
            ..Self::default()
        }
    }

    /// First step after the clip (a step the clip only partly covers counts as its own).
    pub fn end(&self) -> u32 {
        u32::try_from(self.end_tick().div_ceil(u64::from(TICKS_PER_STEP))).unwrap_or(u32::MAX)
    }

    /// Start, in ticks from the song start.
    pub fn start_tick(&self) -> u64 {
        ticks(self.start, self.fine.start)
    }

    /// Length in ticks.
    pub fn length_ticks(&self) -> u64 {
        ticks(self.length, self.fine.length)
    }

    /// First tick after the clip.
    pub fn end_tick(&self) -> u64 {
        self.start_tick() + self.length_ticks()
    }

    /// Where in its source the clip starts, in ticks.
    pub fn offset_ticks(&self) -> u64 {
        ticks(self.offset, self.fine.offset)
    }

    /// Whether the clip can start and end between two steps (audio can; patterns and
    /// automation stay on the step grid).
    pub fn is_fine(&self) -> bool {
        matches!(self.source, ClipSource::Audio { .. })
    }

    /// Sets the start, length and source offset, in ticks.
    pub fn place(&mut self, start: u64, length: u64, offset: u64) {
        let split = |t: u64| {
            let step = u64::from(TICKS_PER_STEP);
            (
                u32::try_from(t / step).unwrap_or(u32::MAX),
                (t % step) as u8,
            )
        };
        (self.start, self.fine.start) = split(start);
        (self.length, self.fine.length) = split(length);
        (self.offset, self.fine.offset) = split(offset);
    }

    /// The clip gain as a linear factor.
    pub fn gain_linear(&self) -> f32 {
        10f32.powf(f32::from(self.gain.clamp(CLIP_GAIN_MIN, CLIP_GAIN_MAX)) / 200.0)
    }

    /// Splits the clip at song step `at`. See [`Clip::split_at_tick`].
    pub fn split(&self, at: u32) -> Option<(Self, Self)> {
        self.split_at_tick(ticks(at, 0))
    }

    /// Splits the clip at song tick `at` (strictly inside it, and on a step unless
    /// [`Clip::is_fine`]) into a left and a right part. The right part continues the
    /// source where the left one stops; the left part keeps the fade-in and the right
    /// part the fade-out.
    pub fn split_at_tick(&self, at: u64) -> Option<(Self, Self)> {
        if at <= self.start_tick() || at >= self.end_tick() {
            return None;
        }
        if !self.is_fine() && !at.is_multiple_of(u64::from(TICKS_PER_STEP)) {
            return None;
        }
        let cut = at - self.start_tick();
        let rest = self.length_ticks() - cut;
        let clamp = |fade: u32, len: u64| u64::from(fade).min(len) as u32;
        let mut left = Self {
            fade_out: 0,
            fade_in: clamp(self.fade_in, cut),
            ..self.clone()
        };
        left.place(self.start_tick(), cut, self.offset_ticks());
        let mut right = Self {
            fade_in: 0,
            fade_out: clamp(self.fade_out, rest),
            ..self.clone()
        };
        right.place(at, rest, self.offset_ticks() + cut);
        if let (
            ClipSource::Automation { points: before, .. },
            ClipSource::Automation { points: after, .. },
        ) = (&mut left.source, &mut right.source)
        {
            // Curves have no offset: each part gets its own points, with the value at
            // the cut on both sides so the curve keeps its shape.
            let cut = u32::try_from(cut).unwrap_or(u32::MAX);
            let whole = std::mem::take(before);
            (*before, *after) = split_points(&whole, cut);
            right.offset = self.offset;
        }
        Some((left, right))
    }
}

/// `steps` plus `fine` ticks, in ticks.
fn ticks(steps: u32, fine: u8) -> u64 {
    u64::from(steps) * u64::from(TICKS_PER_STEP) + u64::from(fine)
}

/// Splits a curve (sorted points) at tick `cut` > 0; the second part starts at tick 0.
fn split_points(
    points: &[AutomationPoint],
    cut: u32,
) -> (Vec<AutomationPoint>, Vec<AutomationPoint>) {
    let at = points.partition_point(|p| p.tick < cut);
    let mut left = points[..at].to_vec();
    let mut right: Vec<AutomationPoint> = points[at..]
        .iter()
        .map(|p| AutomationPoint {
            tick: p.tick - cut,
            value: p.value,
        })
        .collect();
    let value_at = |tick: u32| {
        let next = points.partition_point(|p| p.tick <= tick);
        match (next.checked_sub(1).map(|i| points[i]), points.get(next)) {
            (Some(a), Some(b)) => {
                let f = f64::from(tick - a.tick) / f64::from(b.tick - a.tick).max(1.0);
                let v = f64::from(a.value) + (f64::from(b.value) - f64::from(a.value)) * f;
                Some(v.round() as u16)
            }
            (Some(a), None) => Some(a.value),
            (None, b) => b.map(|b| b.value),
        }
    };
    if right.first().is_none_or(|p| p.tick > 0)
        && let Some(value) = value_at(cut)
    {
        right.insert(0, AutomationPoint { tick: 0, value });
    }
    if left.last().is_none_or(|p| p.tick < cut - 1)
        && let Some(value) = value_at(cut - 1)
    {
        left.push(AutomationPoint {
            tick: cut - 1,
            value,
        });
    }
    (left, right)
}

/// One Playlist track's name and switches.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct PlaylistTrack {
    /// Display name (empty = "Track N").
    pub name: String,
    /// Muted tracks are silent.
    pub mute: bool,
    /// When any track is soloed, only soloed tracks are heard.
    pub solo: bool,
    /// Tag colour (`None` = none).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<Color>,
    /// Mixer insert the track's audio clips feed (`0` = master). Pattern clips go where
    /// their channels do.
    pub insert: u8,
}

/// The song arrangement.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Playlist {
    /// Clips, sorted by `(track, start)`.
    pub clips: Vec<Clip>,
    /// Loop region `(start, end)` in steps, `start < end`; `None` plays the whole song.
    pub loop_region: Option<(u32, u32)>,
    /// Track names and mute/solo switches, by track index. Missing entries are defaults.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tracks: Vec<PlaylistTrack>,
}

impl Playlist {
    /// The settings of `track` (defaults when never changed).
    pub fn track(&self, track: u16) -> PlaylistTrack {
        self.tracks
            .get(usize::from(track))
            .cloned()
            .unwrap_or_default()
    }

    /// Whether clips on `track` are heard (track mute and solo).
    pub fn track_audible(&self, track: u16) -> bool {
        let solo = self.tracks.iter().any(|t| t.solo);
        let t = self.tracks.get(usize::from(track));
        let mute = t.is_some_and(|t| t.mute);
        let soloed = t.is_some_and(|t| t.solo);
        !mute && (!solo || soloed)
    }

    /// Whether `clip` makes sound: not muted itself, on an audible track.
    pub fn clip_audible(&self, clip: &Clip) -> bool {
        !clip.muted && self.track_audible(clip.track)
    }
}

/// The clips after a tempo change from `from` to `to` BPM. Positions are musical, so
/// patterns and automation stay as they are, but audio plays at its own speed: its length
/// in ticks changes with the tempo so that it still plays the same part of its file.
///
/// - Every audio clip still starts on the same tick of the song and point of its file.
/// - Pieces of a cut clip that follow each other without a break move as one clip.
/// - Audio that runs right up to a different audio clip on its track (a rearranged beat)
///   keeps its place in the bar instead: it plays until that next clip, as before.
pub fn retime_clips(clips: &[Clip], from: f32, to: f32) -> Vec<Clip> {
    let k = f64::from(to.clamp(MIN_BPM, MAX_BPM)) / f64::from(from.clamp(MIN_BPM, MAX_BPM));
    let scale = |ticks: u64| (ticks as f64 * k).round() as u64;
    let mut out = clips.to_vec();
    let mut audio: Vec<usize> = (0..out.len()).filter(|i| out[*i].is_fine()).collect();
    audio.sort_by_key(|&i| (clips[i].track, clips[i].start_tick()));
    let touches = |a: &Clip, b: &Clip| a.track == b.track && a.end_tick() == b.start_tick();
    let continues = |a: &Clip, b: &Clip| {
        touches(a, b)
            && a.source == b.source
            && a.offset_ticks() + a.length_ticks() == b.offset_ticks()
    };
    let mut rest = audio.as_slice();
    while !rest.is_empty() {
        let n = 1 + rest
            .windows(2)
            .take_while(|w| continues(&clips[w[0]], &clips[w[1]]))
            .count();
        let (run, after) = rest.split_at(n);
        rest = after;
        let on_the_beat = after
            .first()
            .is_some_and(|&next| touches(&clips[run[n - 1]], &clips[next]));
        let start = clips[run[0]].start_tick();
        let offset = scale(clips[run[0]].offset_ticks());
        for &i in run {
            let c = &clips[i];
            let (mut a, mut b) = (c.start_tick() - start, c.end_tick() - start);
            if !on_the_beat {
                (a, b) = (scale(a), scale(b).max(scale(a) + 1));
                out[i].fade_in = scale(u64::from(c.fade_in)) as u32;
                out[i].fade_out = scale(u64::from(c.fade_out)) as u32;
            }
            out[i].place(start + a, b - a, offset + a);
        }
    }
    out
}

/// Sorts clips canonically and clamps their fields to valid ranges.
pub fn normalize_clips(clips: &mut Vec<Clip>) {
    for c in clips.iter_mut() {
        let max = TICKS_PER_STEP as u8 - 1;
        c.fine = if c.is_fine() {
            ClipFine {
                start: c.fine.start.min(max),
                length: c.fine.length.min(max),
                offset: c.fine.offset.min(max),
            }
        } else {
            ClipFine::default()
        };
        if c.fine.length == 0 {
            c.length = c.length.max(1);
        }
        c.track = c.track.min(PLAYLIST_TRACKS - 1);
        c.gain = c.gain.clamp(CLIP_GAIN_MIN, CLIP_GAIN_MAX);
        let ticks = u32::try_from(c.length_ticks()).unwrap_or(u32::MAX);
        c.fade_in = c.fade_in.min(ticks);
        c.fade_out = c.fade_out.min(ticks - c.fade_in);
    }
    clips.sort_by_key(|a| (a.track, a.start_tick(), a.length_ticks()));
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
    /// The pattern this one is a variation of. Patterns that share the same root (their
    /// own id when this is `None`) form a variation family; see [`Project::variations`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variation_of: Option<PatternId>,
}

impl Pattern {
    /// Creates an empty pattern of [`DEFAULT_STEPS`] steps.
    pub fn new(id: PatternId, name: impl Into<String>) -> Self {
        Self {
            id,
            name: name.into(),
            color: Color::VIOLET,
            length: DEFAULT_STEPS,
            rows: Vec::new(),
            notes: Vec::new(),
            variation_of: None,
        }
    }

    /// The id shared by every pattern of this pattern's variation family.
    pub fn family(&self) -> PatternId {
        self.variation_of.unwrap_or(self.id)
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

/// The short tag of the `index`-th member of a variation family: `A`..`Z`, then numbers
/// from 27 on.
pub fn variation_label(index: usize) -> String {
    match u8::try_from(index) {
        Ok(i) if i < 26 => char::from(b'A' + i).to_string(),
        _ => (index + 1).to_string(),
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
    /// Mixer inserts and master.
    #[serde(default)]
    pub mixer: Mixer,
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
            mixer: Mixer::default(),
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
        let bar = self.time_signature.steps_per_bar();
        let end = self
            .playlist
            .clips
            .iter()
            .filter(|c| match &c.source {
                ClipSource::Pattern(id) => self.pattern(*id).is_some(),
                ClipSource::Audio { .. } | ClipSource::Automation { .. } => true,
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

    /// The variation family of `id`, in display order (empty if the pattern is unknown).
    /// A pattern without variations is a family of one.
    pub fn variations(&self, id: PatternId) -> Vec<PatternId> {
        let Some(family) = self.pattern(id).map(Pattern::family) else {
            return Vec::new();
        };
        self.patterns
            .iter()
            .filter(|p| p.family() == family)
            .map(|p| p.id)
            .collect()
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
