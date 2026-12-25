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

/// Writer side of a recording: drains interleaved stereo samples into a WAV file.
struct Writer {
    stop: Arc<AtomicBool>,
    thread: JoinHandle<Result<u64, RecordError>>,
}

impl Writer {
    /// `skip` samples at the start are read but not written (a count-in).
    fn spawn(
        mut input: Consumer<f32>,
        path: &Path,
        sample_rate: u32,
        mut skip: u64,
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
        let mut wav = hound::WavWriter::create(path, spec).map_err(|e| err(&e))?;
        let stop = Arc::new(AtomicBool::new(false));
        let stop_w = Arc::clone(&stop);
        let thread = std::thread::Builder::new()
            .name("nomus-record".into())
            .spawn(move || -> Result<u64, RecordError> {
                let mut samples = 0u64;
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

/// A recording in progress. Call [`Recording::finish`] to stop it and get the take.
pub struct Recording {
    stream: cpal::Stream,
    writer: Writer,
    path: PathBuf,
    sample_rate: u32,
    overruns: Arc<AtomicU64>,
    /// Input peak since the last [`Recording::take_peak`], as `f32` bits.
    peak: Arc<AtomicU32>,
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
        Self::start_skipping(path, device, 0.0)
    }

    /// Like [`Recording::start_on`], leaving out the first `skip_seconds` of input (the
    /// count-in played before the take's position).
    pub fn start_skipping(
        path: &Path,
        device: Option<&str>,
        skip_seconds: f64,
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
        let skip = (skip_seconds.max(0.0) * f64::from(sample_rate)) as u64 * 2;
        let writer = Writer::spawn(rx, path, sample_rate, skip)?;
        let overruns = Arc::new(AtomicU64::new(0));
        let overruns_rt = Arc::clone(&overruns);
        let peak = Arc::new(AtomicU32::new(0));
        let peak_rt = Arc::clone(&peak);
        let callback = move |data: &[f32], _: &cpal::InputCallbackInfo| {
            let frames = data.len() / channels;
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
        let on_error = |e: cpal::Error| tracing::error!("audio input error: {e}");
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
        })
    }

    /// The loudest input sample since the last call (`0.0..`, 1.0 = full scale), for a
    /// level meter.
    pub fn take_peak(&self) -> f32 {
        f32::from_bits(self.peak.swap(0, Ordering::Relaxed))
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

    #[test]
    fn writer_drains_the_ring_into_a_wav_file() {
        let path = std::env::temp_dir().join(format!("nomus-rec-{}.wav", std::process::id()));
        let (mut tx, rx) = RingBuffer::new(64);
        let writer = Writer::spawn(rx, &path, 44_100, 0).unwrap();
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

    #[test]
    fn writer_skips_the_count_in() {
        let path = std::env::temp_dir().join(format!("nomus-skip-{}.wav", std::process::id()));
        let (mut tx, rx) = RingBuffer::new(64);
        let writer = Writer::spawn(rx, &path, 44_100, 4).unwrap();
        for i in 0..10 {
            tx.push(i as f32).unwrap();
        }
        assert_eq!(writer.finish().unwrap(), 3);
        let mut r = hound::WavReader::open(&path).unwrap();
        let got: Vec<f32> = r.samples::<f32>().map(Result::unwrap).collect();
        assert_eq!(got, [4.0, 5.0, 6.0, 7.0, 8.0, 9.0]);
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn an_unfinished_take_can_be_opened() {
        let path = std::env::temp_dir().join(format!("nomus-cut-{}.wav", std::process::id()));
        let (mut tx, rx) = RingBuffer::new(4096);
        let writer = Writer::spawn(rx, &path, 44_100, 0).unwrap();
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
