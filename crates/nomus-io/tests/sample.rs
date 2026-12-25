//! Decoding and resampling tests using WAV files written with `hound`.

use std::path::{Path, PathBuf};

use nomus_io::{is_audio_file, load_sample};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("nomus-io-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_wav(path: &Path, channels: u16, rate: u32, frames: &[Vec<f32>]) {
    let spec = hound::WavSpec {
        channels,
        sample_rate: rate,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(path, spec).unwrap();
    for f in frames {
        for &s in f {
            w.write_sample((s * 32767.0) as i16).unwrap();
        }
    }
    w.finalize().unwrap();
}

#[test]
fn decodes_stereo_wav_at_native_rate() {
    let dir = temp_dir("stereo");
    let path = dir.join("s.wav");
    let frames: Vec<Vec<f32>> = (0..480).map(|i| vec![i as f32 / 960.0, -0.25]).collect();
    write_wav(&path, 2, 48_000, &frames);
    let s = load_sample(&path, 48_000).unwrap();
    assert_eq!(s.len(), 480);
    assert_eq!(s.sample_rate, 48_000);
    assert!((s.left[240] - 0.25).abs() < 1e-3, "{}", s.left[240]);
    assert!((s.right[10] + 0.25).abs() < 1e-3);
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn mono_is_duplicated() {
    let dir = temp_dir("mono");
    let path = dir.join("m.wav");
    let frames: Vec<Vec<f32>> = (0..100).map(|_| vec![0.5]).collect();
    write_wav(&path, 1, 48_000, &frames);
    let s = load_sample(&path, 48_000).unwrap();
    assert_eq!(s.left, s.right);
    assert!((s.left[50] - 0.5).abs() < 1e-3);
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn resamples_to_target_rate() {
    let dir = temp_dir("resample");
    let path = dir.join("r.wav");
    // One second of a 441 Hz sine at 44.1 kHz.
    let frames: Vec<Vec<f32>> = (0..44_100)
        .map(|i| vec![0.5 * (i as f32 * 441.0 * std::f32::consts::TAU / 44_100.0).sin()])
        .collect();
    write_wav(&path, 1, 44_100, &frames);
    let s = load_sample(&path, 48_000).unwrap();
    assert_eq!(s.sample_rate, 48_000);
    assert!(s.len().abs_diff(48_000) <= 2, "{}", s.len());
    // Peak level is preserved in the middle of the clip.
    let peak = s.left[10_000..38_000]
        .iter()
        .fold(0.0f32, |m, v| m.max(v.abs()));
    assert!((peak - 0.5).abs() < 0.02, "{peak}");
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn garbage_and_missing_files_error() {
    let dir = temp_dir("garbage");
    let path = dir.join("g.wav");
    std::fs::write(&path, b"definitely not audio").unwrap();
    assert!(load_sample(&path, 48_000).is_err());
    assert!(load_sample(&dir.join("missing.wav"), 48_000).is_err());
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn audio_extension_filter() {
    assert!(is_audio_file(Path::new("a/kick.WAV")));
    assert!(is_audio_file(Path::new("x.flac")));
    assert!(!is_audio_file(Path::new("x.nomus")));
    assert!(!is_audio_file(Path::new("noext")));
}

/// A copy or download that stopped half way still plays what is there.
#[test]
fn cut_off_file_keeps_what_decodes() {
    let dir = temp_dir("cut");
    let path = dir.join("c.wav");
    let frames: Vec<Vec<f32>> = (0..48_000).map(|_| vec![0.5, 0.5]).collect();
    write_wav(&path, 2, 48_000, &frames);
    let bytes = std::fs::read(&path).unwrap();
    std::fs::write(&path, &bytes[..=bytes.len() / 2]).unwrap();
    let s = load_sample(&path, 48_000).unwrap();
    assert!((20_000..=24_000).contains(&s.len()), "{}", s.len());
    std::fs::remove_dir_all(dir).ok();
}
