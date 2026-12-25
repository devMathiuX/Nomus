//! The audio-thread engine and its UI-side handle.

use std::sync::Arc;

use nomus_core::{ChannelId, FX_SLOTS};
use nomus_dsp::{Click, DrumVoice, EffectParams, EffectUnit, SampleData, SamplerVoice, Synth};
use nomus_plugins::{MAX_BLOCK, Transport};
use rtrb::{Consumer, Producer, RingBuffer};

use nomus_core::TICKS_PER_STEP;

use crate::delay::{Ahead, Alignment, History, MAX_LATENCY};
use crate::plan::{
    LaneTarget, MAX_CHANNELS, MIXER_TRACKS, ParamOwner, PlanChannel, PlanClip, PlanMixer,
    PlanVoice, RenderPlan,
};
use crate::plugin::PluginVoice;

/// Messages from the UI thread to the audio thread.
#[derive(Debug)]
pub enum EngineCommand {
    /// Start playback from the beginning of the pattern.
    Play,
    /// Stop playback (voices ring out).
    Stop,
    /// Swap in a new render plan; the old one is sent back for deallocation.
    SetPlan(Box<RenderPlan>),
    /// Turn the metronome on or off.
    SetMetronome(bool),
    /// Audition one channel immediately (e.g. when a step is clicked).
    Audition {
        /// Channel index in the plan.
        channel: usize,
        /// MIDI key (ignored by drums and the one-shot sampler); the step sequencer uses
        /// [`STEP_KEY`].
        key: u8,
        /// Velocity `0.0..=1.0`.
        velocity: f32,
    },
    /// Play a sample on the dedicated preview voice (browser preview), or stop it with
    /// `None`.
    ///
    /// The sender must keep its own reference to the sample alive (the UI sample cache
    /// does) so the audio thread never drops the last one.
    Preview(Option<Arc<SampleData>>),
    /// Steps of metronome-only count-in played before the next [`EngineCommand::Play`]
    /// starts the plan (`0` = none). Applies to that one start only.
    CountIn(u32),
    /// Like [`EngineCommand::Play`], starting `steps` into the plan (a fraction of its
    /// first step, for a song position between two steps). Audio clips already under
    /// way start from the matching point of their file.
    PlayFrom(f64),
    /// Send live MIDI input to this plan channel (`None` = nowhere). Held notes on the
    /// previous target are released.
    SetMidiTarget(Option<usize>),
    /// Install (or clear) the effect instance of a mixer slot. Units are created off the
    /// audio thread; the replaced one is sent back for deallocation. See [`FxSync`].
    SetEffect {
        /// Mixer track (`0` = master).
        track: usize,
        /// Slot `0..FX_SLOTS`.
        slot: usize,
        /// The new unit, or `None` to empty the slot.
        unit: Option<Box<EffectUnit>>,
    },
    /// Install (or remove, with `None`) the plugin voice that renders a channel whose
    /// plan voice is [`PlanVoice::Plugin`]. The replaced voice comes back as
    /// [`Garbage::Plugin`]. At most [`MAX_PLUGINS`] voices are installed at once; extra
    /// ones are sent straight back.
    SetPlugin {
        /// Channel the voice belongs to.
        channel: ChannelId,
        /// The voice (with an activated processor), or `None`.
        voice: Option<Box<PluginVoice>>,
    },
    /// Install (or remove, with `None`) the effect plugin of a mixer slot whose plan
    /// entry is a plugin ([`PlanTrack::plugins`]). The replaced voice comes back as
    /// [`Garbage::Plugin`]. At most [`MAX_FX_PLUGINS`] are installed at once.
    SetFxPlugin {
        /// Mixer track (`0` = master).
        track: usize,
        /// Slot `0..FX_SLOTS`.
        slot: usize,
        /// The plugin (with an activated processor), or `None`.
        voice: Option<Box<PluginVoice>>,
    },
    /// Exchange the effect plugins installed in two slots of a mixer track (either may be
    /// empty), for a chain whose order changed. The plugins keep running.
    SwapFxPlugins {
        /// Mixer track (`0` = master).
        track: usize,
        /// One slot, `0..FX_SLOTS`.
        a: usize,
        /// The other slot.
        b: usize,
    },
}

/// A MIDI message for the engine, already parsed (see `nomus-io`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MidiEvent {
    /// Key pressed.
    NoteOn {
        /// MIDI key.
        key: u8,
        /// Velocity `1..=127`.
        velocity: u8,
    },
    /// Key released.
    NoteOff {
        /// MIDI key.
        key: u8,
    },
    /// Release every held note (CC 123 / panic).
    AllNotesOff,
}

/// Things the audio thread hands back to the UI thread to free.
#[derive(Debug)]
pub enum Garbage {
    /// A retired render plan.
    Plan(Box<RenderPlan>),
    /// A replaced effect instance.
    Effect(Box<EffectUnit>),
    /// A replaced or rejected plugin voice: deactivate its processor on the main thread
    /// (see [`PluginVoice::into_processor`]).
    Plugin(Box<PluginVoice>),
}

/// Messages from the audio thread to the UI thread, sent once per block.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EngineEvent {
    /// Transport position.
    Position {
        /// Whether the transport is running.
        playing: bool,
        /// Position in sixteenth-note steps since play started.
        steps: f64,
    },
    /// Peak levels of the master output in this block.
    Meter {
        /// Left peak (linear).
        left: f32,
        /// Right peak (linear).
        right: f32,
    },
    /// Post-fader peak levels of every mixer track in this block (`[0]` = master).
    TrackMeters([[f32; 2]; MIXER_TRACKS]),
    /// A live MIDI note reached the MIDI target channel (used for recording).
    MidiNote {
        /// MIDI key.
        key: u8,
        /// Velocity `1..=127`, or `0` for a note-off.
        velocity: u8,
        /// Transport position the player was hearing when the note came in, in steps
        /// (the engine is ahead of it by the output's and the plugins' latency).
        steps: f64,
        /// Whether the transport was running.
        playing: bool,
    },
}

const COMMAND_CAPACITY: usize = 1024;
const MIDI_CAPACITY: usize = 512;
const EVENT_CAPACITY: usize = 1024;
const GARBAGE_CAPACITY: usize = 64;
const MASTER_GAIN: f32 = 0.7;
/// Most plugin voices installed at once.
pub const MAX_PLUGINS: usize = 64;
/// Most effect plugins installed at once: one in every slot.
pub const MAX_FX_PLUGINS: usize = MIXER_TRACKS * FX_SLOTS;
/// Time a slot takes to fade between bypassed and fully on, so switches do not click.
const WET_RAMP_SECONDS: f32 = 0.01;
/// Most note triggers scheduled in one block (more are dropped).
const MAX_TRIGGERS: usize = 8192;
/// [`Trigger::channel`] value of a metronome click (`key` = 1 for an accent).
const CLICK_CHANNEL: u16 = u16::MAX;

/// A note the scheduler starts at a frame of the current block.
#[derive(Debug, Clone, Copy)]
struct Trigger {
    frame: u32,
    channel: u16,
    key: u8,
    velocity: f32,
    gate: u32,
    /// Index of the note in its channel (audio clips look up their part of the file).
    note: u32,
    /// Extra frames into an audio clip's file (playback started inside the clip).
    offset: u32,
}

/// The installed plugin voice of plan channel `channel`, if it has one.
fn plugin_of<'a>(
    plugins: &'a mut [(ChannelId, Box<PluginVoice>)],
    plan: &RenderPlan,
    channel: usize,
) -> Option<&'a mut PluginVoice> {
    let PlanVoice::Plugin(id) = plan.channels.get(channel)?.voice else {
        return None;
    };
    plugins
        .iter_mut()
        .find(|(c, _)| *c == id)
        .map(|(_, v)| &mut **v)
}

