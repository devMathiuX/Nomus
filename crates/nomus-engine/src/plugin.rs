//! Plugin instrument voices: note scheduling around a [`ClapProcessor`].

use nomus_plugins::{ClapProcessor, MAX_BLOCK, NoteEvent};

/// Most note events one plugin voice takes per block; extra events are dropped.
const MAX_BLOCK_EVENTS: usize = 512;
/// Most gated notes one plugin voice tracks at once; extra notes are left to ring.
const MAX_PENDING_OFFS: usize = 256;

/// A plugin instrument as the engine plays it: the processor plus preallocated output
/// buffers and note bookkeeping. Build it on the UI thread with [`PluginVoice::new`].
#[derive(Debug)]
pub struct PluginVoice {
    processor: ClapProcessor,
    tag: u64,
    left: Vec<f32>,
    right: Vec<f32>,
    /// Events for the block being prepared, in the order they were added.
    events: Vec<NoteEvent>,
    /// Gated notes still sounding: (key, frames until the note-off, from block start).
    pending_offs: Vec<(u8, u64)>,
}

impl PluginVoice {
    /// Wraps an activated processor. `tag` is the caller's handle for the instance the
    /// processor belongs to (see [`PluginVoice::tag`]). Allocates; call off the audio
    /// thread.
    pub fn new(processor: ClapProcessor, tag: u64) -> Self {
        Self {
            processor,
            tag,
            left: vec![0.0; MAX_BLOCK],
            right: vec![0.0; MAX_BLOCK],
            events: Vec::with_capacity(MAX_BLOCK_EVENTS),
            pending_offs: Vec::with_capacity(MAX_PENDING_OFFS),
        }
    }

    /// The tag given to [`PluginVoice::new`].
    pub fn tag(&self) -> u64 {
        self.tag
    }

    /// Gives the processor back (to deactivate it on the main thread).
    pub fn into_processor(self) -> ClapProcessor {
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
        self.processor.process(l, r, &self.events);
        self.events.clear();
    }

    /// Runs the plugin as an effect: `left`/`right` (at most [`MAX_BLOCK`] frames) hold
    /// the input and receive the output. Real-time safe.
    pub(crate) fn process_effect(&mut self, left: &mut [f32], right: &mut [f32]) {
        let n = left.len().min(right.len()).min(MAX_BLOCK);
        self.processor
            .process(&mut left[..n], &mut right[..n], &self.events);
        self.events.clear();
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
