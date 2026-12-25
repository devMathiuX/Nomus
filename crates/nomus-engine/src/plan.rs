//! The immutable render plan compiled from the project model.

use std::sync::Arc;

use nomus_core::{
    ChannelId, Effect, FX_SLOTS, Instrument, MAX_SENDS, MIXER_INSERTS, PatternId, Project,
    SynthParams, TICKS_PER_STEP, Waveform,
};
use nomus_dsp::{DrumKind, EffectParams, OscSettings, SampleData, SynthSettings, Wave};

/// Mixer tracks in a plan: index 0 is the master, `1..=MIXER_INSERTS` the inserts.
pub const MIXER_TRACKS: usize = MIXER_INSERTS as usize + 1;

/// One mixer track, ready to render.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlanTrack {
    /// Left gain (volume × balance, zero when muted or not soloed).
    pub gain_l: f32,
    /// Right gain.
    pub gain_r: f32,
    /// Built-in effect slots (times already converted to seconds).
    pub effects: [Option<EffectParams>; FX_SLOTS],
    /// Slots holding a CLAP effect plugin (their `effects` entry is `None`). The engine
    /// runs the plugin installed with [`crate::EngineCommand::SetFxPlugin`].
    pub plugins: [bool; FX_SLOTS],
    /// How much of each slot's effect is heard, `0.0` (switched off) `..=1.0`.
    pub wet: [f32; FX_SLOTS],
    /// Sidechain key of each slot: a lower-numbered insert whose signal (after its
    /// effects, before its fader) drives that slot's compressor.
    pub keys: [Option<u8>; FX_SLOTS],
    /// Post-fader sends: (destination insert, level). Destinations are always higher
    /// than this track, so the engine can mix inserts in order.
    pub sends: [Option<(u8, f32)>; MAX_SENDS],
}

impl Default for PlanTrack {
    fn default() -> Self {
        Self {
            gain_l: 1.0,
            gain_r: 1.0,
            effects: [None; FX_SLOTS],
            plugins: [false; FX_SLOTS],
            wet: [1.0; FX_SLOTS],
            keys: [None; FX_SLOTS],
            sends: [None; MAX_SENDS],
        }
    }
}

/// The mixer part of a plan.
#[derive(Debug, Clone, PartialEq)]
pub struct PlanMixer {
    /// Tracks: master first, then inserts.
    pub tracks: [PlanTrack; MIXER_TRACKS],
    /// Master limiter ceiling, dBFS.
    pub limiter_ceiling_db: f32,
}

impl Default for PlanMixer {
    fn default() -> Self {
        Self {
            tracks: [PlanTrack::default(); MIXER_TRACKS],
            limiter_ceiling_db: -0.3,
        }
    }
}

/// Converts a stored effect to DSP parameters at `bpm` (`None` for a plugin, which has no
/// built-in parameters).
pub fn effect_params(e: &Effect, bpm: f32) -> Option<EffectParams> {
    Some(match *e {
        Effect::Eq3 {
            low_db,
            mid_db,
            high_db,
        } => EffectParams::Eq3 {
            low_db,
            mid_db,
            high_db,
        },
        Effect::Compressor {
            threshold_db,
            ratio,
            attack,
            release,
            makeup_db,
            ..
        } => EffectParams::Compressor {
            threshold_db,
            ratio,
            attack,
            release,
            makeup_db,
        },
        Effect::Delay {
            beats,
            feedback,
            mix,
        } => EffectParams::Delay {
            time: beats * 60.0 / bpm.max(1.0),
            feedback,
            mix,
        },
        Effect::Reverb { size, damping, mix } => EffectParams::Reverb { size, damping, mix },
        Effect::Plugin { .. } => return None,
    })
}

