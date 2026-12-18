//! The immutable render plan compiled from the project model.

use std::sync::Arc;

use nomus_core::{
    ChannelId, Effect, FX_SLOTS, Instrument, MIXER_INSERTS, PatternId, Project, SynthParams,
    TICKS_PER_STEP, Waveform,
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
    /// Effect slots (times already converted to seconds).
    pub effects: [Option<EffectParams>; FX_SLOTS],
}

impl Default for PlanTrack {
    fn default() -> Self {
        Self {
            gain_l: 1.0,
            gain_r: 1.0,
            effects: [None; FX_SLOTS],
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

/// Converts a stored effect to DSP parameters at `bpm`.
pub fn effect_params(e: &Effect, bpm: f32) -> EffectParams {
    match *e {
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
    }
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
    for (i, out) in m.tracks.iter_mut().enumerate() {
        let index = i as u8;
        let Some(t) = project.mixer.track(index) else {
            continue;
        };
        let volume = if project.mixer.is_audible(index) {
            t.volume
        } else {
            0.0
        };
        (out.gain_l, out.gain_r) = pan_gains(volume, t.pan);
        for (slot, e) in out.effects.iter_mut().zip(&t.effects) {
            *slot = e.as_ref().map(|e| effect_params(e, project.bpm));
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
    /// Channels in rack order (at most [`MAX_CHANNELS`]).
    pub channels: Vec<PlanChannel>,
    /// Mixer inserts, master and limiter.
    pub mixer: PlanMixer,
}

impl Default for RenderPlan {
    fn default() -> Self {
        Self {
            bpm: 120.0,
            swing: 0.0,
            length: 16,
            beats_per_bar: 4,
            channels: Vec::new(),
            mixer: PlanMixer::default(),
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
                }
            })
            .collect();
        Self {
            bpm: project.bpm,
            swing: project.swing,
            length: pat.length,
            beats_per_bar: project.time_signature.numerator.max(1),
            channels,
            mixer: plan_mixer(project),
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

/// Longest song the engine plays, in steps (the plan length is a `u16`).
pub const MAX_SONG_STEPS: u32 = u16::MAX as u32;

impl RenderPlan {
    /// Compiles the Playlist into one flat plan: every pattern clip is unrolled into the
    /// channels' step and note lists, and every audio clip becomes an extra one-shot
    /// sampler channel. The plan covers the loop region if one is set, otherwise the
    /// whole song, so the engine plays a song exactly like a (long) pattern.
    ///
    /// Overlapping clips on the same channel merge (louder step wins). Notes are cut at
    /// their clip's end. Audio clips play their whole file from the clip start.
    pub fn compile_song(
        project: &Project,
        samples: &dyn Fn(&str) -> Option<Arc<SampleData>>,
    ) -> Self {
        let (from, to) = project
            .playlist
            .loop_region
            .unwrap_or((0, project.song_length()));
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
                }
            })
            .collect();
        for clip in &project.playlist.clips {
            if clip.end() <= from || clip.start >= to {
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
                                let st = row.steps[((s - clip.start) % plen) as usize];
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
                        let mut pass = clip.start;
                        while pass < clip.end() && pass < to {
                            for n in notes.iter().filter(|n| n.start < plen * TICKS_PER_STEP) {
                                let start = tick(pass) + u64::from(n.start);
                                if start < tick(from) || start >= clip_end {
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
                            pass += plen;
                        }
                    }
                }
                nomus_core::ClipSource::Audio { path } => {
                    if clip.start < from || channels.len() >= MAX_CHANNELS {
                        continue;
                    }
                    let mut steps = vec![0.0; len as usize];
                    steps[(clip.start - from) as usize] = 1.0;
                    channels.push(PlanChannel {
                        voice: PlanVoice::Sampler(samples(path)),
                        gain_l: 1.0,
                        gain_r: 1.0,
                        steps,
                        notes: Vec::new(),
                        insert: 0,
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
            channels,
            mixer: plan_mixer(project),
        }
    }
}