/// The audio clip of `ch` that is under way at `tick` (it began before it), as an index
/// into its notes.
fn clip_at(ch: &PlanChannel, tick: f64) -> Option<usize> {
    if ch.clips.is_empty() {
        return None;
    }
    ch.notes
        .iter()
        .position(|n| f64::from(n.start) < tick && f64::from(n.start) + f64::from(n.length) > tick)
}

/// An audio clip under way.
#[derive(Clone, Copy)]
struct Sounding<'a> {
    sample: &'a Arc<SampleData>,
    clip: PlanClip,
    velocity: f32,
    /// Ticks from the plan's position to the clip's start and end.
    start: f64,
    end: f64,
}

impl<'a> Sounding<'a> {
    /// The clip under way on channel `channel` at `tick`.
    fn at(plan: &'a RenderPlan, channel: usize, tick: f64) -> Option<Self> {
        let ch = plan.channels.get(channel)?;
        let PlanVoice::Sampler(Some(sample)) = &ch.voice else {
            return None;
        };
        let k = clip_at(ch, tick)?;
        let note = ch.notes[k];
        Some(Self {
            sample,
            clip: *ch.clips.get(k)?,
            velocity: note.velocity,
            start: f64::from(note.start) - tick,
            end: f64::from(note.start) + f64::from(note.length) - tick,
        })
    }

    /// Same file at the same point.
    fn same_audio(&self, other: &Self) -> bool {
        Arc::ptr_eq(self.sample, other.sample)
            && self.clip.offset == other.clip.offset
            && (self.start - other.start).abs() < 0.5
    }

    /// Same end, gain and fades as well.
    fn same_shape(&self, other: &Self) -> bool {
        self.clip == other.clip
            && self.velocity == other.velocity
            && (self.end - other.end).abs() < 0.5
    }
}

/// Starts a note now: on the channel's plugin voice if it has one, otherwise as a
/// trigger for the built-in voice at `frame`.
fn schedule(
    plugins: &mut [(ChannelId, Box<PluginVoice>)],
    triggers: &mut Vec<Trigger>,
    plan: &RenderPlan,
    t: Trigger,
) {
    if let PlanVoice::Plugin(_) = plan.channels[usize::from(t.channel)].voice {
        if let Some(p) = plugin_of(plugins, plan, usize::from(t.channel)) {
            p.trigger(t.frame, t.key, t.velocity, t.gate);
        }
    } else if triggers.len() < triggers.capacity() {
        triggers.push(t);
    }
}

/// A preallocated voice slot.
///
/// Variants are stored inline on purpose: boxing the synth would allocate when a slot
/// changes instrument, which happens on the audio thread.
#[derive(Debug, Clone)]
#[allow(clippy::large_enum_variant)]
enum Voice {
    Drum(DrumVoice),
    Synth(Synth),
    Sampler(SamplerVoice),
    Silent,
}

/// Key the step sequencer plays on synth channels (C5).
pub const STEP_KEY: u8 = 72;

impl Voice {
    #[inline]
    fn next_frame(&mut self) -> (f32, f32) {
        match self {
            Self::Drum(d) => {
                let s = d.next_sample();
                (s, s)
            }
            Self::Synth(s) => {
                let s = s.next_sample();
                (s, s)
            }
            Self::Sampler(s) => s.next_frame(),
            Self::Silent => (0.0, 0.0),
        }
    }

    /// Plays `key` (ignored by drums and the one-shot sampler) for `gate` samples.
    #[inline]
    fn trigger(&mut self, key: u8, velocity: f32, gate: u32) {
        match self {
            Self::Drum(d) => d.trigger(velocity),
            Self::Synth(s) => s.note_on(key, velocity, Some(gate)),
            Self::Sampler(s) => s.trigger(velocity),
            Self::Silent => {}
        }
    }

    /// Starts `key` with no gate: it sounds until [`Voice::release`].
    #[inline]
    fn hold(&mut self, key: u8, velocity: f32) {
        match self {
            Self::Synth(s) => s.note_on(key, velocity, None),
            other => other.trigger(key, velocity, u32::MAX),
        }
    }

    /// Releases a held `key` (drums and the one-shot sampler ring out on their own).
    #[inline]
    fn release(&mut self, key: u8) {
        if let Self::Synth(s) = self {
            s.note_off(key);
        }
    }

    /// Reconfigures this slot for `want` without allocating (cloning an `Arc` only bumps
    /// a reference count).
    fn match_kind(&mut self, want: &PlanVoice, sample_rate: f32) {
        match (&mut *self, want) {
            (Self::Drum(d), &PlanVoice::Drum(k)) => {
                if d.kind() != k {
                    *d = DrumVoice::new(k, sample_rate);
                }
            }
            (Self::Synth(s), PlanVoice::Synth(settings)) => {
                if s.settings() != settings {
                    s.set_settings(*settings);
                }
            }
            (Self::Sampler(s), PlanVoice::Sampler(sample)) => s.set_sample(sample.clone()),
            (Self::Silent, PlanVoice::Silent) => {}
            (_, &PlanVoice::Drum(k)) => *self = Self::Drum(DrumVoice::new(k, sample_rate)),
            (_, PlanVoice::Synth(settings)) => {
                *self = Self::Synth(Synth::new(sample_rate, *settings));
            }
            (_, PlanVoice::Sampler(sample)) => {
                *self = Self::Sampler(SamplerVoice::new(sample.clone()));
            }
            (_, PlanVoice::Silent | PlanVoice::Plugin(_)) => *self = Self::Silent,
        }
    }
}

/// The real-time engine. Owned by the audio thread.
#[derive(Debug)]
pub struct Engine {
    sample_rate: f32,
    plan: Box<RenderPlan>,
    voices: Vec<Voice>,
    metronome: bool,
    click: Click,
    /// Browser preview voice, mixed straight to the master.
    preview: SamplerVoice,
    /// Length of one sixteenth-note step at the current tempo, in samples.
    samples_per_step: u32,
    playing: bool,
    /// Position in steps since play.
    position: f64,
    /// Absolute index of the next step to trigger.
    next_step: u64,
    /// Position (in steps) at which `next_step` fires, swing included.
    next_trigger: f64,
    /// Absolute index of the next piano-roll tick to process.
    next_tick: u64,
    /// Per channel: index of the next note to consider in the plan's note list.
    note_cursor: Vec<usize>,
    /// Offline renders stop the transport when this step is reached (voices ring out).
    stop_at_step: Option<u64>,
    /// Count-in requested for the next start, in steps.
    pending_count_in: u32,
    /// Count-in of the running start: (length, steps played so far). The plan waits
    /// until it is over; only the metronome sounds.
    count_in: Option<(f64, f64)>,
    /// Channels whose audio clip already under way has to start in the coming block
    /// (after a [`EngineCommand::PlayFrom`], or a plan that changed it).
    catch_up: [bool; MAX_CHANNELS],
    /// The transport started since the last [`Engine::take_started`].
    started: bool,
    /// Frames from rendering a block until it is heard (see
    /// [`Engine::set_output_latency`]).
    output_latency: u32,
    commands: Consumer<EngineCommand>,
    events: Producer<EngineEvent>,
    garbage: Producer<Garbage>,
    /// Live MIDI input (its producer lives on the MIDI driver's thread).
    midi: Consumer<MidiEvent>,
    /// Plan channel receiving live MIDI.
    midi_target: Option<usize>,
    /// Keys currently held from MIDI, to release them when the target changes.
    held: [bool; 128],
    /// Effect instances per mixer track and slot.
    fx: Vec<[Option<Box<EffectUnit>>; FX_SLOTS]>,
    /// Master limiter (always on, last in the chain).
    limiter: EffectUnit,
    /// Installed plugin voices by channel (capacity [`MAX_PLUGINS`], never grows).
    plugins: Vec<(ChannelId, Box<PluginVoice>)>,
    /// Installed effect plugins by mixer slot (`track * FX_SLOTS + slot`; capacity
    /// [`MAX_FX_PLUGINS`], never grows).
    fx_plugins: Vec<(usize, Box<PluginVoice>)>,
    /// Current wet level of every slot, gliding to the plan's [`PlanTrack::wet`].
    wet: [[f32; FX_SLOTS]; MIXER_TRACKS],
    /// A slot's input, kept while its effect runs, to mix the two.
    dry: [Vec<f32>; 2],
    /// Per mixer track, the left and right signal of the current block.
    bus: Vec<[Vec<f32>; 2]>,
    /// Built-in voice triggers of the current block, in frame order.
    triggers: Vec<Trigger>,
    /// Delays that line up the mixer tracks.
    alignment: Alignment,
    /// Frames until the delay buffers have run dry, `0` when no plugin has latency.
    delaying: usize,
    /// Per mixer track, input that is due after the current block.
    ahead: Vec<Ahead>,
    /// Per mixer track, its recent signal for late sidechain keys.
    history: Vec<History>,
    /// The metronome's recent signal, to delay it like everything else.
    clicks: History,
}