/// Compiles the Playlist's automation clips for the plan range `from..to` (song ticks).
/// Values set before `from` carry into the range.
fn song_automation(project: &Project, from: u64, to: u64) -> Vec<PlanLane> {
    use nomus_core::{AutomationTarget, ClipSource};
    /// One parameter's points in song ticks: (target, is pan, (tick, value)).
    type Curve = (LaneTarget, bool, Vec<(u64, f32)>);
    let mut curves: Vec<Curve> = Vec::new();
    for clip in project
        .playlist
        .clips
        .iter()
        .filter(|c| project.playlist.clip_audible(c))
    {
        let ClipSource::Automation { target, points } = &clip.source else {
            continue;
        };
        let start = clip.start_tick();
        if start >= to {
            continue;
        }
        let (lane, is_pan) = match *target {
            AutomationTarget::ChannelVolume(id) | AutomationTarget::ChannelPan(id) => {
                let Some(i) = project
                    .channels
                    .iter()
                    .take(MAX_CHANNELS)
                    .position(|c| c.id == id)
                else {
                    continue;
                };
                (
                    LaneTarget::Channel(i),
                    matches!(target, AutomationTarget::ChannelPan(_)),
                )
            }
            AutomationTarget::MixerVolume(t) if t <= MIXER_INSERTS => {
                (LaneTarget::Mixer(usize::from(t)), false)
            }
            AutomationTarget::MixerVolume(_) | AutomationTarget::PluginParam { .. } => continue,
        };
        let len = clip.length_ticks();
        let pts = points
            .iter()
            .filter(|p| u64::from(p.tick) < len)
            .map(|p| (start + u64::from(p.tick), target.value(p.normalized())));
        if let Some(c) = curves.iter_mut().find(|c| c.0 == lane && c.1 == is_pan) {
            c.2.extend(pts);
        } else {
            curves.push((lane, is_pan, pts.collect()));
        }
    }
    let mut lanes: Vec<PlanLane> = Vec::new();
    for (target, is_pan, pts) in curves {
        let plan_pts = window(pts, from, to);
        if plan_pts.is_empty() {
            continue;
        }
        let lane = if let Some(l) = lanes.iter_mut().find(|l| l.target == target) {
            l
        } else {
            let (base_volume, base_pan, audible) = match target {
                LaneTarget::Channel(i) => {
                    let ch = &project.channels[i];
                    (ch.volume, ch.pan, project.is_audible(ch))
                }
                LaneTarget::Mixer(t) => {
                    let t = t as u8;
                    project.mixer.track(t).map_or((1.0, 0.0, true), |m| {
                        (m.volume, m.pan, project.mixer.is_audible(t))
                    })
                }
            };
            lanes.push(PlanLane {
                target,
                volume: Vec::new(),
                pan: Vec::new(),
                base_volume,
                base_pan,
                audible,
            });
            lanes.last_mut().expect("just pushed")
        };
        if is_pan {
            lane.pan = plan_pts;
        } else {
            lane.volume = plan_pts;
        }
    }
    lanes
}

/// Song-tick points, cut to `from..to` and moved to plan ticks. The value the song has
/// at `from` becomes a point at tick 0.
fn window(mut pts: Vec<(u64, f32)>, from: u64, to: u64) -> Vec<(u32, f32)> {
    pts.sort_by_key(|p| p.0);
    let mut out = Vec::new();
    let before = pts.partition_point(|p| p.0 <= from);
    if before > 0 {
        let (t0, v0) = pts[before - 1];
        let v = pts.get(before).map_or(v0, |&(t1, v1)| {
            let f = (from - t0) as f32 / (t1 - t0).max(1) as f32;
            v0 + (v1 - v0) * f
        });
        out.push((0, v));
    }
    out.extend(
        pts[before..]
            .iter()
            .take_while(|p| p.0 < to)
            .map(|&(t, v)| ((t - from) as u32, v)),
    );
    out
}

