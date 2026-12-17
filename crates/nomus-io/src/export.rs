//! Offline mixdown to WAV (hound).

use std::path::{Path, PathBuf};

use nomus_engine::{RenderPlan, render_offline_steps};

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
/// (temporary file, then rename). Returns the number of frames written.
pub fn export_wav(path: &Path, job: &ExportJob) -> Result<usize, ExportError> {
    let frames = job.frames();
    let steps = u64::from(job.plan.length) * u64::from(job.loops.max(1));
    let (left, right) =
        render_offline_steps(job.plan.clone(), job.sample_rate as f32, frames, 512, steps);
    write_wav(path, &left, &right, job.sample_rate, job.depth)?;
    Ok(left.len())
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