/// The UI-side end of the engine queues.
#[derive(Debug)]
pub struct EngineHandle {
    commands: Producer<EngineCommand>,
    events: Consumer<EngineEvent>,
    garbage: Consumer<Garbage>,
    sample_rate: f32,
    midi: Option<Producer<MidiEvent>>,
    /// Plugin voices the engine gave back, waiting for [`EngineHandle::take_retired_plugins`].
    retired_plugins: Vec<PluginVoice>,
}

impl EngineHandle {
    /// Sends a command. Returns it back if the queue is full.
    pub fn send(&mut self, cmd: EngineCommand) -> Result<(), EngineCommand> {
        self.collect_garbage();
        self.commands
            .push(cmd)
            .map_err(|rtrb::PushError::Full(c)| c)
    }

    /// Drains pending events into `f`.
    pub fn drain_events(&mut self, mut f: impl FnMut(EngineEvent)) {
        while let Ok(e) = self.events.pop() {
            f(e);
        }
        self.collect_garbage();
    }

    /// Takes the producer end of the live-MIDI queue (once). Push parsed MIDI into it from
    /// the MIDI driver thread; the engine reads it at the start of every block.
    pub fn take_midi_input(&mut self) -> Option<Producer<MidiEvent>> {
        self.midi.take()
    }

    /// Sample rate of the engine this handle drives.
    pub fn sample_rate(&self) -> f32 {
        self.sample_rate
    }

    /// Frees plans and effects the audio thread has retired. Plugin voices are kept for
    /// [`EngineHandle::take_retired_plugins`] so their processors can be deactivated.
    pub fn collect_garbage(&mut self) {
        while let Ok(old) = self.garbage.pop() {
            match old {
                Garbage::Plugin(voice) => self.retired_plugins.push(*voice),
                other => drop(other),
            }
        }
    }

    /// Plugin voices the engine no longer uses (replaced, removed or rejected). Hand each
    /// processor back to its `HostedPlugin` to deactivate it.
    pub fn take_retired_plugins(&mut self) -> Vec<PluginVoice> {
        self.collect_garbage();
        std::mem::take(&mut self.retired_plugins)
    }
}

/// Tracks which effect kinds the engine has instances for, and builds the
/// [`EngineCommand::SetEffect`] commands a new plan needs. Send them before the plan.
#[derive(Debug, Default, Clone)]
pub struct FxSync {
    sent: [[Option<EffectParams>; FX_SLOTS]; MIXER_TRACKS],
}

impl FxSync {
    /// Commands creating or clearing effect units whose kind differs from what was sent.
    /// Allocates the units: call on the UI thread.
    pub fn commands(&mut self, plan: &RenderPlan, sample_rate: f32) -> Vec<EngineCommand> {
        let mut out = Vec::new();
        for (t, track) in plan.mixer.tracks.iter().enumerate() {
            for (slot, want) in track.effects.iter().enumerate() {
                let have = &mut self.sent[t][slot];
                let same = match (&*have, want) {
                    (Some(a), Some(b)) => a.same_kind(b),
                    (None, None) => true,
                    _ => false,
                };
                if !same {
                    out.push(EngineCommand::SetEffect {
                        track: t,
                        slot,
                        unit: want.map(|p| Box::new(EffectUnit::new(p, sample_rate))),
                    });
                    *have = *want;
                }
            }
        }
        out
    }
}

/// Replaces the plugin voice stored under `key` in `list` (capacity-bound, never grows)
/// with `voice`. The replaced voice, and `voice` itself when the list is full, go back to
/// the UI thread as garbage. Real-time safe.
fn install<K: PartialEq>(
    list: &mut Vec<(K, Box<PluginVoice>)>,
    garbage: &mut Producer<Garbage>,
    key: K,
    voice: Option<Box<PluginVoice>>,
) {
    let old = list
        .iter()
        .position(|(k, _)| *k == key)
        .map(|i| list.swap_remove(i).1);
    let rejected = match voice {
        Some(v) if list.len() < list.capacity() => {
            list.push((key, v));
            None
        }
        other => other,
    };
    for g in old.into_iter().chain(rejected) {
        if let Err(rtrb::PushError::Full(g)) = garbage.push(Garbage::Plugin(g)) {
            std::mem::forget(g);
        }
    }
}

fn swing_offset(step: u64, swing: f32) -> f64 {
    if step % 2 == 1 {
        f64::from(swing.clamp(0.0, 1.0)) * 0.5
    } else {
        0.0
    }
}

impl Engine {
    /// Creates an engine and its handle. Allocates; call before the stream starts.
    pub fn new(sample_rate: f32) -> (Self, EngineHandle) {
        let (cmd_tx, cmd_rx) = RingBuffer::new(COMMAND_CAPACITY);
        let (ev_tx, ev_rx) = RingBuffer::new(EVENT_CAPACITY);
        let (gb_tx, gb_rx) = RingBuffer::new(GARBAGE_CAPACITY);
        let (midi_tx, midi_rx) = RingBuffer::new(MIDI_CAPACITY);
        let mut voices = Vec::with_capacity(MAX_CHANNELS);
        voices.resize(MAX_CHANNELS, Voice::Silent);
        let engine = Self {
            sample_rate,
            plan: Box::default(),
            voices,
            metronome: false,
            click: Click::new(sample_rate),
            preview: SamplerVoice::default(),
            samples_per_step: (sample_rate * 0.125) as u32,
            playing: false,
            position: 0.0,
            next_step: 0,
            next_trigger: 0.0,
            next_tick: 0,
            note_cursor: vec![0; MAX_CHANNELS],
            stop_at_step: None,
            pending_count_in: 0,
            count_in: None,
            catch_up: [false; MAX_CHANNELS],
            started: false,
            output_latency: 0,
            commands: cmd_rx,
            events: ev_tx,
            garbage: gb_tx,
            midi: midi_rx,
            midi_target: None,
            held: [false; 128],
            fx: (0..MIXER_TRACKS)
                .map(|_| std::array::from_fn(|_| None))
                .collect(),
            limiter: EffectUnit::new(EffectParams::Limiter { ceiling_db: -0.3 }, sample_rate),
            plugins: Vec::with_capacity(MAX_PLUGINS),
            fx_plugins: Vec::with_capacity(MAX_FX_PLUGINS),
            wet: [[1.0; FX_SLOTS]; MIXER_TRACKS],
            dry: [vec![0.0; MAX_BLOCK], vec![0.0; MAX_BLOCK]],
            bus: (0..MIXER_TRACKS)
                .map(|_| [vec![0.0; MAX_BLOCK], vec![0.0; MAX_BLOCK]])
                .collect(),
            triggers: Vec::with_capacity(MAX_TRIGGERS),
            alignment: Alignment::default(),
            delaying: 0,
            ahead: (0..MIXER_TRACKS).map(|_| Ahead::new()).collect(),
            history: (0..MIXER_TRACKS).map(|_| History::new()).collect(),
            clicks: History::new(),
        };
        (
            engine,
            EngineHandle {
                commands: cmd_tx,
                events: ev_rx,
                garbage: gb_rx,
                sample_rate,
                midi: Some(midi_tx),
                retired_plugins: Vec::new(),
            },
        )
    }