/// Compiles the Playlist's plugin-parameter automation for the plan range `from..to`.
fn song_params(project: &Project, from: u64, to: u64) -> Vec<PlanParam> {
    use nomus_core::{AutomationTarget, ClipSource, PluginOwner};
    type Curve = ((ParamOwner, u32), Vec<(u64, f32)>);
    let mut curves: Vec<Curve> = Vec::new();
    for clip in project
        .playlist
        .clips
        .iter()
        .filter(|c| project.playlist.clip_audible(c))
    {
        let ClipSource::Automation {
            target: AutomationTarget::PluginParam { owner, param },
            points,
        } = &clip.source
        else {
            continue;
        };
        let start = clip.start_tick();
        if start >= to {
            continue;
        }
        let owner = match *owner {
            PluginOwner::Channel(id) => ParamOwner::Channel(id),
            PluginOwner::Slot { track, slot }
                if track <= MIXER_INSERTS && usize::from(slot) < FX_SLOTS =>
            {
                ParamOwner::Slot(usize::from(track) * FX_SLOTS + usize::from(slot))
            }
            PluginOwner::Slot { .. } => continue,
        };
        let len = clip.length_ticks();
        let pts = points
            .iter()
            .filter(|p| u64::from(p.tick) < len)
            .map(|p| (start + u64::from(p.tick), p.normalized()));
        let key = (owner, *param);
        if let Some(c) = curves.iter_mut().find(|c| c.0 == key) {
            c.1.extend(pts);
        } else {
            curves.push((key, pts.collect()));
        }
    }
    curves
        .into_iter()
        .filter_map(|((owner, param), pts)| {
            let points = window(pts, from, to);
            (!points.is_empty()).then_some(PlanParam {
                owner,
                param,
                points,
            })
        })
        .collect()
}

fn pan_gains(volume: f32, pan: f32) -> (f32, f32) {
    let angle = (pan.clamp(-1.0, 1.0) + 1.0) * std::f32::consts::FRAC_PI_4;
    (
        volume * angle.cos() * std::f32::consts::SQRT_2,
        volume * angle.sin() * std::f32::consts::SQRT_2,
    )
}

/// Compiles the project mixer.
fn plan_mixer(project: &Project) -> PlanMixer {
    let mut m = PlanMixer {
        limiter_ceiling_db: project.mixer.limiter_ceiling_db,
        ..PlanMixer::default()
    };
    let audible = project.mixer.audibility();
    for (i, out) in m.tracks.iter_mut().enumerate() {
        let index = i as u8;
        let Some(t) = project.mixer.track(index) else {
            continue;
        };
        let volume = if audible.get(i).copied().unwrap_or(false) {
            t.volume
        } else {
            0.0
        };
        (out.gain_l, out.gain_r) = pan_gains(volume, t.pan);
        for (slot, e) in t.effects.iter().enumerate() {
            out.effects[slot] = e.as_ref().and_then(|e| effect_params(e, project.bpm));
            out.plugins[slot] = e.as_ref().is_some_and(Effect::is_plugin);
            out.wet[slot] = if t.slot_active(slot) {
                t.slots[slot].mix
            } else if e.is_some() {
                0.0
            } else {
                1.0
            };
            // Keys must already be mixed when this track runs: lower inserts only.
            out.keys[slot] = match e {
                Some(Effect::Compressor {
                    sidechain: Some(k), ..
                }) if index > 0 && (1..index).contains(k) => Some(*k),
                _ => None,
            };
        }
        if index > 0 {
            let valid = t
                .sends
                .iter()
                .filter(|s| s.to > index && s.to <= MIXER_INSERTS && s.level > 0.0);
            for (slot, s) in out.sends.iter_mut().zip(valid) {
                *slot = Some((s.to, s.level));
            }
        }
    }
    m
}

/// Maximum number of channels the engine renders (voices are preallocated for this many).
pub const MAX_CHANNELS: usize = 128;

