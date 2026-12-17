//! The audio output stream.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use nomus_engine::{DenormalGuard, Engine, EngineHandle};
use thiserror::Error;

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

/// A running output stream. Dropping it stops audio.
pub struct AudioOutput {
    _stream: cpal::Stream,
    sample_rate: u32,
    load: Arc<AtomicU32>,
}

impl std::fmt::Debug for AudioOutput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AudioOutput")
            .field("sample_rate", &self.sample_rate)
            .finish_non_exhaustive()
    }
}

impl AudioOutput {
    /// Opens the default output device and starts the engine on its audio thread.
    pub fn start() -> Result<(Self, EngineHandle), OutputError> {
        let host = cpal::default_host();
        let device = host.default_output_device().ok_or(OutputError::NoDevice)?;
        let supported = device
            .default_output_config()
            .map_err(|e| OutputError::Backend(e.to_string()))?;
        let mut config = supported.config();
        config.buffer_size = cpal::BufferSize::Default;
        let sample_rate = config.sample_rate;
        let channels = usize::from(config.channels).max(1);
        tracing::info!(sample_rate, channels, "opening audio output");

        let (mut engine, handle) = Engine::new(sample_rate as f32);
        let load = Arc::new(AtomicU32::new(0));
        let load_rt = Arc::clone(&load);
        // Preallocated scratch, moved into the callback.
        let mut left = vec![0.0f32; CHUNK];
        let mut right = vec![0.0f32; CHUNK];
        let mut ftz: Option<DenormalGuard> = None;

        let callback = move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
            if ftz.is_none() {
                ftz = Some(DenormalGuard::new());
            }
            let started = Instant::now();
            let frames = data.len() / channels;
            for chunk in data.chunks_mut(CHUNK * channels) {
                let n = chunk.len() / channels;
                let (l, r) = (&mut left[..n], &mut right[..n]);
                engine.process(l, r);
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
                load_rt.store(used.to_bits(), Ordering::Relaxed);
            }
        };
        let on_error = |e: cpal::Error| tracing::error!("audio stream error: {e}");
        let stream = device
            .build_output_stream::<f32, _, _>(
                config,
                callback,
                on_error,
                Some(Duration::from_secs(2)),
            )
            .map_err(|e| OutputError::Backend(e.to_string()))?;
        stream
            .play()
            .map_err(|e| OutputError::Backend(e.to_string()))?;
        Ok((
            Self {
                _stream: stream,
                sample_rate,
                load,
            },
            handle,
        ))
    }

    /// Device sample rate in Hz.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Fraction of the real-time budget the last callback used (`0.0..`, 1.0 = overload).
    pub fn load(&self) -> f32 {
        f32::from_bits(self.load.load(Ordering::Relaxed))
    }
}
