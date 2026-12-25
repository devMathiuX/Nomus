//! Audio recording from the default input device into a 32-bit float WAV file.
//!
//! The cpal input callback only copies samples into a lock-free ring buffer (no
//! allocation, no locks, no I/O); a writer thread drains it to disk. If the writer falls
//! behind, samples are dropped and counted as overruns instead of blocking the callback.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use rtrb::{Consumer, RingBuffer};
use thiserror::Error;

use crate::moment::{Moment, device_latency};
use crate::watch::Watch;

/// Seconds of audio the ring buffer holds before the callback starts dropping samples.
const BUFFER_SECONDS: usize = 2;

/// How often the WAV header is brought up to date while recording. If Nomus dies during a
/// take, the file still opens and holds everything up to the last update.
const HEADER_INTERVAL: Duration = Duration::from_secs(1);

/// Errors while recording.
#[derive(Debug, Error)]
pub enum RecordError {
    /// No input device is available.
    #[error("no audio input device found")]
    NoDevice,
    /// The backend refused the configuration or stream.
    #[error("audio input error: {0}")]
    Backend(String),
    /// Writing the file failed.
    #[error("cannot write {path}: {message}")]
    Write {
        /// Target path.
        path: PathBuf,
        /// Underlying error.
        message: String,
    },
}

/// A finished recording.
#[derive(Debug, Clone, PartialEq)]
pub struct RecordedTake {
    /// The WAV file.
    pub path: PathBuf,
    /// Stereo frames written.
    pub frames: u64,
    /// Sample rate of the file in Hz.
    pub sample_rate: u32,
    /// Samples dropped because the writer fell behind.
    pub overruns: u64,
}

impl RecordedTake {
    /// Length in seconds.
    pub fn seconds(&self) -> f64 {
        self.frames as f64 / f64::from(self.sample_rate.max(1))
    }
}

/// Where in the input a take starts: at the moment the performer hears the song reach the
/// take's position. What they play or sing then reaches the input later than the engine
/// rendered it, by the latency of the output, the input and the plugins in between.
#[derive(Debug, Clone, Default)]
pub struct TakeStart {
    /// When the transport was first heard ([`crate::AudioOutput::heard_start`]). Without
    /// it, or if it does not come in time, the take starts with the input.
    pub heard: Option<Moment>,
    /// Seconds from there to the take's position (a count-in).
    pub count_in: f64,
}

/// How long the writer waits for the transport to start.
const START_TIMEOUT: Duration = Duration::from_millis(1500);
/// Most silence added when the input opened after the take's position.
const MAX_PADDING_SECONDS: f64 = 2.0;

/// Works out how much of the input comes before the take.
struct Lead {
    start: TakeStart,
    /// When the first captured frame entered the microphone.
    first: Moment,
    sample_rate: u32,
}

impl Lead {
    /// Frames to leave out at the start of the input (negative: frames of silence to
    /// add), or `None` until that is known. `last_call` settles for what is known.
    fn frames(&self, last_call: bool) -> Option<i64> {
        let first = self.first.get();
        let heard = self.start.heard.as_ref().and_then(Moment::get);
        let late = match (first, heard) {
            (Some(first), Some(heard)) if heard >= first => (heard - first).as_secs_f64(),
            (Some(first), Some(heard)) => -(first - heard).as_secs_f64(),
            _ if last_call || self.start.heard.is_none() => 0.0,
            (Some(first), None) if first.elapsed() > START_TIMEOUT => 0.0,
            _ => return None,
        };
        let seconds = (late + self.start.count_in.max(0.0)).max(-MAX_PADDING_SECONDS);
        Some((seconds * f64::from(self.sample_rate)).round() as i64)
    }
}

/// Writer side of a recording: drains interleaved stereo samples into a WAV file.
struct Writer {
    stop: Arc<AtomicBool>,
    thread: JoinHandle<Result<u64, RecordError>>,
}