/// What sound source a plan channel uses.
#[derive(Debug, Clone, PartialEq)]
pub enum PlanVoice {
    /// Built-in drum synth.
    Drum(DrumKind),
    /// Built-in subtractive synth (the step sequencer plays C5, MIDI 72).
    Synth(SynthSettings),
    /// Built-in one-shot sampler; `None` while the file is missing or failed to load.
    Sampler(Option<Arc<SampleData>>),
    /// An external plugin instrument, rendered by the plugin voice the UI installed for
    /// this channel with `EngineCommand::SetPlugin` (silent until one is installed).
    Plugin(ChannelId),
    /// Produces no sound.
    Silent,
}

/// One piano-roll note, ready to render.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlanNote {
    /// Start tick within the pattern.
    pub start: u32,
    /// Length in ticks.
    pub length: u32,
    /// MIDI key.
    pub key: u8,
    /// Velocity `0.0..=1.0`.
    pub velocity: f32,
}

/// One channel, ready to render.
#[derive(Debug, Clone, PartialEq)]
pub struct PlanChannel {
    /// Sound source.
    pub voice: PlanVoice,
    /// Left gain (volume × pan law, zero when muted or not soloed).
    pub gain_l: f32,
    /// Right gain.
    pub gain_r: f32,
    /// Per-step velocity, `0.0` for off steps; length = plan `length`.
    pub steps: Vec<f32>,
    /// Piano-roll notes starting inside the pattern, sorted by start tick.
    pub notes: Vec<PlanNote>,
    /// Mixer track the channel feeds (`0` = master).
    pub insert: u8,
    /// Audio clips only (empty for everything else): what each note plays, one entry per
    /// note. A note's length gates its clip, so a clip stops at its right edge.
    pub clips: Vec<PlanClip>,
}

/// One audio clip on a channel: where it starts in its file and its fades, in ticks, as
/// the engine needs them to shape the sound.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PlanClip {
    /// The sample starts this many frames in (the clip is trimmed, or began before the
    /// plan does).
    pub offset: u32,
    /// How far into the clip its note starts (the clip began before the plan does).
    pub into: u32,
    /// The whole clip's length.
    pub total: u32,
    /// Fade-in length.
    pub fade_in: u32,
    /// Fade-out length.
    pub fade_out: u32,
}

/// Everything the audio thread needs, precomputed off-thread.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderPlan {
    /// Tempo in BPM.
    pub bpm: f32,
    /// Swing `0.0..=1.0`: odd sixteenths are delayed by up to half a step.
    pub swing: f32,
    /// Pattern length in steps.
    pub length: u16,
    /// Beats per bar (time-signature numerator), for the metronome accent.
    pub beats_per_bar: u8,
    /// Steps in one beat: 4 for x/4, 2 for x/8.
    pub steps_per_beat: u8,
    /// Song step where the plan starts (`0` for a pattern).
    pub origin: u32,
    /// Channels in rack order (at most [`MAX_CHANNELS`]).
    pub channels: Vec<PlanChannel>,
    /// Mixer inserts, master and limiter.
    pub mixer: PlanMixer,
    /// Automated gains (song mode), applied by the engine as the transport moves.
    pub automation: Vec<PlanLane>,
    /// Automated plugin parameters (song mode).
    pub params: Vec<PlanParam>,
}

/// Which plugin a [`PlanParam`] drives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamOwner {
    /// The plugin instrument of a channel.
    Channel(ChannelId),
    /// The effect plugin of mixer slot `track * FX_SLOTS + slot`.
    Slot(usize),
}

/// One automated plugin parameter: points are `(tick in the plan, normalized value
/// 0.0..=1.0)`, sorted by tick. The engine maps values onto the parameter's range.
#[derive(Debug, Clone, PartialEq)]
pub struct PlanParam {
    /// The plugin.
    pub owner: ParamOwner,
    /// CLAP parameter id.
    pub param: u32,
    /// The curve (never empty).
    pub points: Vec<(u32, f32)>,
}

impl PlanParam {
    /// The normalized value at `tick` (the first point's value before it). Allocation-free.
    pub fn value(&self, tick: f64) -> f32 {
        let first = self.points.first().map_or(0.0, |p| p.1);
        curve_value(&self.points, tick, first)
    }
}

