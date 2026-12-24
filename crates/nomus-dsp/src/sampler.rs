//! One-shot sample playback.

use std::sync::Arc;

/// Decoded stereo audio at the engine sample rate.
///
/// Samples are shared between the UI (which owns a cache keeping every loaded sample alive
/// for the session) and the audio thread through [`Arc`], so the audio thread only ever
/// clones or drops a reference and never frees the buffers.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SampleData {
    /// Left channel.
    pub left: Vec<f32>,
    /// Right channel (same length as `left`; a copy of it for mono files).
    pub right: Vec<f32>,
    /// Sample rate the data is stored at.
    pub sample_rate: u32,
}

impl SampleData {
    /// Length in frames.
    pub fn len(&self) -> usize {
        self.left.len().min(self.right.len())
    }

    /// `true` when there is no audio.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Duration in seconds.
    pub fn seconds(&self) -> f32 {
        if self.sample_rate == 0 {
            0.0
        } else {
            self.len() as f32 / self.sample_rate as f32
        }
    }
}

/// Frames used to fade out the previous hit when a sample is retriggered (≈1.3 ms at 48 kHz).
const DECLICK: u32 = 64;

/// A one-shot sampler voice.
///
/// Retriggering restarts the sample and crossfades the previous hit out over a few
/// milliseconds so it never clicks.
#[derive(Debug, Clone, Default)]
pub struct SamplerVoice {
    sample: Option<Arc<SampleData>>,
    pos: usize,
    gain: f32,
    playing: bool,
    tail_pos: usize,
    tail_gain: f32,
    tail_left: u32,
    /// Frames left before a gated hit stops (`None` = play to the end).
    limit: Option<u32>,
    /// Fade-in/out envelope of an audio clip.
    fade: Option<ClipEnvelope>,
    /// Frames left of the short fade-in of a clip that starts inside its file.
    attack_left: u32,
}

/// Fades of an audio clip, in frames.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ClipEnvelope {
    /// Frames of the clip already behind the playback position.
    pub elapsed: u32,
    /// The clip's whole length.
    pub total: u32,
    /// Fade-in length.
    pub fade_in: u32,
    /// Fade-out length.
    pub fade_out: u32,
}

impl ClipEnvelope {
    /// Gain at the current position, `0.0..=1.0`.
    #[inline]
    pub fn gain(&self) -> f32 {
        let mut g = 1.0;
        if self.fade_in > 0 && self.elapsed < self.fade_in {
            g *= self.elapsed as f32 / self.fade_in as f32;
        }
        let left = self.total.saturating_sub(self.elapsed);
        if self.fade_out > 0 && left < self.fade_out {
            g *= left as f32 / self.fade_out as f32;
        }
        g
    }
}

impl SamplerVoice {
    /// A voice that plays `sample`.
    pub fn new(sample: Option<Arc<SampleData>>) -> Self {
        Self {
            sample,
            ..Self::default()
        }
    }

    /// The sample this voice plays.
    pub fn sample(&self) -> Option<&Arc<SampleData>> {
        self.sample.as_ref()
    }

    /// Replaces the sample. Stops playback if it actually changed.
    pub fn set_sample(&mut self, sample: Option<Arc<SampleData>>) {
        let same = match (&self.sample, &sample) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if !same {
            self.sample = sample;
            self.playing = false;
            self.tail_left = 0;
        }
    }

    /// Starts the sample from the beginning at `velocity` (`0.0..=1.0`).
    pub fn trigger(&mut self, velocity: f32) {
        if self.playing {
            self.tail_pos = self.pos;
            self.tail_gain = self.gain;
            self.tail_left = DECLICK;
        }
        self.pos = 0;
        self.gain = velocity.clamp(0.0, 1.0);
        self.playing = true;
        self.limit = None;
        self.fade = None;
        self.attack_left = 0;
    }

    /// Starts the sample `offset` frames in and stops it (with the declick fade) after
    /// `frames` frames. Used for audio clips, which start where the transport is and end
    /// at the clip's right edge.
    ///
    /// Starting inside the file fades in over the same few samples the previous clip
    /// fades out, so the two pieces of a cut sound exactly like the uncut file.
    pub fn trigger_clip(&mut self, velocity: f32, offset: usize, frames: u32) {
        self.stop();
        self.trigger(velocity);
        self.pos = offset;
        self.attack_left = if offset > 0 { DECLICK } else { 0 };
        self.limit = Some(frames);
    }

    /// Shapes the hit started by [`trigger_clip`](Self::trigger_clip) with fades.
    pub fn set_fade(&mut self, envelope: ClipEnvelope) {
        self.fade = (envelope.fade_in > 0 || envelope.fade_out > 0).then_some(envelope);
    }

    /// Stops immediately (with the declick fade).
    pub fn stop(&mut self) {
        if self.playing {
            self.tail_pos = self.pos;
            self.tail_gain = self.gain * self.fade.map_or(1.0, |f| f.gain());
            self.tail_left = DECLICK;
            self.playing = false;
        }
    }

    /// `true` while producing sound.
    pub fn is_active(&self) -> bool {
        self.playing || self.tail_left > 0
    }

