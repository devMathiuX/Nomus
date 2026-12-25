//! The audio output stream.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use nomus_engine::{DenormalGuard, Engine, EngineHandle};
use thiserror::Error;

use crate::moment::{Moment, device_latency};
use crate::watch::Watch;

/// Largest chunk the engine renders at once; device buffers are split into such chunks.
const CHUNK: usize = 1024;

/// Errors opening the audio output.
#[derive(Debug, Error)]
pub enum OutputError {
    /// No output device is available.
    #[error("no audio output device found")]
    NoDevice,
    /// The backend refused the configuration or stream.
    #[error("audio backend error: {0}")]
    Backend(String),
}

/// Called when the output device goes away (from any thread).
type OnLost = Arc<dyn Fn() + Send + Sync>;

/// Holds the engine for the audio callback. When its stream closes, the engine goes back,
/// to play on through another device.
struct Lent {
    engine: Option<Engine>,
    back: Sender<Engine>,
}

impl Drop for Lent {
    fn drop(&mut self) {
        if let Some(engine) = self.engine.take() {
            let _ = self.back.send(engine);
        }
    }
}

/// What the audio callback shares with the rest of the app.
#[derive(Clone)]
struct Status {
    /// Share of the callback's time in use, as `f32` bits.
    load: Arc<AtomicU32>,
    heard_start: Moment,
    /// The device is gone or its stream no longer valid.
    watch: Watch,
    on_lost: OnLost,
}

/// A running output stream. Dropping it stops audio.
pub struct AudioOutput {
    stream: Option<cpal::Stream>,
    sample_rate: u32,
    status: Status,
    lend: Sender<Engine>,
    /// Where the engine comes back when a stream closes.
    returned: Receiver<Engine>,
}

impl std::fmt::Debug for AudioOutput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AudioOutput")
            .field("sample_rate", &self.sample_rate)
            .finish_non_exhaustive()
    }
}

/// Opens the default output device at `sample_rate` and runs the engine on it. If that
/// fails, the engine goes back.
fn open(mut lent: Lent, sample_rate: u32, status: Status) -> Result<cpal::Stream, OutputError> {
    let host = cpal::default_host();
    let device = host.default_output_device().ok_or(OutputError::NoDevice)?;
    let supported = device
        .default_output_config()
        .map_err(|e| OutputError::Backend(e.to_string()))?;
    let mut config = supported.config();
    config.buffer_size = cpal::BufferSize::Default;
    // The engine, its samples and its plugins keep the rate they started with.
    config.sample_rate = sample_rate;
    let channels = usize::from(config.channels).max(1);
    tracing::info!(sample_rate, channels, "opening audio output");

    // Preallocated scratch, moved into the callback.
    let mut left = vec![0.0f32; CHUNK];
    let mut right = vec![0.0f32; CHUNK];
    let mut ftz: Option<DenormalGuard> = None;
    let Status {
        load,
        heard_start,
        watch,
        on_lost,
    } = status;
    let alive = watch.clone();

    let callback = move |data: &mut [f32], info: &cpal::OutputCallbackInfo| {
        let Some(engine) = lent.engine.as_mut() else {
            return;
        };
        alive.alive();
        if ftz.is_none() {
            ftz = Some(DenormalGuard::new());
        }
        let started = Instant::now();
        let frames = data.len() / channels;
        let at = info.timestamp();
        let latency = device_latency(at.callback, at.playback);
        engine.set_output_latency((latency.as_secs_f64() * f64::from(sample_rate)) as u32);
        for (i, chunk) in data.chunks_mut(CHUNK * channels).enumerate() {
            let n = chunk.len() / channels;
            let (l, r) = (&mut left[..n], &mut right[..n]);
            engine.process(l, r);
            if engine.take_started() {
                let frames = i * CHUNK + engine.latency();
                let after = Duration::from_secs_f64(frames as f64 / f64::from(sample_rate));
                heard_start.set(started + latency + after);
            }
            for (i, frame) in chunk.chunks_exact_mut(channels).enumerate() {
                if channels == 1 {
                    frame[0] = 0.5 * (l[i] + r[i]);
                } else {
                    frame[0] = l[i];
                    frame[1] = r[i];
                    for s in &mut frame[2..] {
                        *s = 0.0;
                    }
                }
            }
        }
        let budget = frames as f32 / sample_rate as f32;
        if budget > 0.0 {
            let used = started.elapsed().as_secs_f32() / budget;
            load.store(used.to_bits(), Ordering::Relaxed);
        }
    };
    let on_error = move |e: cpal::Error| {
        if watch.failed("output", &e) {
            on_lost();
        }
    };
    let stream = device
        .build_output_stream::<f32, _, _>(config, callback, on_error, Some(Duration::from_secs(2)))
        .map_err(|e| OutputError::Backend(e.to_string()))?;
    stream
        .play()
        .map_err(|e| OutputError::Backend(e.to_string()))?;
    Ok(stream)
}

impl AudioOutput {
    /// Opens the default output device and starts the engine on its audio thread.
    /// `on_lost` is called if the device goes away later, from any thread; see
    /// [`AudioOutput::is_lost`].
    pub fn start(
        on_lost: impl Fn() + Send + Sync + 'static,
    ) -> Result<(Self, EngineHandle), OutputError> {
        let device = cpal::default_host()
            .default_output_device()
            .ok_or(OutputError::NoDevice)?;
        let sample_rate = device
            .default_output_config()
            .map_err(|e| OutputError::Backend(e.to_string()))?
            .sample_rate();
        let (engine, handle) = Engine::new(sample_rate as f32);
        let (lend, returned) = channel();
        let mut output = Self {
            stream: None,
            sample_rate,
            status: Status {
                load: Arc::new(AtomicU32::new(0)),
                heard_start: Moment::default(),
                watch: Watch::default(),
                on_lost: Arc::new(on_lost),
            },
            lend,
            returned,
        };
        output.run(engine)?;
        Ok((output, handle))
    }

    fn run(&mut self, engine: Engine) -> Result<(), OutputError> {
        self.status.watch.set_lost(false);
        let lent = Lent {
            engine: Some(engine),
            back: self.lend.clone(),
        };
        let opened = open(lent, self.sample_rate, self.status.clone());
        if opened.is_err() {
            self.status.watch.set_lost(true);
        }
        self.stream = Some(opened?);
        Ok(())
    }

    /// Whether the output device went away (unplugged, or another one became the
    /// default). Nothing plays until [`AudioOutput::reopen`] succeeds.
    pub fn is_lost(&self) -> bool {
        self.status.watch.is_lost()
    }

    /// Goes on playing through the current default output device, with the engine as it
    /// was. On an error, try again later.
    pub fn reopen(&mut self) -> Result<(), OutputError> {
        // The engine comes back once the stream is closed.
        self.stream = None;
        let engine = self
            .returned
            .recv_timeout(Duration::from_secs(2))
            .map_err(|_| OutputError::Backend("the old stream does not close".into()))?;
        self.run(engine)
    }

    /// Device sample rate in Hz.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// When the listener hears the transport start, after each time it does (count-in
    /// included).
    pub fn heard_start(&self) -> Moment {
        self.status.heard_start.clone()
    }

    /// Fraction of the real-time budget the last callback used (`0.0..`, 1.0 = overload).
    pub fn load(&self) -> f32 {
        f32::from_bits(self.status.load.load(Ordering::Relaxed))
    }
}