/// What an automation lane drives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaneTarget {
    /// The gains of plan channel `n`.
    Channel(usize),
    /// The gains of mixer track `n` (`0` = master).
    Mixer(usize),
}

/// Automated volume and/or pan of one channel or mixer track. Points are
/// `(tick in the plan, parameter value)`, sorted by tick; an empty list leaves that
/// parameter at its base value.
#[derive(Debug, Clone, PartialEq)]
pub struct PlanLane {
    /// Channel or mixer track.
    pub target: LaneTarget,
    /// Volume points (`0.0..=1.25`).
    pub volume: Vec<(u32, f32)>,
    /// Pan points (`-1.0..=1.0`).
    pub pan: Vec<(u32, f32)>,
    /// Volume when not automated or before the first point.
    pub base_volume: f32,
    /// Pan when not automated or before the first point.
    pub base_pan: f32,
    /// `false` when muted (or not soloed): the gains stay zero.
    pub audible: bool,
}

impl PlanLane {
    /// Left and right gain at `tick`. Allocation-free.
    pub fn gains(&self, tick: f64) -> (f32, f32) {
        if !self.audible {
            return (0.0, 0.0);
        }
        pan_gains(
            curve_value(&self.volume, tick, self.base_volume),
            curve_value(&self.pan, tick, self.base_pan),
        )
    }
}

/// Linear interpolation over `points`; `base` before the first point, the last value
/// after the last one.
fn curve_value(points: &[(u32, f32)], tick: f64, base: f32) -> f32 {
    let i = points.partition_point(|p| f64::from(p.0) <= tick);
    if i == 0 {
        return base;
    }
    let (t0, v0) = points[i - 1];
    let Some(&(t1, v1)) = points.get(i) else {
        return v0;
    };
    let span = f64::from(t1 - t0).max(1.0);
    let f = ((tick - f64::from(t0)) / span).clamp(0.0, 1.0) as f32;
    v0 + (v1 - v0) * f
}

impl Default for RenderPlan {
    fn default() -> Self {
        Self {
            bpm: 120.0,
            swing: 0.0,
            length: 16,
            beats_per_bar: 4,
            steps_per_beat: 4,
            origin: 0,
            channels: Vec::new(),
            mixer: PlanMixer::default(),
            automation: Vec::new(),
            params: Vec::new(),
        }
    }
}

/// Converts model synth parameters into DSP settings.
pub fn synth_settings(p: &SynthParams) -> SynthSettings {
    let wave = |w: Waveform| match w {
        Waveform::Saw => Wave::Saw,
        Waveform::Square => Wave::Square,
        Waveform::Triangle => Wave::Triangle,
        Waveform::Sine => Wave::Sine,
    };
    let osc = |o: &nomus_core::Oscillator| OscSettings {
        wave: wave(o.wave),
        octave: o.octave,
        detune: o.detune,
        level: o.level,
    };
    SynthSettings {
        osc1: osc(&p.osc1),
        osc2: osc(&p.osc2),
        cutoff: p.cutoff,
        resonance: p.resonance,
        attack: p.attack,
        decay: p.decay,
        sustain: p.sustain,
        release: p.release,
    }
}

impl RenderPlan {
    /// Mixer tracks that receive at least one audible channel, ascending. `0` stands for
    /// channels routed straight to the master. Inserts that are muted (or silenced by a
    /// solo elsewhere) are left out.
    pub fn stem_tracks(&self) -> Vec<u8> {
        let mut used = [false; MIXER_TRACKS];
        for ch in &self.channels {
            let t = usize::from(ch.insert).min(MIXER_TRACKS - 1);
            let track = &self.mixer.tracks[t];
            let audible = t == 0 || track.gain_l != 0.0 || track.gain_r != 0.0;
            if audible && (ch.gain_l != 0.0 || ch.gain_r != 0.0) {
                used[t] = true;
            }
        }
        (0..MIXER_TRACKS as u8)
            .filter(|&t| used[usize::from(t)])
            .collect()
    }