    /// Next stereo frame.
    #[inline]
    pub fn next_frame(&mut self) -> (f32, f32) {
        if self.playing && self.limit == Some(0) {
            self.stop();
        }
        let Some(s) = self.sample.as_deref() else {
            return (0.0, 0.0);
        };
        let len = s.len();
        let (mut l, mut r) = (0.0, 0.0);
        if self.playing {
            if let Some(left) = &mut self.limit {
                *left -= 1;
            }
            if self.pos < len {
                let mut g = self.gain;
                if let Some(f) = &mut self.fade {
                    g *= f.gain();
                    f.elapsed = f.elapsed.saturating_add(1);
                }
                if self.attack_left > 0 {
                    g *= 1.0 - self.attack_left as f32 / DECLICK as f32;
                    self.attack_left -= 1;
                }
                l = s.left[self.pos] * g;
                r = s.right[self.pos] * g;
                self.pos += 1;
            } else {
                self.playing = false;
            }
        }
        if self.tail_left > 0 {
            if self.tail_pos < len {
                let g = self.tail_gain * self.tail_left as f32 / DECLICK as f32;
                l += s.left[self.tail_pos] * g;
                r += s.right[self.tail_pos] * g;
                self.tail_pos += 1;
                self.tail_left -= 1;
            } else {
                self.tail_left = 0;
            }
        }
        (l, r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ramp(n: usize) -> Arc<SampleData> {
        let v: Vec<f32> = (0..n).map(|i| (i + 1) as f32).collect();
        Arc::new(SampleData {
            left: v.clone(),
            right: v,
            sample_rate: 48_000,
        })
    }

    #[test]
    fn clip_fades_shape_the_sound() {
        let mut v = SamplerVoice::new(Some(Arc::new(SampleData {
            left: vec![1.0; 100],
            right: vec![1.0; 100],
            sample_rate: 48_000,
        })));
        v.trigger_clip(1.0, 0, 100);
        v.set_fade(ClipEnvelope {
            elapsed: 0,
            total: 100,
            fade_in: 10,
            fade_out: 20,
        });
        let out: Vec<f32> = (0..100).map(|_| v.next_frame().0).collect();
        assert!(out[0].abs() < 1e-6, "starts silent");
        assert!((out[5] - 0.5).abs() < 1e-6, "half way through the fade-in");
        assert!((out[50] - 1.0).abs() < 1e-6, "full level in the middle");
        assert!(
            (out[90] - 0.5).abs() < 1e-6,
            "half way through the fade-out"
        );
    }

    #[test]
    fn plays_once_then_stops() {
        let mut v = SamplerVoice::new(Some(ramp(4)));
        assert_eq!(v.next_frame(), (0.0, 0.0));
        v.trigger(1.0);
        let out: Vec<f32> = (0..6).map(|_| v.next_frame().0).collect();
        assert_eq!(out, [1.0, 2.0, 3.0, 4.0, 0.0, 0.0]);
        assert!(!v.is_active());
    }

    #[test]
    fn clips_start_at_an_offset_and_stop_at_their_end() {
        let mut v = SamplerVoice::new(Some(ramp(1000)));
        v.trigger_clip(1.0, 100, 10);
        // A quick fade-in from silence, since the file does not start here.
        assert!(v.next_frame().0.abs() < 1e-6);
        let second = v.next_frame().0;
        assert!((second - ramp(1000).left[101] / DECLICK as f32).abs() < 1e-3);
        for _ in 0..8 {
            v.next_frame();
        }
        // The gate is over: only the declick tail remains, then silence.
        for _ in 0..DECLICK {
            v.next_frame();
        }
        assert!(!v.is_active());
    }

    #[test]
    fn a_cut_sounds_like_the_uncut_file() {
        let sample = Arc::new(SampleData {
            left: vec![0.5; 2000],
            right: vec![0.5; 2000],
            sample_rate: 48_000,
        });
        let mut v = SamplerVoice::new(Some(sample));
        v.trigger_clip(1.0, 0, 500);
        for i in 0..1500 {
            if i == 500 {
                v.trigger_clip(1.0, 500, 1000);
            }
            let (l, _) = v.next_frame();
            assert!((l - 0.5).abs() < 1e-4, "frame {i}: {l}");
        }
    }

    #[test]
    fn velocity_scales() {
        let mut v = SamplerVoice::new(Some(ramp(2)));
        v.trigger(0.5);
        assert_eq!(v.next_frame(), (0.5, 0.5));
    }

    #[test]
    fn retrigger_crossfades_previous_hit() {
        let mut v = SamplerVoice::new(Some(ramp(1000)));
        v.trigger(1.0);
        for _ in 0..100 {
            v.next_frame();
        }
        v.trigger(1.0);
        // New hit starts at 1.0, tail continues from frame 101 at full gain.
        let (l, _) = v.next_frame();
        assert!((l - (1.0 + 101.0)).abs() < 1e-3, "{l}");
        for _ in 0..DECLICK {
            v.next_frame();
        }
        // Tail has finished: only the new hit remains.
        let (l, _) = v.next_frame();
        assert!((l - (DECLICK as f32 + 2.0)).abs() < 1e-3, "{l}");
    }

    #[test]
    fn same_sample_keeps_playing() {
        let s = ramp(10);
        let mut v = SamplerVoice::new(Some(s.clone()));
        v.trigger(1.0);
        v.set_sample(Some(s));
        assert!(v.is_active());
        v.set_sample(Some(ramp(10)));
        assert!(!v.is_active());
    }
}