    fn release_held(&mut self) {
        if let Some(p) = self
            .midi_target
            .and_then(|t| plugin_of(&mut self.plugins, &self.plan, t))
        {
            for (key, held) in self.held.iter_mut().enumerate() {
                if *held {
                    p.release(0, key as u8);
                    *held = false;
                }
            }
        } else if let Some(v) = self.midi_target.and_then(|t| self.voices.get_mut(t)) {
            for (key, held) in self.held.iter_mut().enumerate() {
                if *held {
                    v.release(key as u8);
                    *held = false;
                }
            }
        }
    }

    fn push_midi_note(&mut self, key: u8, velocity: u8) {
        let late = f64::from(self.output_latency) + self.latency() as f64;
        let _ = self.events.push(EngineEvent::MidiNote {
            key,
            velocity,
            steps: (self.position - late * self.steps_per_sample()).max(0.0),
            playing: self.playing,
        });
    }

    fn handle_midi(&mut self) {
        while let Ok(e) = self.midi.pop() {
            match e {
                MidiEvent::AllNotesOff => self.release_held(),
                MidiEvent::NoteOn { key, velocity } => {
                    let key = key.min(127);
                    let velocity = velocity.clamp(1, 127);
                    let vel = f32::from(velocity) / 127.0;
                    if let Some(p) = self
                        .midi_target
                        .and_then(|t| plugin_of(&mut self.plugins, &self.plan, t))
                    {
                        p.hold(0, key, vel);
                        self.held[usize::from(key)] = true;
                        self.push_midi_note(key, velocity);
                    } else if let Some(v) = self.midi_target.and_then(|t| self.voices.get_mut(t)) {
                        v.hold(key, vel);
                        self.held[usize::from(key)] = true;
                        self.push_midi_note(key, velocity);
                    }
                }
                MidiEvent::NoteOff { key } => {
                    let key = key.min(127);
                    if let Some(p) = self
                        .midi_target
                        .and_then(|t| plugin_of(&mut self.plugins, &self.plan, t))
                    {
                        p.release(0, key);
                        self.push_midi_note(key, 0);
                    } else if let Some(v) = self.midi_target.and_then(|t| self.voices.get_mut(t)) {
                        v.release(key);
                        self.push_midi_note(key, 0);
                    }
                    self.held[usize::from(key)] = false;
                }
            }
        }
    }

    /// Pushes the plan's mixer parameters into the live effect units (no allocation).
    fn apply_mixer_params(&mut self) {
        for (units, track) in self.fx.iter_mut().zip(&self.plan.mixer.tracks) {
            for (unit, params) in units.iter_mut().zip(&track.effects) {
                if let (Some(u), Some(p)) = (unit, params) {
                    u.set_params(*p);
                }
            }
        }
        self.limiter.set_params(EffectParams::Limiter {
            ceiling_db: self.plan.mixer.limiter_ceiling_db,
        });
    }

    /// Runs one mixer track's effect chain over a block, in place. A built-in slot plays
    /// only when its unit matches the plan's effect kind (they can briefly differ while a
    /// swap is in flight); a plugin slot plays when the plan says it holds a plugin and
    /// one is installed.
    ///
    /// A slot that is switched off is skipped; one that is partly mixed, or being switched,
    /// blends its output with its input.
    ///
    /// `lower` holds the buses of the tracks before this one (already mixed), where a
    /// slot's sidechain key is read from.
    ///
    /// A plugin slot with latency delays the signal by the same amount however it is
    /// mixed, so switching it does not move the track in time.
    fn run_chain(
        &mut self,
        track: usize,
        left: &mut [f32],
        right: &mut [f32],
        lower: &[[Vec<f32>; 2]],
    ) {
        let plan = &self.plan.mixer.tracks[track];
        let frames = left.len().min(right.len()).min(MAX_BLOCK);
        let max_step = 1.0 / (WET_RAMP_SECONDS * self.sample_rate).max(1.0);
        // How late the signal is at the slot being run.
        let mut late = self.alignment.input[track];
        for slot in 0..FX_SLOTS {
            if !plan.plugins[slot] && plan.effects[slot].is_none() {
                continue;
            }
            let (from, target) = (self.wet[track][slot], plan.wet[slot]);
            let mut plugin = None;
            if plan.plugins[slot] {
                let key = track * FX_SLOTS + slot;
                plugin = self
                    .fx_plugins
                    .iter_mut()
                    .find(|(k, _)| *k == key)
                    .map(|(_, p)| p);
            }
            let latency = plugin.as_ref().map_or(0, |p| p.latency());
            late += latency;
            if from == 0.0 && target == 0.0 {
                if let Some(p) = plugin {
                    p.delay_dry(&mut left[..frames], &mut right[..frames]);
                }
                continue;
            }
            let blend = from < 1.0 || target < 1.0;
            if blend || latency > 0 {
                let [dl, dr] = &mut self.dry;
                let (dl, dr) = (&mut dl[..frames], &mut dr[..frames]);
                dl.copy_from_slice(&left[..frames]);
                dr.copy_from_slice(&right[..frames]);
                if let Some(p) = &mut plugin {
                    p.delay_dry(dl, dr);
                }
            }
            if let Some(p) = plugin {
                p.process_effect(left, right);
            } else if let (Some(u), Some(p)) = (&mut self.fx[track][slot], &plan.effects[slot])
                && u.params().same_kind(p)
            {
                let key = plan.keys[slot].map(usize::from);
                let key_delay = key.map_or(0, |k| late.saturating_sub(self.alignment.output[k]));
                if let (Some(k), 1..) = (key, key_delay) {
                    let history = &self.history[k];
                    for (i, (l, r)) in left.iter_mut().zip(right.iter_mut()).enumerate() {
                        let (kl, kr) = history.read(frames, i, key_delay);
                        (*l, *r) = u.process_keyed(*l, *r, kl, kr);
                    }
                } else if let Some([kl, kr]) = key.and_then(|k| lower.get(k)) {
                    let frames = left.iter_mut().zip(right.iter_mut()).zip(kl.iter().zip(kr));
                    for ((l, r), (kl, kr)) in frames {
                        (*l, *r) = u.process_keyed(*l, *r, *kl, *kr);
                    }
                } else {
                    for (l, r) in left.iter_mut().zip(right.iter_mut()) {
                        (*l, *r) = u.process(*l, *r);
                    }
                }
            }
            if blend {
                let mut wet = from;
                for i in 0..frames {
                    wet += (target - wet).clamp(-max_step, max_step);
                    let (dl, dr) = (self.dry[0][i], self.dry[1][i]);
                    left[i] = dl + (left[i] - dl) * wet;
                    right[i] = dr + (right[i] - dr) * wet;
                }
                self.wet[track][slot] = wet;
            }
        }
    }

    /// Whether the transport is running.
    pub fn is_playing(&self) -> bool {
        self.playing
    }

    /// Whether the transport started since the last call. It starts with the first frame
    /// of the [`Engine::process`] call before this one.
    pub fn take_started(&mut self) -> bool {
        std::mem::take(&mut self.started)
    }

    /// How many frames late the output is because of the plugins' latency.
    pub fn latency(&self) -> usize {
        self.alignment.output[0]
    }

    /// Sets how many frames pass between rendering a block and hearing it, so live MIDI
    /// notes are reported where the player heard them.
    pub fn set_output_latency(&mut self, frames: u32) {
        self.output_latency = frames;
    }

    fn steps_per_sample(&self) -> f64 {
        f64::from(self.plan.bpm.max(1.0)) / 60.0 * 4.0 / f64::from(self.sample_rate.max(1.0))
    }