    /// A copy that plays only the channels routed to mixer track `track` (`0`: straight
    /// to the master). Insert effects and faders still apply, and so do the master chain
    /// and limiter, so stems sum to the mix unless the master bus compresses.
    #[must_use]
    pub fn stem(&self, track: u8) -> Self {
        let mut plan = self.clone();
        for ch in &mut plan.channels {
            if ch.insert.min(MIXER_TRACKS as u8 - 1) != track {
                ch.gain_l = 0.0;
                ch.gain_r = 0.0;
            }
        }
        let channels = &plan.channels;
        plan.automation.retain(|lane| match lane.target {
            LaneTarget::Channel(i) => channels
                .get(i)
                .is_some_and(|c| c.insert.min(MIXER_TRACKS as u8 - 1) == track),
            LaneTarget::Mixer(_) => true,
        });
        plan
    }
}

impl RenderPlan {
    /// Compiles `pattern` of `project` into a plan, with sampler channels silent.
    /// Unknown patterns give an empty plan.
    pub fn compile(project: &Project, pattern: PatternId) -> Self {
        Self::compile_with(project, pattern, &|_| None)
    }

    /// Like [`compile`](Self::compile), resolving sampler paths with `samples`.
    ///
    /// The caller must keep every returned sample alive itself (e.g. in a cache) so the
    /// audio thread never drops the last reference.
    pub fn compile_with(
        project: &Project,
        pattern: PatternId,
        samples: &dyn Fn(&str) -> Option<Arc<SampleData>>,
    ) -> Self {
        let Some(pat) = project.pattern(pattern) else {
            return Self {
                bpm: project.bpm,
                swing: project.swing,
                ..Self::default()
            };
        };
        let channels = project
            .channels
            .iter()
            .take(MAX_CHANNELS)
            .map(|ch| {
                let (voice, gain_l, gain_r) = channel_base(project, ch, samples);
                let steps = (0..pat.length)
                    .map(|i| {
                        let s = pat.step(ch.id, i);
                        if s.on {
                            f32::from(s.velocity) / 127.0
                        } else {
                            0.0
                        }
                    })
                    .collect();
                let end = u32::from(pat.length) * TICKS_PER_STEP;
                let notes = pat
                    .notes(ch.id)
                    .iter()
                    .filter(|n| n.start < end)
                    .map(|n| PlanNote {
                        start: n.start,
                        length: n.length.max(1),
                        key: n.key,
                        velocity: f32::from(n.velocity) / 127.0,
                    })
                    .collect();
                PlanChannel {
                    voice,
                    gain_l,
                    gain_r,
                    steps,
                    notes,
                    insert: ch.insert.min(MIXER_INSERTS),
                    clips: Vec::new(),
                }
            })
            .collect();
        Self {
            bpm: project.bpm,
            swing: project.swing,
            length: pat.length,
            beats_per_bar: project.time_signature.numerator.max(1),
            steps_per_beat: project.time_signature.steps_per_beat() as u8,
            origin: 0,
            channels,
            mixer: plan_mixer(project),
            automation: Vec::new(),
            params: Vec::new(),
        }
    }
}

/// Voice and pan-law gains of a project channel.
fn channel_base(
    project: &Project,
    ch: &nomus_core::Channel,
    samples: &dyn Fn(&str) -> Option<Arc<SampleData>>,
) -> (PlanVoice, f32, f32) {
    let voice = match &ch.instrument {
        Instrument::Drum(nomus_core::DrumVoice::Kick) => PlanVoice::Drum(DrumKind::Kick),
        Instrument::Drum(nomus_core::DrumVoice::Snare) => PlanVoice::Drum(DrumKind::Snare),
        Instrument::Drum(nomus_core::DrumVoice::Hat) => PlanVoice::Drum(DrumKind::Hat),
        Instrument::Synth(p) => PlanVoice::Synth(synth_settings(p)),
        Instrument::Sampler { path } => PlanVoice::Sampler(samples(path)),
        Instrument::Plugin { .. } => PlanVoice::Plugin(ch.id),
    };
    let gain = if project.is_audible(ch) {
        ch.volume
    } else {
        0.0
    };
    // Constant-power pan law, unity at centre.
    let (l, r) = pan_gains(gain, ch.pan);
    (voice, l, r)
}

