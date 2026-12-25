//! Audio file decoding (symphonia) and sample-rate conversion (rubato).

use std::fs::File;
use std::path::{Path, PathBuf};

use nomus_dsp::SampleData;
use rubato::audioadapter::Adapter;
use rubato::audioadapter_buffers::direct::SequentialSliceOfVecs;
use rubato::{Fft, FixedSync, Resampler};
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
use symphonia::core::io::{MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::meta::MetadataOptions;

/// File extensions the browser shows and [`load_sample`] is expected to decode.
pub const AUDIO_EXTENSIONS: &[&str] = &["wav", "flac", "ogg", "mp3", "aif", "aiff"];

/// Longest sample accepted, in seconds. Longer files are truncated.
pub const MAX_SAMPLE_SECONDS: u32 = 1800;

/// Why a sample could not be loaded.
#[derive(Debug, thiserror::Error)]
pub enum SampleError {
    /// The file could not be opened.
    #[error("cannot open {path}: {source}")]
    Io {
        /// File path.
        path: PathBuf,
        /// Underlying error.
        source: std::io::Error,
    },
    /// The format or codec is unsupported or the data is corrupt.
    #[error("cannot decode {path}: {message}")]
    Decode {
        /// File path.
        path: PathBuf,
        /// Decoder message.
        message: String,
    },
    /// Sample-rate conversion failed.
    #[error("cannot resample {path}: {message}")]
    Resample {
        /// File path.
        path: PathBuf,
        /// Resampler message.
        message: String,
    },
}

/// `true` if `path` has one of the [`AUDIO_EXTENSIONS`].
pub fn is_audio_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| AUDIO_EXTENSIONS.iter().any(|x| x.eq_ignore_ascii_case(e)))
}

/// Decodes `path` to stereo `f32` at `target_rate` Hz.
///
/// Mono files are duplicated to both channels; files with more than two channels keep the
/// first two. This allocates and does I/O: never call it on the audio thread.
pub fn load_sample(path: &Path, target_rate: u32) -> Result<SampleData, SampleError> {
    let (channels, rate) = decode(path)?;
    let (mut left, mut right) = match channels.len() {
        0 => (Vec::new(), Vec::new()),
        1 => {
            let l = channels.into_iter().next().unwrap_or_default();
            (l.clone(), l)
        }
        _ => {
            let mut it = channels.into_iter();
            (it.next().unwrap_or_default(), it.next().unwrap_or_default())
        }
    };
    if rate != target_rate && !left.is_empty() && target_rate > 0 {
        (left, right) = resample(path, &[left, right], rate, target_rate)?;
    }
    Ok(SampleData {
        left,
        right,
        sample_rate: if target_rate > 0 { target_rate } else { rate },
    })
}

fn decode_err(path: &Path, e: impl std::fmt::Display) -> SampleError {
    SampleError::Decode {
        path: path.to_path_buf(),
        message: e.to_string(),
    }
}

/// Decodes to planar channels at the file's own rate.
fn decode(path: &Path) -> Result<(Vec<Vec<f32>>, u32), SampleError> {
    let file = File::open(path).map_err(|source| SampleError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let mss = MediaSourceStream::new(Box::new(file), MediaSourceStreamOptions::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    let mut format = symphonia::default::get_probe()
        .probe(
            &hint,
            mss,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(|e| decode_err(path, e))?;
    let track = format
        .default_track(TrackType::Audio)
        .ok_or_else(|| decode_err(path, "no audio track"))?;
    let params = track
        .codec_params
        .as_ref()
        .and_then(|p| p.audio())
        .ok_or_else(|| decode_err(path, "no audio codec parameters"))?;
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(params, &AudioDecoderOptions::default())
        .map_err(|e| decode_err(path, e))?;
    let track_id = track.id;

    let mut channels: Vec<Vec<f32>> = Vec::new();
    let mut rate = 0u32;
    let mut interleaved: Vec<f32> = Vec::new();
    let mut max_frames = usize::MAX;
    loop {
        let packet = match format.next_packet() {
            Ok(Some(p)) => p,
            Ok(None) => break,
            // Cut short or followed by junk: keep what there is, like every player does.
            Err(e) if channels.iter().any(|c| !c.is_empty()) => {
                tracing::warn!(path = %path.display(), error = %e, "audio file ends early");
                break;
            }
            Err(e) => return Err(decode_err(path, e)),
        };
        if packet.track_id != track_id {
            continue;
        }
        let buf = match decoder.decode(&packet) {
            Ok(b) => b,
            // A corrupt packet: skip it, like every player does.
            Err(SymphoniaError::DecodeError(_)) => continue,
            Err(e) => return Err(decode_err(path, e)),
        };
        let n_ch = buf.spec().channels().count().max(1);
        if channels.is_empty() {
            rate = buf.spec().rate();
            channels = vec![Vec::new(); n_ch.min(2)];
            max_frames = rate as usize * MAX_SAMPLE_SECONDS as usize;
        }
        interleaved.resize(buf.samples_interleaved(), 0.0);
        buf.copy_to_slice_interleaved(&mut interleaved);
        for frame in interleaved.chunks_exact(n_ch) {
            for (c, out) in channels.iter_mut().enumerate() {
                // The channel count can drop inside a file (joined MP3s).
                out.push(frame[c.min(n_ch - 1)]);
            }
        }
        if channels[0].len() >= max_frames {
            for c in &mut channels {
                c.truncate(max_frames);
            }
            break;
        }
    }
    if rate == 0 {
        return Err(decode_err(path, "no audio decoded"));
    }
    Ok((channels, rate))
}

fn resample(
    path: &Path,
    input: &[Vec<f32>],
    from: u32,
    to: u32,
) -> Result<(Vec<f32>, Vec<f32>), SampleError> {
    let err = |e: &dyn std::fmt::Display| SampleError::Resample {
        path: path.to_path_buf(),
        message: e.to_string(),
    };
    let frames = input[0].len();
    let adapter = SequentialSliceOfVecs::new(input, 2, frames).map_err(|e| err(&e))?;
    let mut rs = Fft::<f32>::new(from as usize, to as usize, 1024, 2, FixedSync::Input)
        .map_err(|e| err(&e))?;
    let out = rs
        .process_all(&adapter, frames, None)
        .map_err(|e| err(&e))?;
    let n = out.frames();
    let left = (0..n)
        .map(|f| out.read_sample(0, f).unwrap_or(0.0))
        .collect();
    let right = (0..n)
        .map(|f| out.read_sample(1, f).unwrap_or(0.0))
        .collect();
    Ok((left, right))
}