    /// Works out the delays for the current plan and plugins.
    fn align(&mut self) {
        let mut instruments = [0; MIXER_TRACKS];
        for ch in &self.plan.channels {
            if let PlanVoice::Plugin(id) = ch.voice
                && let Some((_, p)) = self.plugins.iter().find(|(c, _)| *c == id)
            {
                let t = usize::from(ch.insert).min(MIXER_TRACKS - 1);
                instruments[t] = instruments[t].max(p.latency());
            }
        }
        let mut slots = [0; MIXER_TRACKS * FX_SLOTS];
        for (key, p) in &self.fx_plugins {
            let (track, slot) = (key / FX_SLOTS, key % FX_SLOTS);
            if track < MIXER_TRACKS && self.plan.mixer.tracks[track].plugins[slot] {
                slots[*key] = p.latency();
            }
        }
        self.alignment = Alignment::new(&self.plan.mixer, instruments, &slots);
        if self.alignment.any() {
            self.delaying = MAX_LATENCY + MAX_BLOCK;
        }
    }

    /// Where the song is, for plugins.
    fn transport(&self) -> Transport {
        let local = self.position % f64::from(self.plan.length.max(1));
        Transport {
            playing: self.playing && self.count_in.is_none(),
            tempo: f64::from(self.plan.bpm.max(1.0)),
            beats_per_bar: self.plan.beats_per_bar.max(1),
            beat_unit: 16 / self.plan.steps_per_beat.clamp(1, 16),
            beats: (f64::from(self.plan.origin) + local) / 4.0,
        }
    }

    /// Starts the transport `at` steps into the plan.
    fn start(&mut self, at: f64) {
        let at = at.max(0.0);
        self.playing = true;
        self.position = at;
        self.next_step = at.ceil() as u64;
        self.next_trigger = self.next_step as f64 + swing_offset(self.next_step, self.plan.swing);
        self.next_tick = (at * f64::from(TICKS_PER_STEP)).ceil() as u64;
        self.seek_notes();
        self.catch_up = [at > 0.0; MAX_CHANNELS];
        self.started = true;
        let count = std::mem::take(&mut self.pending_count_in);
        self.count_in = (count > 0).then_some((f64::from(count), 0.0));
    }

    /// Exact length of a tick in frames (`samples_per_step` is rounded down, which would
    /// leave a gap after a long clip).
    fn samples_per_tick(&self) -> f64 {
        f64::from(self.sample_rate.max(1.0)) * 15.0
            / (f64::from(self.plan.bpm.max(1.0)) * f64::from(TICKS_PER_STEP))
    }

    /// Starts the audio clips that are already under way on the channels marked in
    /// `catch_up`, from the matching point of their file, on `frame`.
    fn catch_up_clips(&mut self, frame: u32) {
        let samples_per_tick = self.samples_per_tick();
        let now = self.local_tick();
        for (c, ch) in self.plan.channels.iter().enumerate() {
            if !std::mem::take(&mut self.catch_up[c.min(MAX_CHANNELS - 1)]) {
                continue;
            }
            if let Some(k) = clip_at(ch, now)
                && self.triggers.len() < self.triggers.capacity()
            {
                let n = ch.notes[k];
                let (start, end) = (f64::from(n.start), f64::from(n.start + n.length));
                self.triggers.push(Trigger {
                    frame,
                    channel: c as u16,
                    key: n.key,
                    velocity: n.velocity,
                    gate: ((end - now) * samples_per_tick) as u32,
                    note: k as u32,
                    offset: ((now - start) * samples_per_tick) as u32,
                });
            }
        }
        self.catch_up = [false; MAX_CHANNELS];
    }

    /// Position inside the current pass of the plan, in ticks.
    fn local_tick(&self) -> f64 {
        (self.position * f64::from(TICKS_PER_STEP)) % self.length_ticks() as f64
    }

    /// After a swap from `old`, played up to step `at` of its current pass, moves the
    /// transport to the same place of the song in the new plan. Returns `false` if the new
    /// plan does not cover it (a loop region elsewhere): the transport goes to its start.
    fn follow_song(&mut self, old: &RenderPlan, at: f64) -> bool {
        if old.length == self.plan.length && old.origin == self.plan.origin {
            return true;
        }
        let song = f64::from(old.origin) + at;
        let from = f64::from(self.plan.origin);
        let covered = old.origin == self.plan.origin
            || (from..from + f64::from(self.plan.length.max(1))).contains(&song);
        if !covered {
            (self.position, self.next_step, self.next_tick) = (0.0, 0, 0);
            return false;
        }
        // Whole steps, so the triggers still to come keep their distance.
        let passes = (self.position - at).round() as i64;
        let back = passes + i64::from(self.plan.origin) - i64::from(old.origin);
        self.position = (self.position - back as f64).max(0.0);
        self.next_step = self.next_step.saturating_add_signed(-back);
        self.next_tick = self
            .next_tick
            .saturating_add_signed(-back * i64::from(TICKS_PER_STEP));
        true
    }

    /// Matches the audio clips sounding under the `old` plan at tick `was_at` with the
    /// current plan: their voices follow them to their new channels, and those that ended,
    /// began or changed are stopped or marked in `catch_up`.
    fn keep_clips(&mut self, old: &RenderPlan, was_at: f64, jumped: bool) {
        let now = self.local_tick();
        let same_tempo = old.bpm == self.plan.bpm && !jumped;
        let mut was: [Option<Sounding>; MAX_CHANNELS] =
            std::array::from_fn(|i| Sounding::at(old, i, was_at));
        let mut had_clips: [bool; MAX_CHANNELS] =
            std::array::from_fn(|i| old.channels.get(i).is_some_and(|c| !c.clips.is_empty()));
        let mut kept = [false; MAX_CHANNELS];
        for i in 0..self.plan.channels.len().min(MAX_CHANNELS) {
            let Some(is) = Sounding::at(&self.plan, i, now) else {
                continue;
            };
            let from = (0..MAX_CHANNELS)
                .find(|&k| !kept[k] && was[k].as_ref().is_some_and(|w| w.same_audio(&is)));
            if let Some(from) = from {
                self.voices.swap(from, i);
                was.swap(from, i);
                had_clips.swap(from, i);
                kept[i] = true;
            }
            let unchanged = same_tempo && was[i].as_ref().is_some_and(|w| w.same_shape(&is));
            self.catch_up[i] = !(kept[i] && unchanged);
        }
        for (i, voice) in self.voices.iter_mut().enumerate() {
            if had_clips[i]
                && !kept[i]
                && let Voice::Sampler(s) = voice
            {
                s.stop();
            }
        }
    }

    /// Swaps the plan, keeping the transport at the same place of the song and audio
    /// clips running: one the new plan does not change plays on, and any other starts,
    /// moves or stops as the new plan says.
    fn set_plan(&mut self, plan: Box<RenderPlan>) {
        let old = std::mem::replace(&mut self.plan, plan);
        let was_at = self.position % f64::from(old.length.max(1));
        let jumped = !self.follow_song(&old, was_at);
        self.next_trigger = self.next_step as f64 + swing_offset(self.next_step, self.plan.swing);
        self.level_new_slots(&old.mixer);
        self.apply_mixer_params();
        if self.playing {
            self.keep_clips(&old, was_at * f64::from(TICKS_PER_STEP), jumped);
        }
        for (voice, ch) in self.voices.iter_mut().zip(&self.plan.channels) {
            voice.match_kind(&ch.voice, self.sample_rate);
        }
        self.seek_notes();
        // Cannot fail: the caller checked `is_full` and we are the only producer.
        if let Err(rtrb::PushError::Full(old)) = self.garbage.push(Garbage::Plan(old)) {
            std::mem::forget(old);
        }
    }