/// Key of an audio clip's note (unused by the sampler, kept for readability).
const STEP_KEY_CLIP: u8 = 60;

/// A channel that plays audio clips one after the other: same Playlist track, file and
/// gain.
struct ClipLane<'a> {
    channel: usize,
    track: u16,
    gain: i16,
    path: &'a str,
    /// First free song tick.
    end: u64,
}

/// Longest song the engine plays, in steps (the plan length is a `u16`).
pub const MAX_SONG_STEPS: u32 = u16::MAX as u32;

impl RenderPlan {
    /// Compiles the Playlist into one flat plan: every pattern clip is unrolled into the
    /// channels' step and note lists, and audio clips become extra one-shot
    /// sampler channels (clips of one file that follow each other on a track share one). The plan covers the loop region if one is set, otherwise the
    /// whole song, so the engine plays a song exactly like a (long) pattern.
    ///
    /// Overlapping clips on the same channel merge (louder step wins). Notes are cut at
    /// their clip's end. Audio clips play from the clip start to its right edge.
    pub fn compile_song(
        project: &Project,
        samples: &dyn Fn(&str) -> Option<Arc<SampleData>>,
    ) -> Self {
        let range = project
            .playlist
            .loop_region
            .unwrap_or((0, project.song_length()));
        Self::compile_song_range(project, range, samples)
    }

