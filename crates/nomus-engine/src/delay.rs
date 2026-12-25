//! Plugin delay compensation: buses that take signals ahead of time, and the delay each
//! signal needs so that everything reaches the master together.

use nomus_core::FX_SLOTS;
use nomus_plugins::MAX_BLOCK;

use crate::plan::{MIXER_TRACKS, PlanMixer};

/// Longest latency Nomus compensates, in frames (1.4 s at 48 kHz). A plugin that reports
/// more is treated as if it reported this.
pub(crate) const MAX_LATENCY: usize = 1 << 16;

/// Where every mixer track's signal sits in time, in frames after the transport.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Alignment {
    /// Latency of the signals gathered at each track's input.
    pub input: [usize; MIXER_TRACKS],
    /// Latency at each track's output (`[0]`: of everything that is heard).
    pub output: [usize; MIXER_TRACKS],
}

impl Alignment {
    /// `instruments[t]` is the longest latency among the plugin instruments that feed
    /// track `t`; `slots` holds the latency of the plugin in each mixer slot
    /// (`track * FX_SLOTS + slot`). Real-time safe.
    pub fn new(
        mixer: &PlanMixer,
        instruments: [usize; MIXER_TRACKS],
        slots: &[usize; MIXER_TRACKS * FX_SLOTS],
    ) -> Self {
        let mut a = Self {
            input: instruments,
            output: [0; MIXER_TRACKS],
        };
        // Sends only go to higher tracks and keys only come from lower ones, so one pass
        // in order settles every insert; the master comes last.
        for t in (1..MIXER_TRACKS).chain([0]) {
            let track = &mixer.tracks[t];
            for key in track.keys.iter().flatten() {
                let key = a.output.get(usize::from(*key)).copied().unwrap_or(0);
                a.input[t] = a.input[t].max(key);
            }
            let own: usize = slots[t * FX_SLOTS..][..FX_SLOTS].iter().sum();
            a.input[t] = a.input[t].min(MAX_LATENCY);
            a.output[t] = (a.input[t] + own).min(MAX_LATENCY);
            if t > 0 {
                a.input[0] = a.input[0].max(a.output[t]);
                for (to, _) in track.sends.iter().flatten() {
                    if let Some(i) = a.input.get_mut(usize::from(*to)) {
                        *i = (*i).max(a.output[t]);
                    }
                }
            }
        }
        a
    }

    /// Whether anything has to be delayed.
    pub fn any(&self) -> bool {
        self.output[0] > 0
    }
}

/// Signal that already arrived for a bus but belongs after the current block.
#[derive(Debug)]
pub(crate) struct Ahead {
    buf: [Vec<f32>; 2],
    /// Index of the first frame after the current block.
    pos: usize,
}

impl Ahead {
    /// Allocates; the memory is only touched once a delay is used.
    pub fn new() -> Self {
        Self {
            buf: [vec![0.0; MAX_LATENCY], vec![0.0; MAX_LATENCY]],
            pos: 0,
        }
    }

    /// Moves on by one block, writing what was waiting for it into `left`/`right`.
    pub fn take(&mut self, left: &mut [f32], right: &mut [f32]) {
        for (buf, out) in self.buf.iter_mut().zip([&mut *left, &mut *right]) {
            for (i, o) in out.iter_mut().enumerate() {
                *o = std::mem::take(&mut buf[(self.pos + i) % MAX_LATENCY]);
            }
        }
        self.pos = (self.pos + left.len()) % MAX_LATENCY;
    }

    /// Adds one frame that belongs `delay` frames after frame `i` of the current block
    /// (`bus`, of `frames` frames).
    #[inline]
    pub fn add(
        &mut self,
        bus: &mut [Vec<f32>; 2],
        frames: usize,
        i: usize,
        delay: usize,
        value: (f32, f32),
    ) {
        let at = i + delay;
        let ([l, r], at) = if at < frames {
            (bus, at)
        } else {
            (
                &mut self.buf,
                (self.pos + (at - frames).min(MAX_LATENCY - 1)) % MAX_LATENCY,
            )
        };
        l[at] += value.0;
        r[at] += value.1;
    }

    /// Adds a whole block (`from` times `gain`) that belongs `delay` frames later.
    pub fn add_block(
        &mut self,
        bus: &mut [Vec<f32>; 2],
        delay: usize,
        from: [&[f32]; 2],
        gain: (f32, f32),
    ) {
        let [left, right] = from;
        if delay == 0 {
            let [l, r] = bus;
            for (o, i) in l.iter_mut().zip(left) {
                *o += i * gain.0;
            }
            for (o, i) in r.iter_mut().zip(right) {
                *o += i * gain.1;
            }
            return;
        }
        for (i, (l, r)) in left.iter().zip(right).enumerate() {
            self.add(bus, left.len(), i, delay, (l * gain.0, r * gain.1));
        }
    }
}