impl Writer {
    /// The start of the input is left out (or silence added) as `lead` says.
    fn spawn(
        mut input: Consumer<f32>,
        path: &Path,
        sample_rate: u32,
        lead: Lead,
    ) -> Result<Self, RecordError> {
        let err = {
            let path = path.to_path_buf();
            move |e: &dyn std::fmt::Display| RecordError::Write {
                path: path.clone(),
                message: e.to_string(),
            }
        };
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let target = path.to_path_buf();
        let mut wav = hound::WavWriter::create(path, spec).map_err(|e| err(&e))?;
        let stop = Arc::new(AtomicBool::new(false));
        let stop_w = Arc::clone(&stop);
        let thread = std::thread::Builder::new()
            .name("nomus-record".into())
            .spawn(move || -> Result<u64, RecordError> {
                let mut skip = loop {
                    let finishing = stop_w.load(Ordering::Acquire);
                    if let Some(frames) = lead.frames(finishing) {
                        break frames * 2;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                };
                let mut samples = 0u64;
                while skip < 0 {
                    wav.write_sample(0.0f32).map_err(|e| err(&e))?;
                    samples += 1;
                    skip += 1;
                }
                let mut header_at = Instant::now();
                loop {
                    // Whole frames only, or the header would not match the data.
                    if samples.is_multiple_of(2) && header_at.elapsed() >= HEADER_INTERVAL {
                        wav.flush().map_err(|e| err(&e))?;
                        header_at = Instant::now();
                    }
                    let finishing = stop_w.load(Ordering::Acquire);
                    let n = input.slots();
                    if n > 0 {
                        let chunk = input.read_chunk(n).map_err(|e| err(&e))?;
                        for s in chunk {
                            if skip > 0 {
                                skip -= 1;
                                continue;
                            }
                            wav.write_sample(s).map_err(|e| err(&e))?;
                            samples += 1;
                        }
                    } else if finishing {
                        break;
                    } else {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                }
                // Keep whole frames only.
                if samples % 2 == 1 {
                    wav.write_sample(0.0f32).map_err(|e| err(&e))?;
                    samples += 1;
                }
                wav.finalize().map_err(|e| err(&e))?;
                if let Err(e) = center_one_sided(&target) {
                    // The take itself is complete.
                    tracing::warn!(error = %e, "one-sided take left as it is");
                }
                Ok(samples / 2)
            })
            .map_err(|e| RecordError::Backend(e.to_string()))?;
        Ok(Self { stop, thread })
    }

    fn finish(self) -> Result<u64, RecordError> {
        self.stop.store(true, Ordering::Release);
        self.thread
            .join()
            .map_err(|_| RecordError::Backend("recording thread panicked".into()))?
    }
}

/// How much quieter than the other one a channel must be to count as unused (-50 dB).
const UNUSED_CHANNEL: f32 = 0.003;

/// Copies the used channel of a stereo WAV file over the other one if nothing was plugged
/// into that one: a microphone on input 1 of a two-input interface would otherwise sound
/// only on the left. Returns whether the file changed.
pub fn center_one_sided(path: &Path) -> Result<bool, RecordError> {
    let err = |e: &dyn std::fmt::Display| RecordError::Write {
        path: path.to_path_buf(),
        message: e.to_string(),
    };
    let mut wav = hound::WavReader::open(path).map_err(|e| err(&e))?;
    let spec = wav.spec();
    if spec.channels != 2 || spec.sample_format != hound::SampleFormat::Float {
        return Ok(false);
    }
    let mut peaks = [0.0f32; 2];
    for (i, s) in wav.samples::<f32>().enumerate() {
        let s = s.map_err(|e| err(&e))?;
        peaks[i % 2] = peaks[i % 2].max(s.abs());
    }
    let used = usize::from(peaks[1] > peaks[0]);
    if peaks[used] == 0.0 || peaks[1 - used] > peaks[used] * UNUSED_CHANNEL {
        return Ok(false);
    }
    // Next to the take, so that replacing it cannot fail halfway.
    let part = path.with_extension("part");
    wav.seek(0).map_err(|e| err(&e))?;
    let mut out = hound::WavWriter::create(&part, spec).map_err(|e| err(&e))?;
    let mut frame = [0.0f32; 2];
    for (i, s) in wav.samples::<f32>().enumerate() {
        frame[i % 2] = s.map_err(|e| err(&e))?;
        if i % 2 == 1 {
            for _ in 0..2 {
                out.write_sample(frame[used]).map_err(|e| err(&e))?;
            }
        }
    }
    out.finalize().map_err(|e| err(&e))?;
    drop(wav);
    std::fs::rename(&part, path).map_err(|e| err(&e))?;
    Ok(true)
}

/// A recording in progress. Call [`Recording::finish`] to stop it and get the take.
pub struct Recording {
    stream: cpal::Stream,
    writer: Writer,
    path: PathBuf,
    sample_rate: u32,
    overruns: Arc<AtomicU64>,
    /// Input peak since the last [`Recording::take_peak`], as `f32` bits.
    peak: Arc<AtomicU32>,
    /// Frames that have come in.
    received: Arc<AtomicU64>,
    watch: Watch,
}

impl std::fmt::Debug for Recording {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Recording")
            .field("path", &self.path)
            .field("sample_rate", &self.sample_rate)
            .finish_non_exhaustive()
    }
}

impl Recording {
    /// Name of the default input device, if there is one.
    pub fn input_name() -> Option<String> {
        cpal::default_host()
            .default_input_device()
            .map(|d| d.to_string())
    }