    /// Like [`RenderPlan::compile_song`], for the steps `from..to` of the Playlist (for
    /// example from the song position marker, or past the song end while recording).
    /// Audio clips that start before `from` play from the matching point of their file.
    #[allow(clippy::too_many_lines)] // one pass over the clips, one arm per clip kind
    pub fn compile_song_range(
        project: &Project,
        (from, to): (u32, u32),
        samples: &dyn Fn(&str) -> Option<Arc<SampleData>>,
    ) -> Self {
        let to = to.min(from.saturating_add(MAX_SONG_STEPS)).max(from + 1);
        let len = to - from;
        let tick = |step: u32| u64::from(step) * u64::from(TICKS_PER_STEP);
        let mut channels: Vec<PlanChannel> = project
            .channels
            .iter()
            .take(MAX_CHANNELS)
            .map(|ch| {
                let (voice, gain_l, gain_r) = channel_base(project, ch, samples);
                PlanChannel {
                    voice,
                    gain_l,
                    gain_r,
                    steps: vec![0.0; len as usize],
                    notes: Vec::new(),
                    insert: ch.insert.min(MIXER_INSERTS),
                    clips: Vec::new(),
                }
            })
            .collect();
        let mut lanes: Vec<ClipLane> = Vec::new();
        for clip in &project.playlist.clips {
            if clip.end() <= from || clip.start >= to || !project.playlist.clip_audible(clip) {
                continue;
            }
            match &clip.source {
                nomus_core::ClipSource::Pattern(id) => {
                    let Some(pat) = project.pattern(*id) else {
                        continue;
                    };
                    let plen = u32::from(pat.length.max(1));
                    for (ch, out) in project.channels.iter().zip(channels.iter_mut()) {
                        if let Some(row) = pat.row(ch.id) {
                            for s in clip.start.max(from)..clip.end().min(to) {
                                let st =
                                    row.steps[((s - clip.start + clip.offset) % plen) as usize];
                                if st.on {
                                    let v = f32::from(st.velocity) / 127.0;
                                    let slot = &mut out.steps[(s - from) as usize];
                                    *slot = slot.max(v);
                                }
                            }
                        }
                        let notes = pat.notes(ch.id);
                        if notes.is_empty() {
                            continue;
                        }
                        let clip_end = tick(clip.end()).min(tick(to));
                        let clip_start = tick(clip.start);
                        // A clip that starts `offset` steps into its pattern: the first
                        // pass begins before the clip and its early notes are skipped.
                        let mut pass = i64::from(clip.start) - i64::from(clip.offset % plen);
                        while pass < i64::from(clip.end()) && pass < i64::from(to) {
                            for n in notes.iter().filter(|n| n.start < plen * TICKS_PER_STEP) {
                                let Ok(start) = u64::try_from(
                                    pass * i64::from(TICKS_PER_STEP) + i64::from(n.start),
                                ) else {
                                    continue;
                                };
                                if start < tick(from) || start < clip_start || start >= clip_end {
                                    continue;
                                }
                                let end = (start + u64::from(n.length)).min(clip_end);
                                out.notes.push(PlanNote {
                                    start: (start - tick(from)) as u32,
                                    length: (end - start).max(1) as u32,
                                    key: n.key,
                                    velocity: f32::from(n.velocity) / 127.0,
                                });
                            }
                            pass += i64::from(plen);
                        }
                    }
                }
                nomus_core::ClipSource::Automation { .. } => {}
                nomus_core::ClipSource::Audio { path } => {
                    let start = clip.start_tick().max(tick(from));
                    let end = clip.end_tick().min(tick(to));
                    if end <= start {
                        continue;
                    }
                    let into = start - clip.start_tick();
                    let sample = samples(path);
                    // Frames of the file before the plan starts: the clip's own offset
                    // into the file plus what already played of the clip.
                    let offset = sample.as_ref().map_or(0, |s| {
                        let steps = (into + clip.offset_ticks()) as f64 / f64::from(TICKS_PER_STEP);
                        let seconds = steps * 15.0 / f64::from(project.bpm.max(1.0));
                        (seconds * f64::from(s.sample_rate)) as u32
                    });
                    let note = PlanNote {
                        start: (start - tick(from)) as u32,
                        length: (end - start) as u32,
                        key: STEP_KEY_CLIP,
                        velocity: 1.0,
                    };
                    let part = PlanClip {
                        offset,
                        into: into as u32,
                        total: clip.length_ticks() as u32,
                        fade_in: clip.fade_in,
                        fade_out: clip.fade_out,
                    };
                    // The pieces of a cut-up clip follow each other, so they share one
                    // channel: a song can hold far more pieces than channels.
                    if let Some(lane) = lanes.iter_mut().find(|l| {
                        l.end <= start
                            && l.track == clip.track
                            && l.gain == clip.gain
                            && l.path == path
                    }) {
                        lane.end = end;
                        let ch = &mut channels[lane.channel];
                        ch.notes.push(note);
                        ch.clips.push(part);
                        continue;
                    }
                    if channels.len() >= MAX_CHANNELS {
                        continue;
                    }
                    lanes.push(ClipLane {
                        channel: channels.len(),
                        track: clip.track,
                        gain: clip.gain,
                        path,
                        end,
                    });
                    let gain = clip.gain_linear();
                    channels.push(PlanChannel {
                        voice: PlanVoice::Sampler(sample),
                        gain_l: gain,
                        gain_r: gain,
                        steps: vec![0.0; len as usize],
                        notes: vec![note],
                        insert: project.playlist.track(clip.track).insert.min(MIXER_INSERTS),
                        clips: vec![part],
                    });
                }
            }
        }
        for ch in &mut channels {
            ch.notes.sort_by_key(|n| (n.start, n.key));
        }
        Self {
            bpm: project.bpm,
            swing: project.swing,
            length: len as u16,
            beats_per_bar: project.time_signature.numerator.max(1),
            steps_per_beat: project.time_signature.steps_per_beat() as u8,
            origin: from,
            channels,
            mixer: plan_mixer(project),
            automation: song_automation(project, tick(from), tick(to)),
            params: song_params(project, tick(from), tick(to)),
        }
    }
}