    /// Slots that just got an effect start at their wet level instead of gliding to it.
    fn level_new_slots(&mut self, old: &PlanMixer) {
        let tracks = old.tracks.iter().zip(&self.plan.mixer.tracks);
        for (wet, (old, new)) in self.wet.iter_mut().zip(tracks) {
            for (slot, w) in wet.iter_mut().enumerate() {
                if old.effects[slot].is_none() && !old.plugins[slot] {
                    *w = new.wet[slot];
                }
            }
        }
    }

    fn swap_fx_plugins(&mut self, track: usize, a: usize, b: usize) {
        if track >= MIXER_TRACKS || a >= FX_SLOTS || b >= FX_SLOTS {
            return;
        }
        let (a, b) = (track * FX_SLOTS + a, track * FX_SLOTS + b);
        for (key, _) in &mut self.fx_plugins {
            if *key == a {
                *key = b;
            } else if *key == b {
                *key = a;
            }
        }
    }

    fn handle_commands(&mut self) {
        // Only take a plan when there is room to send the old one back: dropping it
        // here would free memory on the audio thread.
        while !self.garbage.is_full() {
            let Ok(cmd) = self.commands.pop() else { break };
            match cmd {
                EngineCommand::Play => self.start(0.0),
                EngineCommand::PlayFrom(at) => self.start(at),
                EngineCommand::CountIn(steps) => self.pending_count_in = steps,
                EngineCommand::Stop => {
                    self.playing = false;
                    self.count_in = None;
                    // Notes ring out, but audio clips (whole songs, takes) stop with the
                    // transport.
                    for (voice, ch) in self.voices.iter_mut().zip(&self.plan.channels) {
                        if !ch.clips.is_empty()
                            && let Voice::Sampler(s) = voice
                        {
                            s.stop();
                        }
                    }
                }
                EngineCommand::SetMetronome(on) => self.metronome = on,
                EngineCommand::SetPlan(plan) => self.set_plan(plan),
                EngineCommand::Audition {
                    channel,
                    key,
                    velocity,
                } => {
                    if let Some(p) = plugin_of(&mut self.plugins, &self.plan, channel) {
                        p.trigger(0, key, velocity, self.samples_per_step);
                    } else if let Some(v) = self.voices.get_mut(channel) {
                        v.trigger(key, velocity, self.samples_per_step);
                    }
                }
                EngineCommand::SetMidiTarget(target) => {
                    if target != self.midi_target {
                        self.release_held();
                        self.midi_target = target;
                    }
                }
                EngineCommand::SetEffect { track, slot, unit } => {
                    if let Some(s) = self.fx.get_mut(track).and_then(|t| t.get_mut(slot)) {
                        let old = std::mem::replace(s, unit);
                        if let Some(old) = old
                            && let Err(rtrb::PushError::Full(g)) =
                                self.garbage.push(Garbage::Effect(old))
                        {
                            std::mem::forget(g);
                        }
                    } else if let Some(unit) = unit
                        && let Err(rtrb::PushError::Full(g)) =
                            self.garbage.push(Garbage::Effect(unit))
                    {
                        std::mem::forget(g);
                    }
                    self.apply_mixer_params();
                }
                EngineCommand::SetPlugin { channel, voice } => {
                    install(&mut self.plugins, &mut self.garbage, channel, voice);
                }
                EngineCommand::SetFxPlugin { track, slot, voice } => {
                    // Out-of-range slots get a key no plan slot uses: the voice is
                    // installed but never runs, and comes back when replaced.
                    let key = if track < MIXER_TRACKS && slot < FX_SLOTS {
                        track * FX_SLOTS + slot
                    } else {
                        usize::MAX
                    };
                    install(&mut self.fx_plugins, &mut self.garbage, key, voice);
                }
                EngineCommand::SwapFxPlugins { track, a, b } => {
                    self.swap_fx_plugins(track, a, b);
                }
                EngineCommand::Preview(sample) => {
                    let play = sample.is_some();
                    self.preview.stop();
                    self.preview.set_sample(sample);
                    if play {
                        self.preview.trigger(1.0);
                    }
                }
            }
        }
    }

    fn trigger_step(&mut self, step: u64, frame: u32) {
        let len = u64::from(self.plan.length.max(1));
        // Synth notes from steps last just under one step.
        let gate = self
            .samples_per_step
            .saturating_sub(self.samples_per_step / 8);
        let idx = (step % len) as usize;
        let per_beat = u64::from(self.plan.steps_per_beat.max(1));
        if self.metronome && step.is_multiple_of(per_beat) {
            let beat = step / per_beat;
            let accent = beat.is_multiple_of(u64::from(self.plan.beats_per_bar.max(1)));
            if self.triggers.len() < self.triggers.capacity() {
                self.triggers.push(Trigger {
                    frame,
                    channel: CLICK_CHANNEL,
                    key: u8::from(accent),
                    velocity: 1.0,
                    gate: 0,
                    note: 0,
                    offset: 0,
                });
            }
        }
        for (c, ch) in self.plan.channels.iter().enumerate() {
            if let Some(&vel) = ch.steps.get(idx)
                && vel > 0.0
            {
                schedule(
                    &mut self.plugins,
                    &mut self.triggers,
                    &self.plan,
                    Trigger {
                        frame,
                        channel: c as u16,
                        key: STEP_KEY,
                        velocity: vel,
                        gate,
                        note: 0,
                        offset: 0,
                    },
                );
            }
        }
    }

    /// Pattern length in ticks.
    fn length_ticks(&self) -> u64 {
        u64::from(self.plan.length.max(1)) * u64::from(TICKS_PER_STEP)
    }

    /// Points every note cursor at the first note not yet played in the current loop
    /// pass (after a plan swap). Allocation-free.
    fn seek_notes(&mut self) {
        let local = (self.next_tick % self.length_ticks()) as u32;
        for (cursor, ch) in self.note_cursor.iter_mut().zip(&self.plan.channels) {
            *cursor = ch.notes.partition_point(|n| n.start < local);
        }
    }

    /// Triggers the piano-roll notes that start on absolute tick `tick`.
    fn process_tick(&mut self, tick: u64, frame: u32) {
        let local = (tick % self.length_ticks()) as u32;
        if local == 0 {
            self.note_cursor.fill(0);
        }
        let samples_per_tick = self.samples_per_tick();
        for ((c, ch), cursor) in self
            .plan
            .channels
            .iter()
            .enumerate()
            .zip(self.note_cursor.iter_mut())
        {
            while let Some(n) = ch.notes.get(*cursor) {
                if n.start > local {
                    break;
                }
                if n.start == local {
                    let gate = (f64::from(n.length) * samples_per_tick).round() as u32;
                    schedule(
                        &mut self.plugins,
                        &mut self.triggers,
                        &self.plan,
                        Trigger {
                            frame,
                            channel: c as u16,
                            key: n.key,
                            velocity: n.velocity,
                            gate: gate.max(1),
                            note: *cursor as u32,
                            offset: 0,
                        },
                    );
                }
                *cursor += 1;
            }
        }
    }