    /// Names of the available input devices (microphones, line inputs), for
    /// [`Recording::start_on`].
    pub fn input_names() -> Vec<String> {
        cpal::default_host()
            .input_devices()
            .map(|devices| devices.map(|d| d.to_string()).collect())
            .unwrap_or_default()
    }

    /// Starts recording the default input device into `path` (created or replaced).
    /// Mono inputs are duplicated to both channels; inputs with more than two channels
    /// keep the first two.
    pub fn start(path: &Path) -> Result<Self, RecordError> {
        Self::start_on(path, None)
    }

    /// Like [`Recording::start`], on the input named `device` (from
    /// [`Recording::input_names`]); the default input when `None` or not found.
    pub fn start_on(path: &Path, device: Option<&str>) -> Result<Self, RecordError> {
        Self::start_at(path, device, TakeStart::default())
    }

    /// Like [`Recording::start_on`], for a take that has to line up with a song: start the
    /// transport once [`Recording::is_capturing`], and the file begins as `start` says.
    pub fn start_at(
        path: &Path,
        device: Option<&str>,
        start: TakeStart,
    ) -> Result<Self, RecordError> {
        let host = cpal::default_host();
        let named =
            device.and_then(|name| host.input_devices().ok()?.find(|d| d.to_string() == name));
        if device.is_some() && named.is_none() {
            tracing::warn!(device, "input device not found, using the default input");
        }
        let device = named
            .or_else(|| host.default_input_device())
            .ok_or(RecordError::NoDevice)?;
        let config = device
            .default_input_config()
            .map_err(|e| RecordError::Backend(e.to_string()))?
            .config();
        let sample_rate = config.sample_rate;
        let channels = usize::from(config.channels).max(1);
        let (mut tx, rx) = RingBuffer::new(sample_rate as usize * 2 * BUFFER_SECONDS);
        if let Some(heard) = &start.heard {
            heard.clear();
        }
        let first = Moment::default();
        let first_rt = first.clone();
        let received = Arc::new(AtomicU64::new(0));
        let received_rt = Arc::clone(&received);
        let lead = Lead {
            start,
            first,
            sample_rate,
        };
        let writer = Writer::spawn(rx, path, sample_rate, lead)?;
        let overruns = Arc::new(AtomicU64::new(0));
        let overruns_rt = Arc::clone(&overruns);
        let peak = Arc::new(AtomicU32::new(0));
        let peak_rt = Arc::clone(&peak);
        let watch = Watch::default();
        let alive = watch.clone();
        let callback = move |data: &[f32], info: &cpal::InputCallbackInfo| {
            alive.alive();
            let frames = data.len() / channels;
            // Drivers are often some milliseconds off on their first buffers, so the first
            // frame's time is worked out again from each of the next ones.
            let before = received_rt.load(Ordering::Relaxed);
            if before < u64::from(sample_rate) / 2 {
                let at = info.timestamp();
                let since = Duration::from_secs_f64(before as f64 / f64::from(sample_rate));
                let age = device_latency(at.capture, at.callback) + since;
                let now = Instant::now();
                first_rt.set(now.checked_sub(age).unwrap_or(now));
            }
            received_rt.store(before + frames as u64, Ordering::Relaxed);
            let loudest = data.iter().fold(0.0f32, |m, s| m.max(s.abs()));
            // Non-negative floats order like their bit patterns.
            peak_rt.fetch_max(loudest.to_bits(), Ordering::Relaxed);
            match tx.write_chunk_uninit(frames * 2) {
                Ok(chunk) => {
                    let stereo = data.chunks_exact(channels).flat_map(|f| {
                        let l = f[0];
                        let r = if channels > 1 { f[1] } else { l };
                        [l, r]
                    });
                    chunk.fill_from_iter(stereo);
                }
                Err(_) => {
                    overruns_rt.fetch_add(frames as u64 * 2, Ordering::Relaxed);
                }
            }
        };
        let failing = watch.clone();
        let on_error = move |e: cpal::Error| {
            failing.failed("input", &e);
        };
        let stream = device
            .build_input_stream::<f32, _, _>(
                config,
                callback,
                on_error,
                Some(Duration::from_secs(2)),
            )
            .map_err(|e| RecordError::Backend(e.to_string()))?;
        stream
            .play()
            .map_err(|e| RecordError::Backend(e.to_string()))?;
        tracing::info!(sample_rate, channels, path = %path.display(), "recording");
        Ok(Self {
            stream,
            writer,
            path: path.to_path_buf(),
            sample_rate,
            overruns,
            peak,
            received,
            watch,
        })
    }

