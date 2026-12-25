//! Playlist (song) compilation.

use std::sync::Arc;

use nomus_core::{Clip, ClipSource, Command, Note, Project, TICKS_PER_STEP};
use nomus_engine::{PlanVoice, RenderPlan, SampleData};

fn clip(track: u16, start: u32, length: u32, source: ClipSource) -> Clip {
    Clip {
        track,
        start,
        length,
        source,
        ..Default::default()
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
    assert!(audio.steps.iter().all(|v| *v == 0.0));
    let n = audio.notes[0];
    assert_eq!(
        (n.start, n.length),
        (4 * TICKS_PER_STEP, 8 * TICKS_PER_STEP)
    );
    assert_eq!(audio.clips[0].offset, 0);

    // Starting inside the clip (the song position marker at step 6) plays the file from
    // the matching point: 2 steps at 120 BPM = 0.25 s = 12 000 frames.
    let plan = RenderPlan::compile_song_range(&p, (6, 16), &|path| {
        (path == "loop.wav").then(|| sample.clone())
    });
    let audio = plan.channels.last().unwrap();
    let n = audio.notes[0];
    assert_eq!((n.start, n.length), (0, 6 * TICKS_PER_STEP));
    assert_eq!(audio.clips[0].offset, 12_000);
}

#[test]
fn sliced_audio_clips_keep_gain_fades_and_their_place_in_the_file() {
    let mut p = project();
    let mut c = clip(
        0,
        0,
        16,
        ClipSource::Audio {
            path: "loop.wav".into(),
        },
    );
    c.gain = -60; // −6 dB
    c.fade_in = 24;
    c.fade_out = 48;
    let (left, right) = c.split(4).unwrap();
    assert_eq!((left.length, left.fade_out, left.fade_in), (4, 0, 24));
    assert_eq!((right.start, right.offset, right.fade_in), (4, 4, 0));
    Command::SetClips(vec![right]).apply(&mut p).unwrap();
    let sample = Arc::new(SampleData {
        left: vec![0.5; 10],
        right: vec![0.5; 10],
        sample_rate: 48_000,
    });
    let plan = RenderPlan::compile_song(&p, &|_| Some(sample.clone()));
    let audio = plan.channels.last().unwrap();
    // 4 steps into the file at 120 BPM = 0.5 s = 24 000 frames.
    assert_eq!(audio.clips[0].offset, 24_000);
    assert!((audio.gain_l - 0.501).abs() < 0.01, "{}", audio.gain_l);
    assert_eq!(audio.clips[0].fade_out, 48);
    assert_eq!(audio.clips[0].total, 12 * TICKS_PER_STEP);
}

#[test]
fn muted_clips_and_tracks_are_silent() {
    use nomus_core::PlaylistTrack;
    let mut p = project();
    let audio = |track| {
        clip(
            track,
            0,
            8,
            ClipSource::Audio {
                path: "a.wav".into(),
            },
        )
    };
    let mut muted = audio(0);
    muted.muted = true;
    Command::SetClips(vec![muted, audio(1), audio(2)])
        .apply(&mut p)
        .unwrap();
    let count = |p: &Project| RenderPlan::compile_song(p, &|_| None).channels.len() - 3;
    assert_eq!(count(&p), 2, "the muted clip is left out");
    Command::SetPlaylistTrack {
        track: 1,
        settings: PlaylistTrack {
            mute: true,
            ..Default::default()
        },
    }
    .apply(&mut p)
    .unwrap();
    assert_eq!(count(&p), 1, "track 2 is muted");
    let undo = Command::SetPlaylistTrack {
        track: 2,
        settings: PlaylistTrack {
            solo: true,
            ..Default::default()
        },
    }
    .apply(&mut p)
    .unwrap();
    assert_eq!(count(&p), 1, "only the soloed track plays");
    undo.apply(&mut p).unwrap();
    assert_eq!(
        p.playlist.tracks.len(),
        2,
        "defaults at the end are trimmed"
    );
}

#[test]
fn pattern_clips_start_at_their_offset() {
    // The 4-step pattern has its kick on step 0; started 2 steps in, it lands on step 2.
    let mut p = project();
    let pat = p.patterns[0].id;
    let mut c = clip(0, 0, 8, ClipSource::Pattern(pat));
    c.offset = 2;
    Command::SetClips(vec![c]).apply(&mut p).unwrap();
    let plan = RenderPlan::compile_song(&p, &|_| None);
    let kick = &plan.channels[0].steps;
    assert_eq!(kick[0], 0.0);
    assert!(kick[2] > 0.0 && kick[6] > 0.0);
    // The snare note at tick 36 (step 1.5) now starts at step 3.5, then 7.5 (cut there).
    let starts: Vec<u32> = plan.channels[1].notes.iter().map(|n| n.start).collect();
    assert_eq!(starts, vec![36 + 48, 36 + 48 + 96]);
}

#[test]
fn stems_split_the_mix_by_mixer_track() {
    use nomus_engine::render_offline;
    let mut p = Project::with_default_kit();
    let pat = p.patterns[0].id;
    let ids: Vec<_> = p.channels.iter().map(|c| c.id).collect();
    for (ch, step) in [(ids[0], 0u16), (ids[1], 4), (ids[2], 8)] {
        Command::toggle_step(&p, pat, ch, step)
            .unwrap()
            .apply(&mut p)
            .unwrap();
    }
    // Kick and hat on insert 3, snare straight to the master.
    for ch in [ids[0], ids[2]] {
        Command::SetChannelInsert {
            channel: ch,
            insert: 3,
        }
        .apply(&mut p)
        .unwrap();
    }
    let plan = RenderPlan::compile(&p, pat);
    assert_eq!(plan.stem_tracks(), vec![0, 3]);
    let render = |plan: RenderPlan| render_offline(plan, 48_000.0, 72_000, 256).0;
    let mix = render(plan.clone());
    let direct = render(plan.stem(0));
    let insert = render(plan.stem(3));
    assert!(
        render(plan.stem(5)).iter().all(|v| *v == 0.0),
        "unused track is silent"
    );
    let peak = |s: &[f32]| s.iter().fold(0.0f32, |m, v| m.max(v.abs()));
    assert!(peak(&direct) > 0.01 && peak(&insert) > 0.01);
    // The direct stem holds only the snare (step 4, 0.5 s at 120 BPM): silent before it.
    assert!(peak(&direct[..23_900]) < 1e-6);
    assert!(peak(&direct[24_000..26_000]) > 0.01);
    // The insert stem holds the hat (step 8, 1 s).
    assert!(peak(&insert[48_000..50_000]) > 0.01);
    // Without master processing in play, the stems sum back to the mix.
    let err = mix
        .iter()
        .zip(direct.iter().zip(&insert))
        .map(|(m, (a, b))| (m - a - b).abs())
        .fold(0.0f32, f32::max);
    assert!(err < 1e-4, "stems sum to the mix (max error {err})");

    // A muted insert drops out of the stem list.
    let mut muted = p.mixer.inserts[2].clone();
    muted.mute = true;
    Command::SetMixerTrack {
        index: 3,
        track: Box::new(muted),
    }
    .apply(&mut p)
    .unwrap();
    assert_eq!(RenderPlan::compile(&p, pat).stem_tracks(), vec![0]);
}

fn automation(target: nomus_core::AutomationTarget, points: &[(u32, u16)]) -> ClipSource {
    ClipSource::Automation {
        target,
        points: points
            .iter()
            .map(|&(tick, value)| nomus_core::AutomationPoint { tick, value })
            .collect(),
    }
}

#[test]
fn automation_clips_become_lanes_in_plan_ticks() {
    use nomus_core::{AutomationTarget, TICKS_PER_STEP};
    use nomus_engine::LaneTarget;
    let mut p = project();
    let pat = p.patterns[0].id;
    let kick = p.channels[0].id;
    let t = TICKS_PER_STEP;
    Command::SetClips(vec![
        clip(0, 0, 16, ClipSource::Pattern(pat)),
        // Volume ramps 0 -> 1.25 over steps 4..8; a point past the clip end is ignored.
        clip(
            1,
            4,
            8,
            automation(
                AutomationTarget::ChannelVolume(kick),
                &[(0, 0), (4 * t, 1000), (9 * t, 0)],
            ),
        ),
        clip(
            2,
            0,
            16,
            automation(AutomationTarget::MixerVolume(0), &[(0, 500)]),
        ),
    ])
    .apply(&mut p)
    .unwrap();
    let plan = RenderPlan::compile_song(&p, &|_| None);
    assert_eq!(plan.automation.len(), 2);
    let ch = &plan.automation[0];
    assert_eq!(ch.target, LaneTarget::Channel(0));
    assert_eq!(ch.volume, vec![(4 * t, 0.0), (8 * t, 1.25)]);
    assert!(ch.pan.is_empty());
    // Before the clip the knob value holds; mid-ramp it interpolates; after, it holds.
    let base = ch.gains(0.0);
    let (l, _) = ch.gains(f64::from(6 * t));
    let (l_end, _) = ch.gains(f64::from(12 * t));
    assert!((base.0 - p.channels[0].volume).abs() < 1e-3, "{base:?}");
    assert!((l - 0.625).abs() < 1e-3, "{l}");
    assert!((l_end - 1.25).abs() < 1e-3);
    assert_eq!(plan.automation[1].target, LaneTarget::Mixer(0));

    // A loop starting mid-ramp starts from the value the song has there.
    p.playlist.loop_region = Some((6, 10));
    let plan = RenderPlan::compile_song(&p, &|_| None);
    let ch = &plan.automation[0];
    assert_eq!(ch.volume[0].0, 0);
    assert!((ch.volume[0].1 - 0.625).abs() < 1e-3);
    assert_eq!(ch.volume[1], (2 * t, 1.25));

    // Stems keep only the lanes of their own channels.
    assert_eq!(plan.stem(5).automation.len(), 1, "mixer lane only");
}

#[test]
fn automated_volume_shapes_the_render() {
    use nomus_core::{AutomationTarget, TICKS_PER_STEP};
    let mut p = project();
    let pat = p.patterns[0].id;
    let kick = p.channels[0].id;
    Command::SetClips(vec![
        clip(0, 0, 8, ClipSource::Pattern(pat)),
        // Kick silent for the first pass, full for the second.
        clip(
            1,
            0,
            8,
            automation(
                AutomationTarget::ChannelVolume(kick),
                &[
                    (0, 0),
                    (4 * TICKS_PER_STEP - 1, 0),
                    (4 * TICKS_PER_STEP, 800),
                ],
            ),
        ),
    ])
    .apply(&mut p)
    .unwrap();
    let plan = RenderPlan::compile_song(&p, &|_| None);
    // 120 BPM: a step is 6000 frames at 48 kHz.
    let (l, _) = nomus_engine::render_offline(plan, 48_000.0, 30_000, 128);
    let peak = |a: usize, b: usize| l[a..b].iter().fold(0.0f32, |m, s| m.max(s.abs()));
    // The snare note starts at tick 36 (frame 9000), so look before it.
    assert!(peak(0, 8_000) < 1e-4, "muted first kick");
    assert!(peak(24_000, 30_000) > 0.05, "audible second kick");
}

#[test]
fn audio_clips_feed_their_tracks_insert() {
    let mut p = project();
    let audio = |track| {
        let path = "voice.wav".into();
        clip(track, 0, 16, ClipSource::Audio { path })
    };
    p.playlist.clips = vec![audio(0), audio(1)];
    Command::SetPlaylistTrack {
        track: 1,
        settings: nomus_core::PlaylistTrack {
            insert: 3,
            ..Default::default()
        },
    }
    .apply(&mut p)
    .unwrap();
    let voice = Arc::new(SampleData {
        left: vec![0.5; 10],
        right: vec![0.5; 10],
        sample_rate: 48_000,
    });
    let plan = RenderPlan::compile_song(&p, &|_| Some(voice.clone()));
    let inserts: Vec<u8> = plan
        .channels
        .iter()
        .filter(|c| !c.clips.is_empty())
        .map(|c| c.insert)
        .collect();
    assert_eq!(inserts, [0, 3]);
    assert!(plan.stem_tracks().contains(&3), "exported as its own stem");
}

#[test]
fn many_small_pieces_share_a_channel_and_sound_like_the_uncut_clip() {
    use nomus_engine::render_offline;
    let sample = Arc::new(SampleData {
        left: (0..96_000).map(|i| (i as f32 * 0.01).sin() * 0.5).collect(),
        right: (0..96_000).map(|i| (i as f32 * 0.01).sin() * 0.5).collect(),
        sample_rate: 48_000,
    });
    let whole = clip(
        0,
        0,
        12,
        ClipSource::Audio {
            path: "loop.wav".into(),
        },
    );
    // Cut every 2 ticks: 143 cuts, more pieces than the engine has channels.
    let mut pieces = Vec::new();
    let mut rest = whole.clone();
    for at in (2..12 * u64::from(TICKS_PER_STEP)).step_by(2) {
        let (a, b) = rest.split_at_tick(at).unwrap();
        pieces.push(a);
        rest = b;
    }
    pieces.push(rest);
    assert!(pieces.len() > nomus_engine::MAX_CHANNELS);
    let render = |clips: Vec<nomus_core::Clip>| {
        let mut p = project();
        p.bpm = 97.0;
        Command::SetClips(clips).apply(&mut p).unwrap();
        let plan = RenderPlan::compile_song(&p, &|_| Some(sample.clone()));
        assert_eq!(plan.channels.len(), p.channels.len() + 1);
        render_offline(plan, 48_000.0, 90_000, 256)
    };
    let (a, b) = (render(vec![whole]), render(pieces));
    let worst = a.0.iter().zip(&b.0).map(|(x, y)| (x - y).abs());
    let worst = worst.fold(0.0f32, f32::max);
    assert!(a.0.iter().any(|v| v.abs() > 0.1), "it makes sound");
    assert!(worst < 0.02, "{worst}");
}

#[test]
fn cutting_an_automation_clip_keeps_its_curve() {
    use nomus_core::{AutomationPoint, AutomationTarget};
    let mut p = project();
    let point = |tick, value| AutomationPoint { tick, value };
    let whole = clip(
        0,
        0,
        16,
        ClipSource::Automation {
            target: AutomationTarget::MixerVolume(1),
            points: vec![point(0, 0), point(384, 1000)],
        },
    );
    let (left, right) = whole.split(4).unwrap();
    assert_eq!(right.start, 4);
    let ClipSource::Automation { points, .. } = &right.source else {
        panic!("automation");
    };
    assert_eq!(points[..], [point(0, 250), point(288, 1000)]);
    Command::SetClips(vec![left, right]).apply(&mut p).unwrap();
    let plan = RenderPlan::compile_song(&p, &|_| None);
    let curve = &plan.automation[0].volume;
    let at = |tick: u32| curve.iter().find(|p| p.0 == tick).map(|p| p.1);
    assert!((at(96).unwrap() - 0.25 * 1.25).abs() < 1e-3);
}

/// Plays `plans` one after the other, `frames` frames each, without stopping.
fn play_through(plans: Vec<RenderPlan>, frames: usize) -> Vec<f32> {
    use nomus_engine::{Engine, EngineCommand};
    let (mut engine, mut handle) = Engine::new(48_000.0);
    let mut out = Vec::new();
    for (i, plan) in plans.into_iter().enumerate() {
        handle.send(EngineCommand::SetPlan(Box::new(plan))).unwrap();
        if i == 0 {
            handle.send(EngineCommand::Play).unwrap();
        }
        let (mut l, mut r) = (vec![0.0; frames], vec![0.0; frames]);
        for (l, r) in l.chunks_mut(256).zip(r.chunks_mut(256)) {
            engine.process(l, r);
        }
        out.extend(l);
    }
    out
}

#[test]
fn editing_the_song_while_it_plays_keeps_its_audio_going() {
    let tone = |step: f32| {
        let s: Vec<f32> = (0..200_000)
            .map(|i| (i as f32 * step).sin() * 0.3)
            .collect();
        Arc::new(SampleData {
            left: s.clone(),
            right: s,
            sample_rate: 48_000,
        })
    };
    let (voice, beat) = (tone(0.01), tone(0.013));
    let audio = |track, start, length, path: &str| {
        clip(
            track,
            start,
            length,
            ClipSource::Audio { path: path.into() },
        )
    };
    let plan = |clips: Vec<Clip>| {
        let mut p = project();
        Command::SetClips(clips).apply(&mut p).unwrap();
        RenderPlan::compile_song(&p, &|path| {
            Some(if path == "voice" { &voice } else { &beat }.clone())
        })
    };
    let worst = |a: &[f32], b: &[f32]| {
        let d = a.iter().zip(b).map(|(x, y)| (x - y).abs());
        d.fold(0.0f32, f32::max)
    };
    // Steps are 6000 frames; the edit comes after 5 of them.
    let edit = 30_000;
    let before = || plan(vec![audio(3, 0, 16, "voice")]);
    let untouched = play_through(vec![before(), before()], edit);
    assert!(untouched[edit..].iter().any(|s| s.abs() > 0.1));

    // A new clip ahead of it in the list, that starts later: nothing changes yet.
    let added = vec![audio(0, 12, 4, "beat"), audio(3, 0, 16, "voice")];
    let out = play_through(vec![before(), plan(added)], edit);
    assert!(
        worst(&out, &untouched) < 0.02,
        "{}",
        worst(&out, &untouched)
    );

    // The song gets longer: playback stays where it was.
    let longer = vec![audio(3, 0, 16, "voice"), audio(4, 20, 30, "beat")];
    let out = play_through(vec![before(), plan(longer)], edit);
    assert!(worst(&out, &untouched) < 0.02);

    // Deleted while it sounds: silent, but for the fade.
    let out = play_through(vec![before(), plan(vec![audio(0, 12, 4, "beat")])], edit);
    assert!(out[edit + 64..].iter().all(|s| *s == 0.0));

    // Dropped under the playhead: heard at once, from the matching point.
    let late = vec![audio(3, 0, 16, "voice")];
    let out = play_through(vec![plan(vec![audio(0, 12, 4, "beat")]), plan(late)], edit);
    assert!(worst(&out[edit + 64..], &untouched[edit + 64..]) < 0.02);
}

#[test]
fn moving_the_loop_while_playing_keeps_the_place_in_the_song() {
    let with_loop = |region| {
        let mut p = project();
        let pat = p.patterns[0].id;
        Command::SetClips(vec![clip(0, 0, 64, ClipSource::Pattern(pat))])
            .apply(&mut p)
            .unwrap();
        p.playlist.loop_region = region;
        RenderPlan::compile_song(&p, &|_| None)
    };
    // 10 steps in; a loop around the playhead (8..16) goes on at its third step.
    let out = play_through(vec![with_loop(None), with_loop(Some((8, 16)))], 60_000);
    let same = play_through(vec![with_loop(None), with_loop(None)], 60_000);
    assert_eq!(out, same);
}