    /// Renders one block into `left` and `right` (equal lengths). Real-time safe.
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        self.handle_commands();
        self.align();
        self.handle_midi();
        let frames = left.len().min(right.len());
        let steps_per_sample = self.steps_per_sample();
        self.samples_per_step = (1.0 / steps_per_sample.max(1e-9)).min(f64::from(u32::MAX)) as u32;
        let mut peaks = [[0.0f32; 2]; MIXER_TRACKS];
        let mut start = 0;
        while start < frames {
            let end = (start + MAX_BLOCK).min(frames);
            self.process_block(
                &mut left[start..end],
                &mut right[start..end],
                steps_per_sample,
                &mut peaks,
            );
            start = end;
        }
        // Events are best-effort: if the UI is not draining, drop them rather than block.
        let _ = self.events.push(EngineEvent::Position {
            playing: self.playing,
            steps: self.position - self.count_in.map_or(0.0, |(len, at)| len - at),
        });
        let _ = self.events.push(EngineEvent::Meter {
            left: peaks[0][0],
            right: peaks[0][1],
        });
        let _ = self.events.push(EngineEvent::TrackMeters(peaks));
    }

    /// Sets automated channel and mixer gains for the current position (once per block).
    fn apply_automation(&mut self) {
        let tick = (self.position * f64::from(TICKS_PER_STEP)) % self.length_ticks() as f64;
        let plan = &mut *self.plan;
        for lane in &plan.automation {
            let (l, r) = lane.gains(tick);
            match lane.target {
                LaneTarget::Channel(i) => {
                    if let Some(c) = plan.channels.get_mut(i) {
                        (c.gain_l, c.gain_r) = (l, r);
                    }
                }
                LaneTarget::Mixer(t) => {
                    if let Some(m) = plan.mixer.tracks.get_mut(t) {
                        (m.gain_l, m.gain_r) = (l, r);
                    }
                }
            }
        }
        for param in &plan.params {
            let value = param.value(tick);
            let voice = match param.owner {
                ParamOwner::Channel(id) => self
                    .plugins
                    .iter_mut()
                    .find(|(c, _)| *c == id)
                    .map(|(_, v)| v),
                ParamOwner::Slot(key) => self
                    .fx_plugins
                    .iter_mut()
                    .find(|(k, _)| *k == key)
                    .map(|(_, v)| v),
            };
            if let Some(v) = voice {
                v.set_param(param.param, value);
            }
        }
    }

    /// Advances the transport over `frames` frames, collecting the notes that start in
    /// them: built-in voices get [`Trigger`]s, plugin voices get their events directly.
    fn schedule_block(&mut self, frames: usize, steps_per_sample: f64) {
        self.triggers.clear();
        let per_beat = u64::from(self.plan.steps_per_beat.max(1));
        // Clips are only marked between blocks.
        let mut catch_up = self.catch_up.contains(&true);
        for i in 0..frames {
            if !self.playing {
                break;
            }
            let frame = i as u32;
            if let Some((len, at)) = self.count_in {
                // One click per beat; the plan does not move yet.
                if at.fract() < steps_per_sample && (at as u64).is_multiple_of(per_beat) && at < len
                {
                    let beat = at as u64 / per_beat;
                    let accent = beat.is_multiple_of(u64::from(self.plan.beats_per_bar.max(1)));
                    if self.triggers.len() < self.triggers.capacity() {
                        self.triggers.push(Trigger {
                            frame,
                            channel: CLICK_CHANNEL,
                            key: u8::from(accent),
                            velocity: 1.0,
                            gate: 0,
                            note: 0,
                            offset: 0,
                        });
                    }
                }
                let at = at + steps_per_sample;
                self.count_in = (at < len).then_some((len, at));
                continue;
            }
            if std::mem::take(&mut catch_up) {
                self.catch_up_clips(frame);
            }
            while self.playing && self.position >= self.next_trigger {
                if self.stop_at_step.is_some_and(|stop| self.next_step >= stop) {
                    self.playing = false;
                    break;
                }
                self.trigger_step(self.next_step, frame);
                self.next_step += 1;
                self.next_trigger =
                    self.next_step as f64 + swing_offset(self.next_step, self.plan.swing);
            }
            let ticks = self.position * f64::from(TICKS_PER_STEP);
            while self.playing && ticks >= self.next_tick as f64 {
                self.process_tick(self.next_tick, frame);
                self.next_tick += 1;
            }
            self.position += steps_per_sample;
        }
    }

    /// Renders at most [`MAX_BLOCK`] frames: schedule, run plugins, then mix frame by
    /// frame. Track peaks are accumulated into `peaks` (`[0]` = master output).
    #[allow(clippy::too_many_lines)] // schedule, plugins, mix: one real-time pass
    fn process_block(
        &mut self,
        left: &mut [f32],
        right: &mut [f32],
        steps_per_sample: f64,
        peaks: &mut [[f32; 2]; MIXER_TRACKS],
    ) {
        let frames = left.len().min(right.len());
        if self.playing && !(self.plan.automation.is_empty() && self.plan.params.is_empty()) {
            self.apply_automation();
        }
        let transport = self.transport();
        for p in self.plugins.iter_mut().map(|(_, p)| p) {
            p.set_transport(&transport);
        }
        for p in self.fx_plugins.iter_mut().map(|(_, p)| p) {
            p.set_transport(&transport);
        }
        self.schedule_block(frames, steps_per_sample);
        for (_, p) in &mut self.plugins {
            p.render(frames);
        }
        let has_fx: [bool; MIXER_TRACKS] = std::array::from_fn(|t| {
            let track = &self.plan.mixer.tracks[t];
            track.effects.iter().any(Option::is_some) || track.plugins.iter().any(|p| *p)
        });
        // Taken out of `self` (no allocation) so the chains can borrow the engine.
        let mut bus = std::mem::take(&mut self.bus);
        let mut ahead = std::mem::take(&mut self.ahead);
        let delaying = self.delaying > 0;
        self.delaying = self.delaying.saturating_sub(frames);
        let align = self.alignment;
        for ([l, r], ahead) in bus.iter_mut().zip(&mut ahead) {
            let (l, r) = (&mut l[..frames], &mut r[..frames]);
            if delaying {
                ahead.take(l, r);
            } else {
                l.fill(0.0);
                r.fill(0.0);
            }
        }
        // With delays in use, any track may still have signal waiting.
        let mut heard = [delaying; MIXER_TRACKS];
        let mut next = 0;
        let samples_per_tick = self.samples_per_tick();
        // `i` indexes the triggers, the plugin outputs and every bus at once.
        #[allow(clippy::needless_range_loop)]
        for i in 0..frames {
            while let Some(t) = self.triggers.get(next)
                && t.frame as usize <= i
            {
                if t.channel == CLICK_CHANNEL {
                    self.click.trigger(t.key != 0);
                } else if let Some(v) = self.voices.get_mut(usize::from(t.channel)) {
                    let ch = self.plan.channels.get(usize::from(t.channel));
                    let clip = ch.and_then(|c| c.clips.get(t.note as usize).copied());
                    match (clip, &mut *v) {
                        (Some(clip), Voice::Sampler(s)) => {
                            s.trigger_clip(
                                t.velocity,
                                clip.offset as usize + t.offset as usize,
                                t.gate,
                            );
                            let frames = |ticks: u32| (f64::from(ticks) * samples_per_tick) as u32;
                            s.set_fade(nomus_dsp::ClipEnvelope {
                                elapsed: frames(clip.into).saturating_add(t.offset),
                                total: frames(clip.total),
                                fade_in: frames(clip.fade_in),
                                fade_out: frames(clip.fade_out),
                            });
                        }
                        _ => v.trigger(t.key, t.velocity, t.gate),
                    }
                }
                next += 1;
            }
            for (voice, ch) in self.voices.iter_mut().zip(&self.plan.channels) {
                let ((vl, vr), late) = if let PlanVoice::Plugin(id) = ch.voice {
                    self.plugins
                        .iter()
                        .find(|(c, _)| *c == id)
                        .map_or(((0.0, 0.0), 0), |(_, p)| (p.frame(i), p.latency()))
                } else {
                    (voice.next_frame(), 0)
                };
                if vl == 0.0 && vr == 0.0 {
                    continue;
                }
                let t = usize::from(ch.insert).min(MIXER_TRACKS - 1);
                heard[t] = true;
                let delay = align.input[t].saturating_sub(late);
                let v = (vl * ch.gain_l, vr * ch.gain_r);
                if delay == 0 {
                    bus[t][0][i] += v.0;
                    bus[t][1][i] += v.1;
                } else {
                    ahead[t].add(&mut bus[t], frames, i, delay, v);
                }
            }
        }
        // Inserts in order: sends and sidechain keys only reach forward, so every bus a
        // track feeds is still unmixed and every key it reads is final.
        for t in 1..MIXER_TRACKS {
            if !has_fx[t] && !heard[t] {
                continue;
            }
            let (lower, upper) = bus.split_at_mut(t);
            let Some(([il, ir], higher)) = upper.split_first_mut() else {
                break;
            };
            let (il, ir) = (&mut il[..frames], &mut ir[..frames]);
            self.run_chain(t, il, ir, lower);
            if delaying {
                self.history[t].write(il, ir);
            }
            let late = align.output[t];
            let track = self.plan.mixer.tracks[t];
            let (gl, gr) = (track.gain_l, track.gain_r);
            let delay = align.input[0].saturating_sub(late);
            for i in 0..frames {
                let (ol, or) = (il[i] * gl, ir[i] * gr);
                peaks[t][0] = peaks[t][0].max(ol.abs());
                peaks[t][1] = peaks[t][1].max(or.abs());
            }
            ahead[0].add_block(&mut lower[0], delay, [il, ir], (gl, gr));
            for (to, level) in track.sends.iter().flatten() {
                let to = usize::from(*to);
                let Some(bus) = to.checked_sub(t + 1).and_then(|j| higher.get_mut(j)) else {
                    continue;
                };
                let (gl, gr) = (track.gain_l * level, track.gain_r * level);
                if gl == 0.0 && gr == 0.0 {
                    continue;
                }
                heard[to] = true;
                let delay = align.input[to].saturating_sub(late);
                ahead[to].add_block(bus, delay, [il, ir], (gl, gr));
            }
        }
        let [ml, mr] = &mut bus[0];
        let (ml, mr) = (&mut ml[..frames], &mut mr[..frames]);
        self.run_chain(0, ml, mr, &[]);
        let master = self.plan.mixer.tracks[0];
        for i in 0..frames {
            let mut c = self.click.next_sample();
            if delaying {
                self.clicks.write(&[c], &[c]);
                c = self.clicks.read(1, 0, align.output[0]).0;
            }
            let (pl, pr) = self.preview.next_frame();
            let (l, r) = self.limiter.process(
                (ml[i] * master.gain_l + c + pl) * MASTER_GAIN,
                (mr[i] * master.gain_r + c + pr) * MASTER_GAIN,
            );
            peaks[0][0] = peaks[0][0].max(l.abs());
            peaks[0][1] = peaks[0][1].max(r.abs());
            left[i] = l;
            right[i] = r;
        }
        self.bus = bus;
        self.ahead = ahead;
    }
}

