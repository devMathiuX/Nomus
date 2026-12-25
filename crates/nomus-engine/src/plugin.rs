//! Plugin instrument voices: note scheduling around a [`PluginProcessor`].

use nomus_plugins::{MAX_BLOCK, NoteEvent, ParamChange, PluginProcessor, Transport};

use crate::delay::{DelayLine, MAX_LATENCY};

/// Most note events one plugin voice takes per block; extra events are dropped.
const MAX_BLOCK_EVENTS: usize = 512;
/// Most gated notes one plugin voice tracks at once; extra notes are left to ring.
const MAX_PENDING_OFFS: usize = 256;

/// A plugin instrument as the engine plays it: the processor plus preallocated output
/// buffers and note bookkeeping. Build it on the UI thread with [`PluginVoice::new`].
#[derive(Debug)]
pub struct PluginVoice {
    processor: PluginProcessor,
    tag: u64,
    left: Vec<f32>,
    right: Vec<f32>,
    /// Events for the block being prepared, in the order they were added.
    events: Vec<NoteEvent>,
    /// Gated notes still sounding: (key, frames until the note-off, from block start).
    pending_offs: Vec<(u8, u64)>,
    /// Automatable parameters: (id, min, max, last value sent or NaN).
    params: Vec<(u32, f64, f64, f64)>,
    /// Parameter changes for the coming block (at most one per parameter).
    changes: Vec<ParamChange>,
    /// Holds an effect's input back as long as the plugin does, to mix the two.
    dry: DelayLine,
}

impl PluginVoice {
    /// Wraps an activated processor. `tag` is the caller's handle for the instance the
    /// processor belongs to (see [`PluginVoice::tag`]). Allocates; call off the audio
    /// thread.
    pub fn new(processor: impl Into<PluginProcessor>, tag: u64) -> Self {
        Self {
            processor: processor.into(),
            tag,
            left: vec![0.0; MAX_BLOCK],
            right: vec![0.0; MAX_BLOCK],
            events: Vec::with_capacity(MAX_BLOCK_EVENTS),
            pending_offs: Vec::with_capacity(MAX_PENDING_OFFS),
            params: Vec::new(),
            changes: Vec::new(),
            dry: DelayLine::default(),
        }
    }

    /// Declares how many frames late the plugin's output is, so the engine can hold
    /// everything else back to match. Allocates; call off the audio thread.
    #[must_use]
    pub fn with_latency(mut self, frames: u32) -> Self {
        self.dry = DelayLine::new((frames as usize).min(MAX_LATENCY));
        self
    }

    /// The latency given to [`PluginVoice::with_latency`], in frames.
    pub fn latency(&self) -> usize {
        self.dry.frames()
    }

    /// Delays the input of an effect as much as the plugin delays its output. Real-time
    /// safe.
    pub(crate) fn delay_dry(&mut self, left: &mut [f32], right: &mut [f32]) {
        self.dry.process(left, right);
    }

    /// Tells the plugin where the song is at the start of the coming block. Real-time
    /// safe.
    pub(crate) fn set_transport(&mut self, transport: &Transport) {
        self.processor.set_transport(transport);
    }

    /// Declares the plugin's automatable parameters as (id, min, max), so automation can
    /// reach them. Allocates; call off the audio thread.
    #[must_use]
    pub fn with_params(mut self, params: impl IntoIterator<Item = (u32, f64, f64)>) -> Self {
        self.params = params
            .into_iter()
            .map(|(id, min, max)| (id, min, max, f64::NAN))
            .collect();
        self.changes = Vec::with_capacity(self.params.len());
        self
    }

    /// Moves parameter `id` to the normalized value `value` (`0.0..=1.0` over its range)
    /// at the start of the coming block. Unknown parameters and unchanged values are
    /// ignored. Real-time safe.
    pub(crate) fn set_param(&mut self, id: u32, value: f32) {
        let Some(p) = self.params.iter_mut().find(|p| p.0 == id) else {
            return;
        };
        let plain = p.1 + (p.2 - p.1) * f64::from(value.clamp(0.0, 1.0));
        if plain == p.3 {
            return;
        }
        p.3 = plain;
        if let Some(c) = self.changes.iter_mut().find(|c| c.id == id) {
            c.value = plain;
        } else if self.changes.len() < self.changes.capacity() {
            self.changes.push(ParamChange {
                frame: 0,
                id,
                value: plain,
            });
        }
    }

    /// The tag given to [`PluginVoice::new`].
    pub fn tag(&self) -> u64 {
        self.tag
    }

    /// Gives the processor back (to deactivate it on the main thread).
    pub fn into_processor(self) -> PluginProcessor {
        self.processor
    }

    fn push(&mut self, frame: u32, key: u8, velocity: f32) {
        if self.events.len() < self.events.capacity() {
            self.events.push(NoteEvent {
                frame,
                key: key.min(127),
                velocity,
            });
        }
    }

    /// Plays `key` at `frame` of the coming block for `gate` frames.
    pub(crate) fn trigger(&mut self, frame: u32, key: u8, velocity: f32, gate: u32) {
        self.push(frame, key, velocity.max(f32::EPSILON));
        if self.pending_offs.len() < self.pending_offs.capacity() {
            self.pending_offs
                .push((key, u64::from(frame) + u64::from(gate.max(1))));
        }
    }

    /// Starts `key` at `frame` with no gate.
    pub(crate) fn hold(&mut self, frame: u32, key: u8, velocity: f32) {
        self.push(frame, key, velocity.max(f32::EPSILON));
    }

    /// Releases `key` at `frame`.
    pub(crate) fn release(&mut self, frame: u32, key: u8) {
        self.push(frame, key, 0.0);
    }

    /// Renders `frames` (at most [`MAX_BLOCK`]) with the events added since the last
    /// call. Real-time safe. Read the result with [`PluginVoice::frame`].
    pub(crate) fn render(&mut self, frames: usize) {
        let frames = frames.min(MAX_BLOCK);
        let block = frames as u64;
        let mut i = 0;
        while i < self.pending_offs.len() {
            let (key, at) = self.pending_offs[i];
            if at < block {
                self.push(at as u32, key, 0.0);
                self.pending_offs.swap_remove(i);
            } else {
                self.pending_offs[i].1 = at - block;
                i += 1;
            }
        }
        // Insertion sort: stable, allocation-free, and cheap because events arrive
        // almost sorted.
        for j in 1..self.events.len() {
            let mut k = j;
            while k > 0 && self.events[k - 1].frame > self.events[k].frame {
                self.events.swap(k - 1, k);
                k -= 1;
            }
        }
        let (l, r) = (&mut self.left[..frames], &mut self.right[..frames]);
        l.fill(0.0);
        r.fill(0.0);
        self.processor
            .process_with(l, r, &self.events, &self.changes);
        self.events.clear();
        self.changes.clear();
    }

    /// Runs the plugin as an effect: `left`/`right` (at most [`MAX_BLOCK`] frames) hold
    /// the input and receive the output. Real-time safe.
    pub(crate) fn process_effect(&mut self, left: &mut [f32], right: &mut [f32]) {
        let n = left.len().min(right.len()).min(MAX_BLOCK);
        self.processor
            .process_with(&mut left[..n], &mut right[..n], &self.events, &self.changes);
        self.events.clear();
        self.changes.clear();
    }

    /// Output frame `i` of the last render.
    #[inline]
    pub(crate) fn frame(&self, i: usize) -> (f32, f32) {
        (
            self.left.get(i).copied().unwrap_or(0.0),
            self.right.get(i).copied().unwrap_or(0.0),
        )
    }
}