    /// The loudest input sample since the last call (`0.0..`, 1.0 = full scale), for a
    /// level meter.
    pub fn take_peak(&self) -> f32 {
        f32::from_bits(self.peak.swap(0, Ordering::Relaxed))
    }

    /// Whether sound is coming in. Some devices take a moment to wake up: start the
    /// transport once this is `true`, or the take misses its beginning.
    pub fn is_capturing(&self) -> bool {
        // A few buffers, for a reliable timing (see `start_at`).
        self.received.load(Ordering::Relaxed) >= u64::from(self.sample_rate) / 20
    }

    /// Whether the input device went away: the take has ended, and holds what came in
    /// before.
    pub fn is_lost(&self) -> bool {
        self.watch.is_lost()
    }

    /// Stops the input and finalizes the file.
    pub fn finish(self) -> Result<RecordedTake, RecordError> {
        drop(self.stream);
        let frames = self.writer.finish()?;
        Ok(RecordedTake {
            path: self.path,
            frames,
            sample_rate: self.sample_rate,
            overruns: self.overruns.load(Ordering::Relaxed),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn whole_input() -> Lead {
        Lead {
            start: TakeStart::default(),
            first: Moment::default(),
            sample_rate: 44_100,
        }
    }

    #[test]
    fn writer_drains_the_ring_into_a_wav_file() {
        let path = std::env::temp_dir().join(format!("nomus-rec-{}.wav", std::process::id()));
        let (mut tx, rx) = RingBuffer::new(64);
        let writer = Writer::spawn(rx, &path, 44_100, whole_input()).unwrap();
        let mut pushed = Vec::new();
        for i in 0..1_001 {
            let s = i as f32 / 1000.0;
            while tx.push(s).is_err() {
                std::thread::sleep(Duration::from_millis(1));
            }
            pushed.push(s);
        }
        let frames = writer.finish().unwrap();
        assert_eq!(frames, 501, "an odd sample is padded to a whole frame");
        let mut r = hound::WavReader::open(&path).unwrap();
        assert_eq!(r.spec().sample_rate, 44_100);
        let got: Vec<f32> = r.samples::<f32>().map(Result::unwrap).collect();
        assert_eq!(&got[..pushed.len()], &pushed[..]);
        assert_eq!(got[pushed.len()], 0.0);
        std::fs::remove_file(&path).ok();
    }

    /// What the writer keeps of the frames 0, 1, 2, … captured from `first` on.
    fn kept(name: &str, first: Moment, start: TakeStart, frames: u16) -> Vec<f32> {
        let path = std::env::temp_dir().join(format!("nomus-{name}-{}.wav", std::process::id()));
        let (mut tx, rx) = RingBuffer::new(4096);
        let sample_rate = 1000;
        let lead = Lead {
            start,
            first,
            sample_rate,
        };
        let writer = Writer::spawn(rx, &path, sample_rate, lead).unwrap();
        for i in 0..frames {
            tx.push(f32::from(i)).unwrap();
            tx.push(f32::from(i)).unwrap();
        }
        writer.finish().unwrap();
        let mut r = hound::WavReader::open(&path).unwrap();
        let got: Vec<f32> = r.samples::<f32>().map(Result::unwrap).collect();
        std::fs::remove_file(&path).ok();
        got.chunks(2).map(|f| f[0]).collect()
    }

    #[test]
    fn a_take_starts_when_the_song_is_heard() {
        let (first, heard) = (Moment::default(), Moment::default());
        let now = Instant::now();
        first.set(now);
        let start = |count_in| TakeStart {
            heard: Some(heard.clone()),
            count_in,
        };
        // Heard 40 ms after the input opened, at 1000 frames a second.
        heard.set(now + Duration::from_millis(40));
        assert_eq!(kept("a", first.clone(), start(0.0), 60)[0], 40.0);
        // After a count-in of half a second.
        assert_eq!(kept("b", first.clone(), start(0.5), 600)[0], 540.0);
        // The input opened 3 ms too late: silence keeps the rest in place.
        heard.set(now.checked_sub(Duration::from_millis(3)).unwrap());
        assert_eq!(
            kept("c", first.clone(), start(0.0), 3),
            [0.0, 0.0, 0.0, 0.0, 1.0, 2.0]
        );
        // The transport never started: as recorded, less the count-in.
        heard.clear();
        assert_eq!(kept("d", first, start(0.002), 5), [2.0, 3.0, 4.0]);
    }

    #[test]
    fn a_take_waits_for_the_song_to_be_heard() {
        let (first, heard) = (Moment::default(), Moment::default());
        first.set(Instant::now());
        let lead = Lead {
            start: TakeStart {
                heard: Some(heard.clone()),
                count_in: 0.0,
            },
            first: first.clone(),
            sample_rate: 1000,
        };
        assert_eq!(lead.frames(false), None);
        assert_eq!(lead.frames(true), Some(0));
        heard.set(first.get().unwrap() + Duration::from_millis(25));
        assert_eq!(lead.frames(false), Some(25));
        heard.clear();
        let long_ago = START_TIMEOUT + Duration::from_millis(1);
        first.set(Instant::now().checked_sub(long_ago).unwrap());
        assert_eq!(lead.frames(false), Some(0), "gives up");
    }

    #[test]
    fn a_microphone_on_one_input_plays_on_both_sides() {
        let path = std::env::temp_dir().join(format!("nomus-mono-{}.wav", std::process::id()));
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: 44_100,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let write = |right: f32| {
            let mut w = hound::WavWriter::create(&path, spec).unwrap();
            for l in [0.5f32, -0.25] {
                w.write_sample(l).unwrap();
                w.write_sample(l * right).unwrap();
            }
            w.finalize().unwrap();
        };
        let read = || -> Vec<f32> {
            let mut r = hound::WavReader::open(&path).unwrap();
            r.samples::<f32>().map(Result::unwrap).collect()
        };
        write(0.0005); // the hiss of an empty input
        assert!(center_one_sided(&path).unwrap());
        assert_eq!(read(), [0.5, 0.5, -0.25, -0.25]);
        write(0.1); // quiet, but there
        assert!(!center_one_sided(&path).unwrap());
        assert_eq!(read(), [0.5, 0.05, -0.25, -0.025]);
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn an_unfinished_take_can_be_opened() {
        let path = std::env::temp_dir().join(format!("nomus-cut-{}.wav", std::process::id()));
        let (mut tx, rx) = RingBuffer::new(4096);
        let writer = Writer::spawn(rx, &path, 44_100, whole_input()).unwrap();
        for _ in 0..2000 {
            tx.push(0.5).unwrap();
        }
        // The writer is still running, as when Nomus dies while recording.
        std::thread::sleep(HEADER_INTERVAL + Duration::from_millis(500));
        let take = crate::load_sample(&path, 44_100).unwrap();
        assert_eq!(take.left.len(), 1000);
        writer.finish().unwrap();
        std::fs::remove_file(&path).ok();
    }
}
