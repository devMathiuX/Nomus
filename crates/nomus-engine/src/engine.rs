//! The audio-thread engine and its UI-side handle.

use std::sync::Arc;

use nomus_dsp::{Click, DrumVoice, SampleData, SamplerVoice, Synth};
use rtrb::{Consumer, Producer, RingBuffer};

use nomus_core::TICKS_PER_STEP;

use crate::plan::{MAX_CHANNELS, PlanVoice, RenderPlan};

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
}

const COMMAND_CAPACITY: usize = 256;
const EVENT_CAPACITY: usize = 1024;
const GARBAGE_CAPACITY: usize = 64;
const MASTER_GAIN: f32 = 0.7;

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
            (_, PlanVoice::Silent) => *self = Self::Silent,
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
    commands: Consumer<EngineCommand>,
    events: Producer<EngineEvent>,
    garbage: Producer<Box<RenderPlan>>,
}

/// The UI-side end of the engine queues.
#[derive(Debug)]
pub struct EngineHandle {
    commands: Producer<EngineCommand>,
    events: Consumer<EngineEvent>,
    garbage: Consumer<Box<RenderPlan>>,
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

    /// Frees plans the audio thread has retired.
    pub fn collect_garbage(&mut self) {
        while let Ok(old) = self.garbage.pop() {
            drop(old);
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
            commands: cmd_rx,
            events: ev_tx,
            garbage: gb_tx,
        };
        (
            engine,
            EngineHandle {
                commands: cmd_tx,
                events: ev_rx,
                garbage: gb_rx,
            },
        )
    }

    /// Whether the transport is running.
    pub fn is_playing(&self) -> bool {
        self.playing
    }

    fn handle_commands(&mut self) {
        // Only take a plan when there is room to send the old one back: dropping it
        // here would free memory on the audio thread.
        while !self.garbage.is_full() {
            let Ok(cmd) = self.commands.pop() else { break };
            match cmd {
                EngineCommand::Play => {
                    self.playing = true;
                    self.position = 0.0;
                    self.next_step = 0;
                    self.next_trigger = 0.0;
                    self.next_tick = 0;
                    self.note_cursor.fill(0);
                }
                EngineCommand::Stop => self.playing = false,
                EngineCommand::SetMetronome(on) => self.metronome = on,
                EngineCommand::SetPlan(plan) => {
                    let old = std::mem::replace(&mut self.plan, plan);
                    // Cannot fail: we checked `is_full` above and we are the only producer.
                    if let Err(rtrb::PushError::Full(old)) = self.garbage.push(old) {
                        std::mem::forget(old);
                    }
                    for (voice, ch) in self.voices.iter_mut().zip(&self.plan.channels) {
                        voice.match_kind(&ch.voice, self.sample_rate);
                    }
                    self.seek_notes();
                }
                EngineCommand::Audition {
                    channel,
                    key,
                    velocity,
                } => {
                    if let Some(v) = self.voices.get_mut(channel) {
                        v.trigger(key, velocity, self.samples_per_step);
                    }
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

    fn trigger_step(&mut self, step: u64) {
        let len = u64::from(self.plan.length.max(1));
        // Synth notes from steps last just under one step.
        let gate = self
            .samples_per_step
            .saturating_sub(self.samples_per_step / 8);
        let idx = (step % len) as usize;
        if self.metronome && step.is_multiple_of(4) {
            let beat = step / 4;
            self.click
                .trigger(beat.is_multiple_of(u64::from(self.plan.beats_per_bar.max(1))));
        }
        for (voice, ch) in self.voices.iter_mut().zip(&self.plan.channels) {
            if let Some(&vel) = ch.steps.get(idx)
                && vel > 0.0
            {
                voice.trigger(STEP_KEY, vel, gate);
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
    fn process_tick(&mut self, tick: u64) {
        let local = (tick % self.length_ticks()) as u32;
        if local == 0 {
            self.note_cursor.fill(0);
        }
        let samples_per_tick = self.samples_per_step as f32 / TICKS_PER_STEP as f32;
        for ((voice, ch), cursor) in self
            .voices
            .iter_mut()
            .zip(&self.plan.channels)
            .zip(self.note_cursor.iter_mut())
        {
            while let Some(n) = ch.notes.get(*cursor) {
                if n.start > local {
                    break;
                }
                if n.start == local {
                    let gate = (n.length as f32 * samples_per_tick) as u32;
                    voice.trigger(n.key, n.velocity, gate.max(1));
                }
                *cursor += 1;
            }
        }
    }

    /// Renders one block into `left` and `right` (equal lengths). Real-time safe.
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        self.handle_commands();
        let frames = left.len().min(right.len());
        let steps_per_sample =
            f64::from(self.plan.bpm.max(1.0)) / 60.0 * 4.0 / f64::from(self.sample_rate.max(1.0));
        self.samples_per_step = (1.0 / steps_per_sample.max(1e-9)).min(f64::from(u32::MAX)) as u32;
        let mut peak_l = 0.0f32;
        let mut peak_r = 0.0f32;
        for i in 0..frames {
            if self.playing {
                while self.playing && self.position >= self.next_trigger {
                    if self.stop_at_step.is_some_and(|stop| self.next_step >= stop) {
                        self.playing = false;
                        break;
                    }
                    self.trigger_step(self.next_step);
                    self.next_step += 1;
                    self.next_trigger =
                        self.next_step as f64 + swing_offset(self.next_step, self.plan.swing);
                }
                let ticks = self.position * f64::from(TICKS_PER_STEP);
                while self.playing && ticks >= self.next_tick as f64 {
                    self.process_tick(self.next_tick);
                    self.next_tick += 1;
                }
                self.position += steps_per_sample;
            }
            let mut l = 0.0;
            let mut r = 0.0;
            for (voice, ch) in self.voices.iter_mut().zip(&self.plan.channels) {
                let (vl, vr) = voice.next_frame();
                l += vl * ch.gain_l;
                r += vr * ch.gain_r;
            }
            let c = self.click.next_sample();
            let (pl, pr) = self.preview.next_frame();
            l = (l + c + pl) * MASTER_GAIN;
            r = (r + c + pr) * MASTER_GAIN;
            peak_l = peak_l.max(l.abs());
            peak_r = peak_r.max(r.abs());
            left[i] = l;
            right[i] = r;
        }
        // Events are best-effort: if the UI is not draining, drop them rather than block.
        let _ = self.events.push(EngineEvent::Position {
            playing: self.playing,
            steps: self.position,
        });
        let _ = self.events.push(EngineEvent::Meter {
            left: peak_l,
            right: peak_r,
        });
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

fn render(
    plan: RenderPlan,
    sample_rate: f32,
    frames: usize,
    block: usize,
    stop_at_step: Option<u64>,
) -> (Vec<f32>, Vec<f32>) {
    let (mut engine, mut handle) = Engine::new(sample_rate);
    engine.stop_at_step = stop_at_step;
    let _ = handle.send(EngineCommand::SetPlan(Box::new(plan)));
    let _ = handle.send(EngineCommand::Play);
    let mut left = vec![0.0; frames];
    let mut right = vec![0.0; frames];
    let block = block.max(1);
    let _ftz = crate::DenormalGuard::new();
    for (l, r) in left.chunks_mut(block).zip(right.chunks_mut(block)) {
        engine.process(l, r);
        handle.drain_events(|_| {});
    }
    (left, right)
}