/// The last [`MAX_LATENCY`] frames of a track after its effects, for sidechain keys that
/// have to be read late.
#[derive(Debug)]
pub(crate) struct History {
    buf: [Vec<f32>; 2],
    /// Where the next block goes.
    pos: usize,
}

impl History {
    /// Allocates; the memory is only touched once a delay is used.
    pub fn new() -> Self {
        Self {
            buf: [
                vec![0.0; MAX_LATENCY + MAX_BLOCK],
                vec![0.0; MAX_LATENCY + MAX_BLOCK],
            ],
            pos: 0,
        }
    }

    pub fn write(&mut self, left: &[f32], right: &[f32]) {
        let len = self.buf[0].len();
        for (buf, input) in self.buf.iter_mut().zip([left, right]) {
            for (i, s) in input.iter().enumerate() {
                buf[(self.pos + i) % len] = *s;
            }
        }
        self.pos = (self.pos + left.len()) % len;
    }

    /// Frame `i` of the last written block of `frames` frames, `delay` frames late.
    #[inline]
    pub fn read(&self, frames: usize, i: usize, delay: usize) -> (f32, f32) {
        let len = self.buf[0].len();
        let at = (self.pos + 2 * len - frames + i - delay.min(MAX_LATENCY)) % len;
        (self.buf[0][at], self.buf[1][at])
    }
}

/// A fixed delay.
#[derive(Debug, Default)]
pub(crate) struct DelayLine {
    buf: Vec<(f32, f32)>,
    pos: usize,
}

impl DelayLine {
    /// Allocates.
    pub fn new(frames: usize) -> Self {
        Self {
            buf: vec![(0.0, 0.0); frames],
            pos: 0,
        }
    }

    pub fn frames(&self) -> usize {
        self.buf.len()
    }

    /// Delays a block in place.
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        if self.buf.is_empty() {
            return;
        }
        for (l, r) in left.iter_mut().zip(right) {
            let held = std::mem::replace(&mut self.buf[self.pos], (*l, *r));
            (*l, *r) = held;
            self.pos = (self.pos + 1) % self.buf.len();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::PlanTrack;

    #[test]
    fn every_path_to_the_master_ends_up_equally_late() {
        let mut mixer = PlanMixer::default();
        mixer.tracks[1] = PlanTrack::default();
        mixer.tracks[1].sends[0] = Some((3, 1.0));
        mixer.tracks[2].keys[0] = Some(1);
        let mut slots = [0; MIXER_TRACKS * FX_SLOTS];
        slots[FX_SLOTS] = 100; // insert 1, slot 1
        slots[3 * FX_SLOTS + 2] = 50; // insert 3, slot 3
        slots[1] = 7; // master, slot 2
        let mut instruments = [0; MIXER_TRACKS];
        instruments[4] = 20;
        let a = Alignment::new(&mixer, instruments, &slots);
        assert_eq!((a.input[1], a.output[1]), (0, 100));
        assert_eq!((a.input[2], a.output[2]), (100, 100), "waits for its key");
        assert_eq!((a.input[3], a.output[3]), (100, 150), "waits for the send");
        assert_eq!((a.input[4], a.output[4]), (20, 20));
        assert_eq!((a.input[0], a.output[0]), (150, 157));
        assert!(a.any());
        let none = Alignment::new(&mixer, [0; MIXER_TRACKS], &[0; MIXER_TRACKS * FX_SLOTS]);
        assert!(!none.any());
    }

    #[test]
    fn frames_added_ahead_arrive_in_their_block() {
        let mut ahead = Ahead::new();
        let mut bus = [vec![0.0; 4], vec![0.0; 4]];
        ahead.add(&mut bus, 4, 1, 2, (1.0, 2.0));
        ahead.add(&mut bus, 4, 1, 9, (3.0, 4.0));
        assert_eq!(bus[0], [0.0, 0.0, 0.0, 1.0]);
        let mut heard = Vec::new();
        for _ in 0..2 {
            let [l, r] = &mut bus;
            ahead.take(l, r);
            heard.extend_from_slice(l);
        }
        assert_eq!(heard, [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 3.0, 0.0]);
    }
}