/// Renders `frames` frames of `plan` from the start, in blocks of `block` frames, using
/// the same engine code path as live playback. Returns (left, right).
pub fn render_offline(
    plan: RenderPlan,
    sample_rate: f32,
    frames: usize,
    block: usize,
) -> (Vec<f32>, Vec<f32>) {
    render(plan, sample_rate, frames, block, None)
}

/// Like [`render_offline`], but stops triggering once `steps` steps have played, so the
/// rest of the render holds only ringing voices (an export's release tail).
pub fn render_offline_steps(
    plan: RenderPlan,
    sample_rate: f32,
    frames: usize,
    block: usize,
    steps: u64,
) -> (Vec<f32>, Vec<f32>) {
    render(plan, sample_rate, frames, block, Some(steps))
}

/// Creates fresh plugin instances for offline renders (export) and takes them back.
pub trait OfflinePlugins {
    /// One new, activated voice for each plugin channel of `plan` that can be rendered.
    fn voices(&mut self, plan: &RenderPlan, sample_rate: f32) -> Vec<(ChannelId, PluginVoice)>;
    /// Takes back a voice after the render (deactivate its instance).
    fn retire(&mut self, voice: PluginVoice);
    /// One new, activated instance for each effect-plugin slot of `plan` that can be
    /// rendered, as (mixer track, slot, plugin). None by default.
    fn effects(&mut self, plan: &RenderPlan, sample_rate: f32) -> Vec<(usize, usize, PluginVoice)> {
        let _ = (plan, sample_rate);
        Vec::new()
    }
}

/// [`OfflinePlugins`] for renders without plugins: plugin channels stay silent.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoPlugins;

impl OfflinePlugins for NoPlugins {
    fn voices(&mut self, _: &RenderPlan, _: f32) -> Vec<(ChannelId, PluginVoice)> {
        Vec::new()
    }

    fn retire(&mut self, _: PluginVoice) {}
}

/// Like [`render_offline_steps`] (or [`render_offline`] when `steps` is `None`), with
/// plugin channels rendered by voices from `plugins`.
pub fn render_offline_with(
    plan: RenderPlan,
    sample_rate: f32,
    frames: usize,
    block: usize,
    steps: Option<u64>,
    plugins: &mut dyn OfflinePlugins,
) -> (Vec<f32>, Vec<f32>) {
    let voices = plugins.voices(&plan, sample_rate);
    let effects = plugins.effects(&plan, sample_rate);
    let (mut engine, mut handle) = Engine::new(sample_rate);
    engine.stop_at_step = steps;
    let mut slots = Vec::with_capacity(effects.len());
    for (track, slot, voice) in effects {
        slots.push((track, slot));
        if let Err(EngineCommand::SetFxPlugin {
            voice: Some(voice), ..
        }) = handle.send(EngineCommand::SetFxPlugin {
            track,
            slot,
            voice: Some(Box::new(voice)),
        }) {
            plugins.retire(*voice);
        }
    }
    let mut channels = Vec::with_capacity(voices.len());
    for (channel, voice) in voices {
        channels.push(channel);
        if let Err(EngineCommand::SetPlugin {
            voice: Some(voice), ..
        }) = handle.send(EngineCommand::SetPlugin {
            channel,
            voice: Some(Box::new(voice)),
        }) {
            plugins.retire(*voice);
        }
    }
    let out = render_with(&mut engine, &mut handle, plan, sample_rate, frames, block);
    for channel in channels {
        let _ = handle.send(EngineCommand::SetPlugin {
            channel,
            voice: None,
        });
        // Let the engine take the command and return the voice.
        engine.process(&mut [], &mut []);
        for v in handle.take_retired_plugins() {
            plugins.retire(v);
        }
    }
    for (track, slot) in slots {
        let _ = handle.send(EngineCommand::SetFxPlugin {
            track,
            slot,
            voice: None,
        });
        engine.process(&mut [], &mut []);
        for v in handle.take_retired_plugins() {
            plugins.retire(v);
        }
    }
    out
}

fn render(
    plan: RenderPlan,
    sample_rate: f32,
    frames: usize,
    block: usize,
    stop_at_step: Option<u64>,
) -> (Vec<f32>, Vec<f32>) {
    let (mut engine, mut handle) = Engine::new(sample_rate);
    engine.stop_at_step = stop_at_step;
    render_with(&mut engine, &mut handle, plan, sample_rate, frames, block)
}

fn render_with(
    engine: &mut Engine,
    handle: &mut EngineHandle,
    plan: RenderPlan,
    sample_rate: f32,
    frames: usize,
    block: usize,
) -> (Vec<f32>, Vec<f32>) {
    for cmd in FxSync::default().commands(&plan, sample_rate) {
        let _ = handle.send(cmd);
    }
    let _ = handle.send(EngineCommand::SetPlan(Box::new(plan)));
    // Take the plan before the start, to know how late the plugins make the output: that
    // much is rendered on top and cut from the front.
    engine.process(&mut [], &mut []);
    let late = engine.latency();
    let _ = handle.send(EngineCommand::Play);
    let mut left = vec![0.0; frames + late];
    let mut right = vec![0.0; frames + late];
    let block = block.max(1);
    let _ftz = crate::DenormalGuard::new();
    for (l, r) in left.chunks_mut(block).zip(right.chunks_mut(block)) {
        engine.process(l, r);
        handle.drain_events(|_| {});
    }
    left.drain(..late);
    right.drain(..late);
    (left, right)
}
