//! Offline mixdown to WAV (hound) or FLAC (flacenc).

use std::path::{Path, PathBuf};

use nomus_engine::{NoPlugins, OfflinePlugins, RenderPlan, render_offline_with};

/// Sample format of an exported WAV file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BitDepth {
    /// 16-bit integer with TPDF dither.
    Int16,
    /// 24-bit integer.
    #[default]
    Int24,
    /// 32-bit float (no clipping).
    Float32,
}

impl BitDepth {
    /// All depths, for pickers.
    pub const ALL: [Self; 3] = [Self::Int16, Self::Int24, Self::Float32];

    /// Human-readable label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Int16 => "16-bit",
            Self::Int24 => "24-bit",
            Self::Float32 => "32-bit float",
        }
    }
}

/// File type of an export.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Container {
    /// RIFF WAVE.
    #[default]
    Wav,
    /// Lossless FLAC (16- or 24-bit integer only).
    Flac,
}

impl Container {
    /// File extension, without the dot.
    pub fn extension(self) -> &'static str {
        match self {
            Self::Wav => "wav",
            Self::Flac => "flac",
        }
    }
}

/// Why an export failed.
#[derive(Debug, thiserror::Error)]
pub enum ExportError {
    /// Writing the file failed.
    #[error("cannot write {path}: {message}")]
    Write {
        /// Target path.
        path: PathBuf,
        /// Underlying error.
        message: String,
    },
    /// The sample format cannot be stored in the container (FLAC has no float samples).
    #[error("{container:?} cannot store {depth:?} samples")]
    Unsupported {
        /// Requested container.
        container: Container,
        /// Requested depth.
        depth: BitDepth,
    },
}

/// What to render.
#[derive(Debug, Clone)]
pub struct ExportJob {
    /// Compiled plan (samples resolved).
    pub plan: RenderPlan,
    /// Output sample rate in Hz.
    pub sample_rate: u32,
    /// Number of times the pattern plays.
    pub loops: u32,
    /// Seconds appended after the last pass so voices can ring out.
    pub tail_seconds: f32,
    /// Sample format.
    pub depth: BitDepth,
    /// File type.
    pub container: Container,
}

impl ExportJob {
    /// Total frames rendered: `loops` passes through the pattern plus the tail.
    pub fn frames(&self) -> usize {
        let step_seconds = 60.0 / f64::from(self.plan.bpm.max(1.0)) / 4.0;
        let body = step_seconds * f64::from(self.plan.length) * f64::from(self.loops.max(1));
        let total = body + f64::from(self.tail_seconds.max(0.0));
        (total * f64::from(self.sample_rate)).ceil() as usize
    }
}

/// Renders `job` with the live engine code path and writes it to `path` atomically
/// (temporary file, then rename) in the job's container. Returns the frames written.
/// Plugin channels stay silent; see [`export_with`].
pub fn export(path: &Path, job: &ExportJob) -> Result<usize, ExportError> {
    export_with(path, job, &mut NoPlugins)
}

/// [`export`] with plugin channels rendered by fresh instances from `plugins`.
pub fn export_with(
    path: &Path,
    job: &ExportJob,
    plugins: &mut dyn OfflinePlugins,
) -> Result<usize, ExportError> {
    if job.container == Container::Flac && job.depth == BitDepth::Float32 {
        return Err(ExportError::Unsupported {
            container: job.container,
            depth: job.depth,
        });
    }
    let frames = job.frames();
    let steps = u64::from(job.plan.length) * u64::from(job.loops.max(1));
    let (left, right) = render_offline_with(
        job.plan.clone(),
        job.sample_rate as f32,
        frames,
        512,
        Some(steps),
        plugins,
    );
    match job.container {
        Container::Wav => write_wav(path, &left, &right, job.sample_rate, job.depth)?,
        Container::Flac => write_flac(path, &left, &right, job.sample_rate, job.depth)?,
    }
    Ok(left.len())
}

/// Exports one file per mixer track that receives audible channels (see
/// [`RenderPlan::stem_tracks`]) into `dir`, named `"{base} - {nn} {name}.{ext}"` where
/// `name_of` names each track. Returns the paths written, in track order. Plugin
/// channels stay silent; see [`export_stems_with`].
pub fn export_stems(
    dir: &Path,
    base: &str,
    job: &ExportJob,
    name_of: impl Fn(u8) -> String,
) -> Result<Vec<PathBuf>, ExportError> {
    export_stems_with(dir, base, job, name_of, &mut NoPlugins)
}

/// [`export_stems`] with plugin channels rendered by fresh instances from `plugins`
/// (new ones for every stem).
pub fn export_stems_with(
    dir: &Path,
    base: &str,
    job: &ExportJob,
    name_of: impl Fn(u8) -> String,
    plugins: &mut dyn OfflinePlugins,
) -> Result<Vec<PathBuf>, ExportError> {
    let mut written = Vec::new();
    for track in job.plan.stem_tracks() {
        let file = format!(
            "{} - {track:02} {}.{}",
            sanitize(base),
            sanitize(&name_of(track)),
            job.container.extension()
        );
        let path = dir.join(file);
        export_with(
            &path,
            &ExportJob {
                plan: job.plan.stem(track),
                ..job.clone()
            },
            plugins,
        )?;
        written.push(path);
    }
    Ok(written)
}

