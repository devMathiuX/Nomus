//! Export round trips: WAV through `hound`, FLAC through the sample loader (symphonia).

use nomus_core::{Command, Project};
use nomus_engine::RenderPlan;
use nomus_io::{
    BitDepth, Container, ExportError, ExportJob, export, export_stems, export_wav, load_sample,
    write_flac, write_wav,
};

fn temp(name: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("nomus-export-{name}-{}.wav", std::process::id()))
}

#[test]
fn every_depth_round_trips() {
    let left: Vec<f32> = (0..1000).map(|i| (i as f32 / 1000.0) - 0.5).collect();
    let right: Vec<f32> = left.iter().map(|v| -v).collect();
    for depth in BitDepth::ALL {
        let path = temp(depth.label());
        write_wav(&path, &left, &right, 48_000, depth).unwrap();
        let mut r = hound::WavReader::open(&path).unwrap();
        let spec = r.spec();
        assert_eq!(spec.channels, 2);
        assert_eq!(spec.sample_rate, 48_000);
        let samples: Vec<f32> = match depth {
            BitDepth::Float32 => r.samples::<f32>().map(Result::unwrap).collect(),
            BitDepth::Int24 => r
                .samples::<i32>()
                .map(|s| s.unwrap() as f32 / 8_388_607.0)
                .collect(),
            BitDepth::Int16 => r
                .samples::<i32>()
                .map(|s| s.unwrap() as f32 / 32_767.0)
                .collect(),
        };
        assert_eq!(samples.len(), 2000);
        let tol = match depth {
            BitDepth::Float32 => 0.0,
            BitDepth::Int24 => 1e-6,
            BitDepth::Int16 => 1e-4,
        };
        for (i, (l, r)) in left.iter().zip(&right).enumerate() {
            assert!((samples[2 * i] - l).abs() <= tol, "{depth:?} L{i}");
            assert!((samples[2 * i + 1] - r).abs() <= tol, "{depth:?} R{i}");
        }
        std::fs::remove_file(&path).ok();
        assert!(!path.with_extension("wav.tmp").exists());
    }
}

#[test]
fn integer_exports_clip_instead_of_wrapping() {
    let path = temp("clip");
    write_wav(&path, &[2.0, -2.0], &[1.0, -1.0], 48_000, BitDepth::Int16).unwrap();
    let s: Vec<i16> = hound::WavReader::open(&path)
        .unwrap()
        .samples::<i16>()
        .map(Result::unwrap)
        .collect();
    assert!(s[0] > 32_000 && s[2] < -32_000, "{s:?}");
    std::fs::remove_file(&path).ok();
}

#[test]
fn pattern_export_has_body_and_silent_tail() {
    let mut p = Project::with_default_kit();
    let pat = p.patterns[0].id;
    let kick = p.channels[0].id;
    Command::toggle_step(&p, pat, kick, 15)
        .unwrap()
        .apply(&mut p)
        .unwrap();
    let job = ExportJob {
        plan: RenderPlan::compile(&p, pat),
        sample_rate: 48_000,
        loops: 2,
        tail_seconds: 2.0,
        depth: BitDepth::Float32,
        container: Container::Wav,
    };
    // 2 bars at 120 BPM = 4 s, plus 2 s tail.
    assert_eq!(job.frames(), 6 * 48_000);
    let path = temp("pattern");
    assert_eq!(export_wav(&path, &job).unwrap(), 6 * 48_000);
    let s: Vec<f32> = hound::WavReader::open(&path)
        .unwrap()
        .samples::<f32>()
        .map(Result::unwrap)
        .collect();
    // The kick on the last step of pass 2 rings into the tail, but no third pass starts:
    // the final second is silent.
    let last_second = &s[s.len() - 2 * 48_000..];
    assert!(last_second.iter().all(|v| v.abs() < 1e-4));
    let step = 6_000; // samples per step at 120 BPM / 48 kHz
    let tail_start = 2 * (4 * 48_000);
    assert!(
        s[tail_start - 2 * step + 200..tail_start]
            .iter()
            .any(|v| v.abs() > 0.05)
    );
    std::fs::remove_file(&path).ok();
}

#[test]
fn flac_round_trips_losslessly_at_24_bit() {
    let left: Vec<f32> = (0..20_000).map(|i| (i as f32 * 0.01).sin() * 0.8).collect();
    let right: Vec<f32> = left.iter().map(|v| -v * 0.5).collect();
    let path = temp("flac24").with_extension("flac");
    write_flac(&path, &left, &right, 48_000, BitDepth::Int24).unwrap();
    let wav_size = left.len() * 2 * 3;
    let flac_size = std::fs::metadata(&path).unwrap().len() as usize;
    assert!(flac_size < wav_size, "compressed: {flac_size} < {wav_size}");
    let s = load_sample(&path, 48_000).unwrap();
    assert_eq!(s.left.len(), left.len());
    let lsb = 1.0 / 8_388_607.0;
    for (i, (a, b)) in s.left.iter().zip(&left).enumerate() {
        assert!((a - b).abs() <= 2.0 * lsb, "left[{i}]: {a} vs {b}");
    }
    for (a, b) in s.right.iter().zip(&right) {
        assert!((a - b).abs() <= 2.0 * lsb);
    }
    std::fs::remove_file(&path).ok();
}

#[test]
fn flac_rejects_float_samples() {
    let path = temp("flac-float").with_extension("flac");
    assert!(matches!(
        write_flac(&path, &[0.0], &[0.0], 48_000, BitDepth::Float32),
        Err(ExportError::Unsupported { .. })
    ));
    let p = Project::with_default_kit();
    let job = ExportJob {
        plan: RenderPlan::compile(&p, p.patterns[0].id),
        sample_rate: 48_000,
        loops: 1,
        tail_seconds: 0.0,
        depth: BitDepth::Float32,
        container: Container::Flac,
    };
    assert!(export(&path, &job).is_err());
    assert!(!path.exists());
}

#[test]
fn stems_write_one_file_per_used_track() {
    let mut p = Project::with_default_kit();
    let pat = p.patterns[0].id;
    let kick = p.channels[0].id;
    Command::toggle_step(&p, pat, kick, 0)
        .unwrap()
        .apply(&mut p)
        .unwrap();
    Command::SetChannelInsert {
        channel: kick,
        insert: 2,
    }
    .apply(&mut p)
    .unwrap();
    let dir = std::env::temp_dir().join(format!("nomus-stems-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let job = ExportJob {
        plan: RenderPlan::compile(&p, pat),
        sample_rate: 48_000,
        loops: 1,
        tail_seconds: 0.5,
        depth: BitDepth::Int24,
        container: Container::Wav,
    };
    let names = |t: u8| {
        if t == 0 {
            "Master".to_owned()
        } else {
            format!("Insert/{t}")
        }
    };
    let files = export_stems(&dir, "My song", &job, names).unwrap();
    let names: Vec<_> = files
        .iter()
        .map(|f| f.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    // Snare and hat stay on the master; the kick goes to insert 2.
    assert_eq!(
        names,
        ["My song - 00 Master.wav", "My song - 02 Insert_2.wav"]
    );
    for f in &files {
        assert_eq!(
            hound::WavReader::open(f).unwrap().spec().bits_per_sample,
            24
        );
    }
    std::fs::remove_dir_all(&dir).ok();
}
