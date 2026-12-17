//! Playlist (song) compilation.

use std::sync::Arc;

use nomus_core::{Clip, ClipSource, Command, Note, Project};
use nomus_engine::{PlanVoice, RenderPlan, SampleData};

fn clip(track: u16, start: u32, length: u32, source: ClipSource) -> Clip {
    Clip {
        track,
        start,
        length,
        source,
    }
}

fn project() -> Project {
    let mut p = Project::with_default_kit();
    let pat = p.patterns[0].id;
    let kick = p.channels[0].id;
    // 4-step pattern: kick on step 0, a note on the snare channel at tick 36 lasting 2 steps.
    Command::SetPatternLength {
        pattern: pat,
        length: 4,
    }
    .apply(&mut p)
    .unwrap();
    Command::toggle_step(&p, pat, kick, 0)
        .unwrap()
        .apply(&mut p)
        .unwrap();
    Command::SetNotes {
        pattern: pat,
        channel: p.channels[1].id,
        notes: vec![Note {
            start: 36,
            length: 48,
            key: 60,
            velocity: 127,
        }],
    }
    .apply(&mut p)
    .unwrap();
    p
}

#[test]
fn empty_playlist_is_one_silent_bar() {
    let p = Project::with_default_kit();
    let plan = RenderPlan::compile_song(&p, &|_| None);
    assert_eq!(plan.length, 16);
    assert!(
        plan.channels
            .iter()
            .all(|c| c.steps.iter().all(|v| *v == 0.0))
    );
}

#[test]
fn pattern_clips_loop_and_land_at_their_offset() {
    let mut p = project();
    let pat = p.patterns[0].id;
    Command::SetClips(vec![clip(0, 2, 10, ClipSource::Pattern(pat))])
        .apply(&mut p)
        .unwrap();
    let plan = RenderPlan::compile_song(&p, &|_| None);
    assert_eq!(plan.length, 16, "rounded up to a bar");
    let kick: Vec<usize> = (0..16)
        .filter(|&i| plan.channels[0].steps[i] > 0.0)
        .collect();
    assert_eq!(kick, [2, 6, 10]);
    // Notes: pass starts at steps 2, 6, 10 -> ticks 48+36, 144+36, 240+36. The last is cut
    // at the clip end (step 12 = tick 288).
    let notes: Vec<(u32, u32)> = plan.channels[1]
        .notes
        .iter()
        .map(|n| (n.start, n.length))
        .collect();
    assert_eq!(notes, [(84, 48), (180, 48), (276, 12)]);
}

#[test]
fn loop_region_crops_the_song() {
    let mut p = project();
    let pat = p.patterns[0].id;
    Command::SetClips(vec![clip(0, 0, 32, ClipSource::Pattern(pat))])
        .apply(&mut p)
        .unwrap();
    Command::SetLoopRegion(Some((5, 13))).apply(&mut p).unwrap();
    let plan = RenderPlan::compile_song(&p, &|_| None);
    assert_eq!(plan.length, 8);
    let kick: Vec<usize> = (0..8)
        .filter(|&i| plan.channels[0].steps[i] > 0.0)
        .collect();
    // Kicks at song steps 8 and 12 -> region steps 3 and 7.
    assert_eq!(kick, [3, 7]);
}

#[test]
fn removed_patterns_leave_no_sound() {
    let mut p = project();
    let pat = p.patterns[0].id;
    Command::SetClips(vec![clip(0, 0, 4, ClipSource::Pattern(pat))])
        .apply(&mut p)
        .unwrap();
    let new = Command::new_pattern(&p);
    new.apply(&mut p).unwrap();
    Command::RemovePattern {
        pattern: pat,
        next_id: None,
    }
    .apply(&mut p)
    .unwrap();
    let plan = RenderPlan::compile_song(&p, &|_| None);
    assert!(plan.channels[0].steps.iter().all(|v| *v == 0.0));
}

#[test]
fn audio_clips_become_one_shot_sampler_channels() {
    let mut p = project();
    Command::SetClips(vec![clip(
        3,
        4,
        8,
        ClipSource::Audio {
            path: "loop.wav".into(),
        },
    )])
    .apply(&mut p)
    .unwrap();
    let sample = Arc::new(SampleData {
        left: vec![0.5; 10],
        right: vec![0.5; 10],
        sample_rate: 48_000,
    });
    let plan = RenderPlan::compile_song(&p, &|path| (path == "loop.wav").then(|| sample.clone()));
    assert_eq!(plan.channels.len(), p.channels.len() + 1);
    let audio = plan.channels.last().unwrap();
    assert!(matches!(audio.voice, PlanVoice::Sampler(Some(_))));
    let hits: Vec<usize> = (0..16).filter(|&i| audio.steps[i] > 0.0).collect();
    assert_eq!(hits, [4]);
}