/// Keeps a file-name part portable: letters, digits, space, `-` and `_`.
fn sanitize(s: &str) -> String {
    let out: String = s
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, ' ' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let out = out.trim();
    if out.is_empty() {
        "untitled".to_owned()
    } else {
        out.to_owned()
    }
}

/// [`export`] for a WAV job (kept for callers that only write WAV).
pub fn export_wav(path: &Path, job: &ExportJob) -> Result<usize, ExportError> {
    export(
        path,
        &ExportJob {
            container: Container::Wav,
            ..job.clone()
        },
    )
}

/// Writes stereo `left`/`right` to a FLAC file at `path` atomically. `depth` must be
/// 16- or 24-bit; 16-bit is TPDF-dithered like WAV.
pub fn write_flac(
    path: &Path,
    left: &[f32],
    right: &[f32],
    sample_rate: u32,
    depth: BitDepth,
) -> Result<(), ExportError> {
    use flacenc::component::BitRepr;
    use flacenc::error::Verify;

    let err = |e: &dyn std::fmt::Display| ExportError::Write {
        path: path.to_path_buf(),
        message: e.to_string(),
    };
    let (bits, full_scale) = match depth {
        BitDepth::Int16 => (16, 32_767.0),
        BitDepth::Int24 => (24, 8_388_607.0),
        BitDepth::Float32 => {
            return Err(ExportError::Unsupported {
                container: Container::Flac,
                depth,
            });
        }
    };
    let mut dither = Tpdf(0x9E37_79B9);
    let mut samples = Vec::with_capacity(left.len() * 2);
    for (&l, &r) in left.iter().zip(right) {
        for s in [l, r] {
            let d = if depth == BitDepth::Int16 {
                dither.next()
            } else {
                0.0
            };
            samples.push(quantize(s, full_scale, d));
        }
    }
    let config = flacenc::config::Encoder::default()
        .into_verified()
        .map_err(|(_, e)| err(&e))?;
    let source = flacenc::source::MemSource::from_samples(&samples, 2, bits, sample_rate as usize);
    let stream = flacenc::encode_with_fixed_block_size(&config, source, config.block_size)
        .map_err(|e| err(&e))?;
    let mut sink = flacenc::bitsink::ByteSink::new();
    stream.write(&mut sink).map_err(|e| err(&e))?;
    let mut bytes = sink.as_slice().to_vec();
    fix_min_block_size(&mut bytes);
    let tmp = path.with_extension("flac.tmp");
    std::fs::write(&tmp, &bytes)
        .and_then(|()| std::fs::rename(&tmp, path))
        .map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            err(&e)
        })
}

/// Writes stereo `left`/`right` to a WAV file at `path` atomically.
pub fn write_wav(
    path: &Path,
    left: &[f32],
    right: &[f32],
    sample_rate: u32,
    depth: BitDepth,
) -> Result<(), ExportError> {
    let err = |e: &dyn std::fmt::Display| ExportError::Write {
        path: path.to_path_buf(),
        message: e.to_string(),
    };
    let (bits, format) = match depth {
        BitDepth::Int16 => (16, hound::SampleFormat::Int),
        BitDepth::Int24 => (24, hound::SampleFormat::Int),
        BitDepth::Float32 => (32, hound::SampleFormat::Float),
    };
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate,
        bits_per_sample: bits,
        sample_format: format,
    };
    let tmp = path.with_extension("wav.tmp");
    let result = (|| -> Result<(), hound::Error> {
        let mut w = hound::WavWriter::create(&tmp, spec)?;
        let mut dither = Tpdf(0x9E37_79B9);
        for (&l, &r) in left.iter().zip(right) {
            for s in [l, r] {
                match depth {
                    BitDepth::Float32 => w.write_sample(s)?,
                    BitDepth::Int24 => w.write_sample(quantize(s, 8_388_607.0, 0.0))?,
                    BitDepth::Int16 => {
                        w.write_sample(quantize(s, 32_767.0, dither.next()) as i16)?;
                    }
                }
            }
        }
        w.finalize()
    })();
    if let Err(e) = result {
        let _ = std::fs::remove_file(&tmp);
        return Err(err(&e));
    }
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        err(&e)
    })
}

/// flacenc records the shorter final block as STREAMINFO's minimum block size. The FLAC
/// format excludes the last block from that field, and decoders (symphonia among them)
/// reject such files, so set the minimum to the fixed block size.
fn fix_min_block_size(bytes: &mut [u8]) {
    // "fLaC", then the STREAMINFO header (type 0, length 34), then min and max block size.
    if bytes.len() >= 12 && &bytes[..4] == b"fLaC" && matches!(bytes[4], 0x00 | 0x80) {
        let max = [bytes[10], bytes[11]];
        bytes[8..10].copy_from_slice(&max);
    }
}

/// Scales, adds dither (in LSBs), rounds and clamps to the integer range.
fn quantize(s: f32, full_scale: f32, dither: f32) -> i32 {
    let v = (s.clamp(-1.0, 1.0) * full_scale + dither).round();
    v.clamp(-full_scale - 1.0, full_scale) as i32
}

/// Triangular-PDF dither in LSBs (sum of two uniform values in `-0.5..0.5`).
struct Tpdf(u32);

impl Tpdf {
    fn uniform(&mut self) -> f32 {
        // xorshift32
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 as f32 / u32::MAX as f32 - 0.5
    }

    fn next(&mut self) -> f32 {
        self.uniform() + self.uniform()
    }
}
