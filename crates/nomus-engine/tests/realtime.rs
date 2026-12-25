//! Real-time guarantees: no allocations in the process loop; sample-accurate timing.

use assert_no_alloc::{AllocDisabler, assert_no_alloc};
use nomus_core::{Command, Project};
use nomus_engine::{Engine, EngineCommand, RenderPlan, render_offline};

#[global_allocator]
static ALLOC: AllocDisabler = AllocDisabler;

const SR: f32 = 48_000.0;

fn kit_with(steps: &[(usize, u16)]) -> (Project, RenderPlan) {
    let mut p = Project::with_default_kit();
    let pat = p.patterns[0].id;
    for &(ch, i) in steps {
        let id = p.channels[ch].id;
        let cmd = Command::toggle_step(&p, pat, id, i).unwrap();
        cmd.apply(&mut p).unwrap();
    }
    let plan = RenderPlan::compile(&p, pat);
    (p, plan)
}

#[test]
fn process_loop_never_allocates() {
    let (mut p, _) = kit_with(&[(0, 0), (1, 4), (2, 2), (2, 6), (0, 8)]);
    // Add a synth channel playing every other step.
    let synth = nomus_core::Channel::new(
        nomus_core::ChannelId(p.next_id),
        "Synth",
        nomus_core::Instrument::Synth(nomus_core::SynthParams::default()),
    );
    let synth_id = synth.id;
    Command::AddChannel {
        index: 3,
        channel: synth,
        rows: vec![],
        notes: Vec::new(),
    }
    .apply(&mut p)
    .unwrap();
    for i in (0..16).step_by(2) {
        Command::toggle_step(&p, p.patterns[0].id, synth_id, i)
            .unwrap()
            .apply(&mut p)
            .unwrap();
    }
    let plan = RenderPlan::compile(&p, p.patterns[0].id);
    let (mut engine, mut handle) = Engine::new(SR);
    let mut l = vec![0.0f32; 128];
    let mut r = vec![0.0f32; 128];
    handle.send(EngineCommand::SetPlan(Box::new(plan))).unwrap();
    handle.send(EngineCommand::Play).unwrap();
    // A second plan is swapped in mid-playback; the old one must not be freed here.
    let second = RenderPlan::compile(&p, p.patterns[0].id);
    let mut second = Some(Box::new(second));
    for block in 0..2_000 {
        if block == 500 {
            handle
                .send(EngineCommand::SetPlan(second.take().unwrap()))
                .unwrap();
            handle
                .send(EngineCommand::Audition {
                    channel: 1,
                    key: nomus_engine::STEP_KEY,
                    velocity: 1.0,
                })
                .unwrap();
        }
        assert_no_alloc(|| engine.process(&mut l, &mut r));
        handle.drain_events(|_| {});
    }
    assert!(engine.is_playing());
}

/// Index of the first sample whose magnitude exceeds `threshold` at or after `from`.
fn onset(buf: &[f32], from: usize, threshold: f32) -> usize {
    from + buf[from..]
        .iter()
        .position(|s| s.abs() > threshold)
        .expect("onset")
}

#[test]
fn steps_fire_sample_accurately_across_blocks() {
    // 120 BPM → a sixteenth is 0.125 s = 6000 frames; step 4 at frame 24000, which is
    // in the middle of a 128-frame block (24000 / 128 = 187.5).
    let (_, plan) = kit_with(&[(1, 4)]);
    let (l, _) = render_offline(plan, SR, 30_000, 128);
    assert!(
        l[..24_000].iter().all(|s| *s == 0.0),
        "silence before the step"
    );
    let at = onset(&l, 24_000, 1e-6);
    assert!(at <= 24_001, "onset at {at}");
}

#[test]
fn swing_delays_odd_steps() {
    let mut p = Project::with_default_kit();
    let pat = p.patterns[0].id;
    let hat = p.channels[2].id;
    Command::toggle_step(&p, pat, hat, 1)
        .unwrap()
        .apply(&mut p)
        .unwrap();
    Command::SetSwing(0.5).apply(&mut p).unwrap();
    let plan = RenderPlan::compile(&p, pat);
    let (l, _) = render_offline(plan, SR, 12_000, 64);
    // Step 1 normally at 6000; 50 % swing delays it by a quarter step (1500 frames).
    assert!(l[..7_500].iter().all(|s| *s == 0.0));
    assert!(onset(&l, 7_500, 1e-6) <= 7_501);
}

#[test]
fn mute_and_pan_shape_the_output() {
    let mut p = Project::with_default_kit();
    let pat = p.patterns[0].id;
    let kick = p.channels[0].id;
    Command::toggle_step(&p, pat, kick, 0)
        .unwrap()
        .apply(&mut p)
        .unwrap();
    Command::SetChannelPan {
        channel: kick,
        pan: -1.0,
    }
    .apply(&mut p)
    .unwrap();
    let (l, r) = render_offline(RenderPlan::compile(&p, pat), SR, 4_800, 128);
    assert!(l.iter().any(|s| s.abs() > 0.05));
    assert!(
        r.iter().all(|s| s.abs() < 1e-6),
        "hard-left pan leaves right silent"
    );

    Command::SetChannelMute {
        channel: kick,
        mute: true,
    }
    .apply(&mut p)
    .unwrap();
    let (l, _) = render_offline(RenderPlan::compile(&p, pat), SR, 4_800, 128);
    assert!(l.iter().all(|s| *s == 0.0));
}

#[test]
fn offline_render_is_deterministic_regardless_of_block_size() {
    let (_, plan) = kit_with(&[(0, 0), (1, 4), (2, 2)]);
    let (a, _) = render_offline(plan.clone(), SR, 40_000, 128);
    let (b, _) = render_offline(plan, SR, 40_000, 517);
    assert_eq!(a, b);
}

#[test]
fn metronome_counts_eighths_in_six_eight() {
    let mut project = Project::new();
    project.time_signature = nomus_core::TimeSignature {
        numerator: 6,
        denominator: 8,
    };
    let (mut engine, mut handle) = Engine::new(SR);
    let plan = RenderPlan::compile(&project, project.patterns[0].id);
    handle.send(EngineCommand::SetPlan(Box::new(plan))).unwrap();
    handle.send(EngineCommand::SetMetronome(true)).unwrap();
    handle.send(EngineCommand::Play).unwrap();
    // 120 BPM: one eighth = 12 000 frames, one bar = 6 eighths.
    let mut l = vec![0.0f32; 12_000 * 7];
    let mut r = l.clone();
    for (a, b) in l.chunks_mut(256).zip(r.chunks_mut(256)) {
        engine.process(a, b);
    }
    let peak = |beat: usize| {
        let from = beat * 12_000;
        l[from..from + 2_000]
            .iter()
            .fold(0.0f32, |m, s| m.max(s.abs()))
    };
    for beat in 1..6 {
        assert!(peak(beat) > 0.05, "click on eighth {beat}");
        assert!(peak(0) > peak(beat) * 1.2, "only the bar is accented");
    }
    assert!(
        peak(6) > peak(5) * 1.2,
        "the next bar starts after 6 eighths"
    );
}

#[test]
fn metronome_clicks_on_beats_with_bar_accent() {
    let (mut engine, mut handle) = Engine::new(SR);
    let plan = RenderPlan::compile(&Project::new(), Project::new().patterns[0].id);
    handle.send(EngineCommand::SetPlan(Box::new(plan))).unwrap();
    handle.send(EngineCommand::SetMetronome(true)).unwrap();
    handle.send(EngineCommand::Play).unwrap();
    // 120 BPM: one beat = 24 000 frames. Render a bar and a beat.
    let frames = 24_000 * 5;
    let mut l = vec![0.0f32; frames];
    let mut r = vec![0.0f32; frames];
    for (a, b) in l.chunks_mut(256).zip(r.chunks_mut(256)) {
        engine.process(a, b);
    }
    let peak = |from: usize| {
        l[from..from + 2_000]
            .iter()
            .fold(0.0f32, |m, s| m.max(s.abs()))
    };
    let quiet = |from: usize| l[from..from + 2_000].iter().all(|s| s.abs() < 1e-3);
    for beat in 0..5 {
        assert!(peak(beat * 24_000) > 0.05, "click on beat {beat}");
        assert!(quiet(beat * 24_000 + 12_000), "silence between beats");
    }
    assert!(peak(0) > peak(24_000) * 1.2, "bar start is accented");
    assert!(
        peak(4 * 24_000) > peak(3 * 24_000) * 1.2,
        "next bar start is accented"
    );
}

#[test]
fn count_in_clicks_a_bar_before_the_plan_starts() {
    // Kick on step 0; a one-bar (16-step) count-in with the metronome off.
    let (_, plan) = kit_with(&[(0, 0)]);
    let (mut engine, mut handle) = Engine::new(SR);
    handle.send(EngineCommand::SetPlan(Box::new(plan))).unwrap();
    handle.send(EngineCommand::CountIn(16)).unwrap();
    handle.send(EngineCommand::Play).unwrap();
    // 120 BPM: one beat = 24 000 frames, the bar = 96 000.
    let frames = 24_000 * 5;
    let mut l = vec![0.0f32; frames];
    let mut r = vec![0.0f32; frames];
    for (a, b) in l.chunks_mut(256).zip(r.chunks_mut(256)) {
        assert_no_alloc(|| engine.process(a, b));
    }
    let peak = |from: usize, to: usize| l[from..to].iter().fold(0.0f32, |m, s| m.max(s.abs()));
    for beat in 0..4 {
        assert!(
            peak(beat * 24_000, beat * 24_000 + 2_000) > 0.05,
            "click {beat}"
        );
        assert!(
            peak(beat * 24_000 + 12_000, beat * 24_000 + 14_000) < 1e-3,
            "only clicks during the count-in"
        );
    }
    assert!(
        peak(96_000, 98_000) > 0.05,
        "the kick plays after the count-in"
    );
}

#[test]
fn stopping_silences_audio_clips() {
    // A 10 s audio clip at step 0; stop after half a second.
    let mut p = Project::new();
    Command::SetClips(vec![nomus_core::Clip {
        track: 0,
        start: 0,
        length: 80,
        source: nomus_core::ClipSource::Audio {
            path: "song.wav".into(),
        },
        ..Default::default()
    }])
    .apply(&mut p)
    .unwrap();
    let song = std::sync::Arc::new(nomus_dsp::SampleData {
        left: vec![0.5; 480_000],
        right: vec![0.5; 480_000],
        sample_rate: 48_000,
    });
    let plan = RenderPlan::compile_song(&p, &|path| (path == "song.wav").then(|| song.clone()));
    let (mut engine, mut handle) = Engine::new(SR);
    handle.send(EngineCommand::SetPlan(Box::new(plan))).unwrap();
    handle.send(EngineCommand::Play).unwrap();
    let mut l = vec![0.0f32; 256];
    let mut r = vec![0.0f32; 256];
    for _ in 0..94 {
        engine.process(&mut l, &mut r);
    }
    assert!(l.iter().any(|s| s.abs() > 0.1), "the clip plays");
    handle.send(EngineCommand::Stop).unwrap();
    for _ in 0..4 {
        assert_no_alloc(|| engine.process(&mut l, &mut r));
    }
    assert!(l.iter().all(|s| s.abs() < 1e-4), "silent after stop");
}

#[test]
fn playing_from_inside_an_audio_clip_starts_at_the_matching_point() {
    // A clip from step 0 whose file is silent for its first 15 000 frames (2.5 steps at
    // 120 BPM), then loud.
    let mut p = Project::new();
    Command::SetClips(vec![nomus_core::Clip {
        track: 0,
        start: 0,
        length: 16,
        source: nomus_core::ClipSource::Audio {
            path: "a.wav".into(),
        },
        ..Default::default()
    }])
    .apply(&mut p)
    .unwrap();
    let mut left = vec![0.0; 15_000];
    left.resize(96_000, 0.5);
    let file = std::sync::Arc::new(nomus_dsp::SampleData {
        right: left.clone(),
        left,
        sample_rate: 48_000,
    });
    let render = |at: f64| {
        let plan = RenderPlan::compile_song(&p, &|_| Some(file.clone()));
        let (mut engine, mut handle) = Engine::new(SR);
        handle.send(EngineCommand::SetPlan(Box::new(plan))).unwrap();
        handle.send(EngineCommand::PlayFrom(at)).unwrap();
        let mut out = vec![0.0f32; 0];
        let (mut l, mut r) = (vec![0.0f32; 256], vec![0.0f32; 256]);
        for _ in 0..20 {
            assert_no_alloc(|| engine.process(&mut l, &mut r));
            out.extend_from_slice(&l);
        }
        out
    };
    let from_2_5 = render(2.5);
    assert!(
        from_2_5[..256].iter().any(|s| s.abs() > 0.05),
        "loud at once"
    );
    let from_2 = render(2.0);
    assert!(
        from_2[..2_900].iter().all(|s| s.abs() < 1e-4),
        "silent part first"
    );
    assert!(
        from_2[3_100..3_400].iter().any(|s| s.abs() > 0.05),
        "then loud"
    );
}

#[test]
fn synth_steps_sound_and_release_within_the_step() {
    let mut p = Project::new();
    let ch = nomus_core::Channel::new(
        nomus_core::ChannelId(p.next_id),
        "Synth",
        nomus_core::Instrument::Synth(nomus_core::SynthParams {
            release: 0.01,
            ..Default::default()
        }),
    );
    let id = ch.id;
    Command::AddChannel {
        index: 0,
        channel: ch,
        rows: vec![],
        notes: Vec::new(),
    }
    .apply(&mut p)
    .unwrap();
    Command::toggle_step(&p, p.patterns[0].id, id, 0)
        .unwrap()
        .apply(&mut p)
        .unwrap();
    let (l, _) = render_offline(RenderPlan::compile(&p, p.patterns[0].id), SR, 24_000, 128);
    assert!(
        l[..6_000].iter().any(|s| s.abs() > 0.02),
        "note sounds during its step"
    );
    assert!(
        l[12_000..].iter().all(|s| s.abs() < 1e-3),
        "note released after its step"
    );
}

fn sampler_project(sample: &std::sync::Arc<nomus_dsp::SampleData>) -> RenderPlan {
    let mut p = Project::with_default_kit();
    let ch = nomus_core::Channel::new(
        nomus_core::ChannelId(p.next_id),
        "Sample",
        nomus_core::Instrument::Sampler {
            path: "hit.wav".into(),
        },
    );
    let id = ch.id;
    Command::AddChannel {
        index: 3,
        channel: ch,
        rows: vec![],
        notes: Vec::new(),
    }
    .apply(&mut p)
    .unwrap();
    Command::toggle_step(&p, p.patterns[0].id, id, 4)
        .unwrap()
        .apply(&mut p)
        .unwrap();
    RenderPlan::compile_with(&p, p.patterns[0].id, &|path| {
        (path == "hit.wav").then(|| sample.clone())
    })
}

fn test_sample() -> std::sync::Arc<nomus_dsp::SampleData> {
    // 10 ms of DC at 0.5 on the left, −0.5 on the right.
    std::sync::Arc::new(nomus_dsp::SampleData {
        left: vec![0.5; 480],
        right: vec![-0.5; 480],
        sample_rate: 48_000,
    })
}

#[test]
fn sampler_plays_stereo_on_its_step() {
    let sample = test_sample();
    let plan = sampler_project(&sample);
    let step = (60.0 / plan.bpm / 4.0 * SR) as usize;
    let (l, r) = render_offline(plan, SR, step * 8, 128);
    // Nothing from the sampler before step 4 (kit rows are empty).
    assert!(l[..step * 4].iter().all(|s| *s == 0.0));
    let at = onset(&l, 0, 0.01);
    assert!(at.abs_diff(step * 4) <= 1, "{at} vs {}", step * 4);
    assert!(l[at + 10] > 0.0 && r[at + 10] < 0.0);
    // One-shot: silent after the sample ends.
    assert!(l[at + 500..].iter().all(|s| *s == 0.0));
}

#[test]
fn sampler_and_preview_never_allocate() {
    let sample = test_sample();
    let plan = sampler_project(&sample);
    let second = Box::new(sampler_project(&sample));
    let (mut engine, mut handle) = Engine::new(SR);
    let mut l = vec![0.0f32; 128];
    let mut r = vec![0.0f32; 128];
    handle.send(EngineCommand::SetPlan(Box::new(plan))).unwrap();
    handle.send(EngineCommand::Play).unwrap();
    let mut second = Some(second);
    for block in 0..1_000 {
        if block == 100 {
            handle
                .send(EngineCommand::Preview(Some(sample.clone())))
                .unwrap();
        }
        if block == 200 {
            handle
                .send(EngineCommand::SetPlan(second.take().unwrap()))
                .unwrap();
            handle.send(EngineCommand::Preview(None)).unwrap();
        }
        assert_no_alloc(|| engine.process(&mut l, &mut r));
        handle.drain_events(|_| {});
    }
    handle.collect_garbage();
}

#[test]
fn preview_plays_without_transport() {
    let (mut engine, mut handle) = Engine::new(SR);
    handle
        .send(EngineCommand::Preview(Some(test_sample())))
        .unwrap();
    let mut l = vec![0.0f32; 128];
    let mut r = vec![0.0f32; 128];
    engine.process(&mut l, &mut r);
    assert!(!engine.is_playing());
    assert!(l[0] > 0.0 && r[0] < 0.0);
}

/// A project with one fast-release synth channel holding `notes` (start, length, key).
fn synth_notes(notes: &[(u32, u32, u8)]) -> RenderPlan {
    let mut p = Project::new();
    let ch = nomus_core::Channel::new(
        nomus_core::ChannelId(p.next_id),
        "Synth",
        nomus_core::Instrument::Synth(nomus_core::SynthParams {
            attack: 0.0,
            release: 0.005,
            ..Default::default()
        }),
    );
    let pat = p.patterns[0].id;
    Command::AddChannel {
        index: 0,
        channel: ch,
        rows: vec![],
        notes: vec![(
            pat,
            notes
                .iter()
                .map(|&(start, length, key)| nomus_core::Note {
                    start,
                    length,
                    key,
                    velocity: 127,
                })
                .collect(),
        )],
    }
    .apply(&mut p)
    .unwrap();
    RenderPlan::compile(&p, pat)
}

#[test]
fn piano_roll_notes_start_on_their_tick_and_end_after_their_length() {
    // Tick 12 = half a step = 3000 samples at 120 BPM / 48 kHz; length 48 ticks = 2 steps.
    let plan = synth_notes(&[(12, 48, 69)]);
    let (l, _) = render_offline(plan, SR, 6_000 * 16, 128);
    // The synth needs a few samples to rise above the threshold; compare against the
    // same note placed on tick 0.
    let reference = onset(
        &render_offline(synth_notes(&[(0, 48, 69)]), SR, 2_000, 128).0,
        0,
        0.01,
    );
    let at = onset(&l, 0, 0.01);
    // ±1 sample: the position accumulates in floating point, as for steps.
    assert!((at - reference).abs_diff(3_000) <= 1, "onset {at}");
    // Sounding mid-note, silent well after note end (3000 + 12000) plus release.
    assert!(l[9_000..9_500].iter().any(|s| s.abs() > 0.05));
    assert!(l[16_500..30_000].iter().all(|s| s.abs() < 1e-3));
}

#[test]
fn notes_loop_with_the_pattern() {
    let plan = synth_notes(&[(0, 12, 60)]);
    // Pattern is 16 steps = 96 000 samples; the second pass starts there.
    let (l, _) = render_offline(plan, SR, 96_000 + 6_000, 128);
    assert!(l[20_000..95_900].iter().all(|s| s.abs() < 1e-3));
    let first = onset(&l, 0, 0.01);
    let second = onset(&l, 95_000, 0.01);
    assert!(
        (second - first).abs_diff(96_000) <= 1,
        "second pass onset {second}"
    );
}

#[test]
fn chords_and_plan_swaps_never_allocate() {
    let plan = synth_notes(&[(0, 24, 60), (0, 24, 64), (0, 24, 67), (100, 10, 72)]);
    let second = Box::new(synth_notes(&[(0, 96, 48), (200, 24, 50)]));
    let (mut engine, mut handle) = Engine::new(SR);
    let mut l = vec![0.0f32; 128];
    let mut r = vec![0.0f32; 128];
    handle.send(EngineCommand::SetPlan(Box::new(plan))).unwrap();
    handle.send(EngineCommand::Play).unwrap();
    let mut second = Some(second);
    for block in 0..2_000 {
        if block == 300 {
            handle
                .send(EngineCommand::SetPlan(second.take().unwrap()))
                .unwrap();
        }
        assert_no_alloc(|| engine.process(&mut l, &mut r));
        handle.drain_events(|_| {});
    }
}

#[test]
fn chord_notes_all_sound() {
    let one = render_offline(synth_notes(&[(0, 24, 60)]), SR, 4_000, 128).0;
    let three = render_offline(
        synth_notes(&[(0, 24, 60), (0, 24, 64), (0, 24, 67)]),
        SR,
        4_000,
        128,
    )
    .0;
    let rms = |b: &[f32]| (b.iter().map(|s| s * s).sum::<f32>() / b.len() as f32).sqrt();
    assert!(rms(&three) > rms(&one) * 1.3);
}

/// Kick on every beat, routed to insert 1.
fn routed_kick() -> Project {
    let (mut p, _) = kit_with(&[(0, 0), (0, 4), (0, 8), (0, 12)]);
    Command::SetChannelInsert {
        channel: p.channels[0].id,
        insert: 1,
    }
    .apply(&mut p)
    .unwrap();
    p
}

fn set_insert(p: &mut Project, f: impl FnOnce(&mut nomus_core::MixerTrack)) {
    let mut t = p.mixer.inserts[0].clone();
    f(&mut t);
    Command::SetMixerTrack {
        index: 1,
        track: Box::new(t),
    }
    .apply(p)
    .unwrap();
}

fn peak(buf: &[f32]) -> f32 {
    buf.iter().fold(0.0f32, |m, v| m.max(v.abs()))
}

#[test]
fn inserts_route_and_mute() {
    let mut p = routed_kick();
    let pat = p.patterns[0].id;
    let (l, _) = render_offline(RenderPlan::compile(&p, pat), SR, 48_000, 128);
    assert!(peak(&l) > 0.1, "routed channel is heard");
    set_insert(&mut p, |t| t.mute = true);
    let (l, _) = render_offline(RenderPlan::compile(&p, pat), SR, 48_000, 128);
    assert_eq!(peak(&l), 0.0, "muted insert is silent");
}

#[test]
fn insert_effects_change_the_sound() {
    let mut p = routed_kick();
    let pat = p.patterns[0].id;
    let (dry, _) = render_offline(RenderPlan::compile(&p, pat), SR, 48_000, 128);
    set_insert(&mut p, |t| {
        t.effects[0] = Some(nomus_core::Effect::Eq3 {
            low_db: -18.0,
            mid_db: 0.0,
            high_db: 0.0,
        });
    });
    let (cut, _) = render_offline(RenderPlan::compile(&p, pat), SR, 48_000, 128);
    assert!(
        peak(&cut) < peak(&dry) * 0.7,
        "{} vs {}",
        peak(&cut),
        peak(&dry)
    );
}

#[test]
fn master_limiter_holds_the_ceiling() {
    let mut p = routed_kick();
    let pat = p.patterns[0].id;
    set_insert(&mut p, |t| t.volume = 1.25);
    Command::SetChannelVolume {
        channel: p.channels[0].id,
        volume: 1.25,
    }
    .apply(&mut p)
    .unwrap();
    // A delay with high feedback piles up energy.
    set_insert(&mut p, |t| {
        t.effects[0] = Some(nomus_core::Effect::Delay {
            beats: 0.25,
            feedback: 0.9,
            mix: 1.0,
        });
    });
    Command::SetLimiterCeiling(-6.0).apply(&mut p).unwrap();
    let (l, r) = render_offline(RenderPlan::compile(&p, pat), SR, 96_000, 128);
    let ceiling = 10f32.powf(-6.0 / 20.0);
    assert!(peak(&l) <= ceiling + 1e-5 && peak(&r) <= ceiling + 1e-5);
}

#[test]
fn effect_swaps_never_allocate_on_the_audio_thread() {
    let mut p = routed_kick();
    let pat = p.patterns[0].id;
    let first = RenderPlan::compile(&p, pat);
    set_insert(&mut p, |t| {
        for (slot, e) in nomus_core::Effect::DEFAULTS.into_iter().enumerate() {
            t.set_effect(slot, Some(e));
        }
    });
    let second = RenderPlan::compile(&p, pat);
    let (mut engine, mut handle) = Engine::new(SR);
    let mut sync = nomus_engine::FxSync::default();
    // Commands (and their units) are built here, on the "UI thread".
    let mut cmds: Vec<EngineCommand> = sync.commands(&first, SR);
    cmds.push(EngineCommand::SetPlan(Box::new(first)));
    cmds.push(EngineCommand::Play);
    let mut later: Vec<EngineCommand> = sync.commands(&second, SR);
    assert_eq!(later.len(), 4, "four new units");
    later.push(EngineCommand::SetPlan(Box::new(second)));
    for c in cmds {
        handle.send(c).unwrap();
    }
    let mut l = vec![0.0f32; 128];
    let mut r = vec![0.0f32; 128];
    let mut meters = 0;
    for block in 0..1_000 {
        if block == 200 {
            for c in later.drain(..) {
                handle.send(c).unwrap();
            }
        }
        assert_no_alloc(|| engine.process(&mut l, &mut r));
        handle.drain_events(|e| {
            if let nomus_engine::EngineEvent::TrackMeters(m) = e
                && m[1][0] > 0.0
            {
                meters += 1;
            }
        });
    }
    assert!(meters > 0, "insert 1 meter moved");
    assert!(l.iter().all(|v| v.is_finite()));
}

#[test]
fn live_midi_plays_the_target_channel_without_allocating() {
    use nomus_engine::MidiEvent;
    let plan = synth_notes(&[]);
    let (mut engine, mut handle) = Engine::new(SR);
    let mut midi = handle.take_midi_input().expect("first take");
    assert!(handle.take_midi_input().is_none(), "only one producer");
    handle.send(EngineCommand::SetPlan(Box::new(plan))).unwrap();
    handle.send(EngineCommand::SetMidiTarget(Some(0))).unwrap();
    let mut l = vec![0.0f32; 128];
    let mut r = vec![0.0f32; 128];
    let mut level = |engine: &mut Engine, blocks: usize| {
        let mut peak = 0.0f32;
        for _ in 0..blocks {
            assert_no_alloc(|| engine.process(&mut l, &mut r));
            peak = peak.max(l.iter().fold(0.0f32, |m, v| m.max(v.abs())));
        }
        peak
    };
    assert_eq!(level(&mut engine, 4), 0.0, "silent before input");
    midi.push(MidiEvent::NoteOn {
        key: 60,
        velocity: 100,
    })
    .unwrap();
    midi.push(MidiEvent::NoteOn {
        key: 64,
        velocity: 100,
    })
    .unwrap();
    assert!(level(&mut engine, 200) > 0.02, "held chord sounds");
    assert!(
        level(&mut engine, 200) > 0.02,
        "and keeps sounding while held"
    );
    midi.push(MidiEvent::NoteOff { key: 60 }).unwrap();
    midi.push(MidiEvent::NoteOff { key: 64 }).unwrap();
    level(&mut engine, 40);
    assert!(level(&mut engine, 20) < 1e-3, "released");
    // Changing the target releases held notes.
    midi.push(MidiEvent::NoteOn {
        key: 67,
        velocity: 100,
    })
    .unwrap();
    level(&mut engine, 10);
    handle.send(EngineCommand::SetMidiTarget(None)).unwrap();
    level(&mut engine, 40);
    assert!(
        level(&mut engine, 20) < 1e-3,
        "retargeting released the note"
    );
}

#[test]
fn live_midi_notes_are_reported_with_the_transport_position() {
    use nomus_engine::{EngineEvent, MidiEvent};
    let (mut engine, mut handle) = Engine::new(SR);
    let mut midi = handle.take_midi_input().expect("midi input");
    handle
        .send(EngineCommand::SetPlan(Box::new(synth_notes(&[]))))
        .unwrap();
    let mut l = vec![0.0f32; 128];
    let mut r = vec![0.0f32; 128];
    let mut notes = Vec::new();
    let mut run = |engine: &mut Engine, handle: &mut nomus_engine::EngineHandle, blocks| {
        for _ in 0..blocks {
            assert_no_alloc(|| engine.process(&mut l, &mut r));
        }
        handle.drain_events(|e| {
            if let EngineEvent::MidiNote {
                key,
                velocity,
                steps,
                playing,
            } = e
            {
                notes.push((key, velocity, steps, playing));
            }
        });
    };
    // No target: nothing is reported.
    midi.push(MidiEvent::NoteOn {
        key: 60,
        velocity: 90,
    })
    .unwrap();
    run(&mut engine, &mut handle, 2);
    handle.send(EngineCommand::SetMidiTarget(Some(0))).unwrap();
    handle.send(EngineCommand::Play).unwrap();
    run(&mut engine, &mut handle, 100);
    midi.push(MidiEvent::NoteOn {
        key: 62,
        velocity: 0,
    })
    .unwrap();
    run(&mut engine, &mut handle, 100);
    midi.push(MidiEvent::NoteOff { key: 62 }).unwrap();
    run(&mut engine, &mut handle, 1);
    assert_eq!(notes.len(), 2, "{notes:?}");
    let (key, velocity, on, playing) = notes[0];
    assert_eq!(
        (key, velocity, playing),
        (62, 1, true),
        "velocity clamps to 1"
    );
    let (key, velocity, off, _) = notes[1];
    assert_eq!((key, velocity), (62, 0));
    assert!(on > 0.0 && off > on, "positions advance: {on} {off}");
}

fn set_track(p: &mut Project, index: u8, f: impl FnOnce(&mut nomus_core::MixerTrack)) {
    let mut t = p.mixer.track(index).unwrap().clone();
    f(&mut t);
    Command::SetMixerTrack {
        index,
        track: Box::new(t),
    }
    .apply(p)
    .unwrap();
}

/// The routed kick at a low channel volume, so sums stay under the limiter.
fn quiet_kick() -> Project {
    let mut p = routed_kick();
    Command::SetChannelVolume {
        channel: p.channels[0].id,
        volume: 0.2,
    }
    .apply(&mut p)
    .unwrap();
    p
}

#[test]
fn sends_feed_buses_post_fader_and_follow_solo() {
    let mut p = quiet_kick();
    let pat = p.patterns[0].id;
    let render =
        |p: &Project| peak(&render_offline(RenderPlan::compile(p, pat), SR, 48_000, 128).0);
    let dry = render(&p);
    set_track(&mut p, 1, |t| {
        t.sends = vec![nomus_core::TrackSend { to: 2, level: 1.0 }];
    });
    let sent = render(&p);
    assert!(
        (sent / dry - 2.0).abs() < 0.05,
        "send doubles: {sent} vs {dry}"
    );

    // Soloing the source keeps the bus it feeds.
    set_track(&mut p, 1, |t| t.solo = true);
    assert!((render(&p) - sent).abs() < 1e-4, "bus stays audible");

    // Muting the bus drops only the send.
    set_track(&mut p, 2, |t| t.mute = true);
    assert!((render(&p) - dry).abs() < 1e-4);

    // Post-fader: a silent source fader silences its send too.
    set_track(&mut p, 2, |t| t.mute = false);
    set_track(&mut p, 1, |t| t.volume = 0.0);
    assert_eq!(render(&p), 0.0);

    // Sends never go back up the mixer.
    let mut back = quiet_kick();
    Command::SetChannelInsert {
        channel: back.channels[0].id,
        insert: 2,
    }
    .apply(&mut back)
    .unwrap();
    let alone = render(&back);
    set_track(&mut back, 2, |t| {
        t.sends = vec![nomus_core::TrackSend { to: 1, level: 1.0 }];
    });
    assert!(
        (render(&back) - alone).abs() < 1e-6,
        "backward send ignored"
    );
}

/// Hats on every step through insert 2, with a compressor keyed by insert 1 (the kick,
/// muted so only the key hears it).
fn ducked_hats(kick_on: bool) -> (Project, RenderPlan) {
    let kick: &[(usize, u16)] = if kick_on {
        &[(0, 0), (0, 4), (0, 8), (0, 12)]
    } else {
        &[]
    };
    let hats: Vec<(usize, u16)> = (0..16).map(|i| (2, i)).collect();
    let (mut p, _) = kit_with(&[kick, &hats].concat());
    for (ch, insert) in [(0, 1), (2, 2)] {
        Command::SetChannelInsert {
            channel: p.channels[ch].id,
            insert,
        }
        .apply(&mut p)
        .unwrap();
    }
    set_track(&mut p, 1, |t| t.mute = true);
    set_track(&mut p, 2, |t| {
        t.effects[0] = Some(nomus_core::Effect::Compressor {
            threshold_db: -40.0,
            ratio: 20.0,
            attack: 0.001,
            release: 0.2,
            makeup_db: 0.0,
            sidechain: Some(1),
        });
    });
    let plan = RenderPlan::compile(&p, p.patterns[0].id);
    (p, plan)
}

#[test]
fn sidechain_keys_duck_another_insert() {
    let energy = |plan| {
        let (l, _) = render_offline(plan, SR, 48_000, 128);
        l.iter().map(|v| v * v).sum::<f32>()
    };
    let ducked = energy(ducked_hats(true).1);
    let open = energy(ducked_hats(false).1);
    assert!(open > 0.0);
    assert!(ducked < open * 0.5, "{ducked} vs {open}");
}

#[test]
fn sends_and_sidechains_never_allocate() {
    let (mut p, _) = ducked_hats(true);
    set_track(&mut p, 1, |t| {
        t.mute = false;
        t.sends = vec![nomus_core::TrackSend { to: 3, level: 0.5 }];
    });
    set_track(&mut p, 3, |t| {
        t.effects[0] = Some(nomus_core::Effect::DEFAULTS[3].clone());
    });
    let plan = RenderPlan::compile(&p, p.patterns[0].id);
    let (mut engine, mut handle) = Engine::new(SR);
    let mut sync = nomus_engine::FxSync::default();
    for c in sync.commands(&plan, SR) {
        handle.send(c).unwrap();
    }
    handle.send(EngineCommand::SetPlan(Box::new(plan))).unwrap();
    handle.send(EngineCommand::Play).unwrap();
    let mut l = vec![0.0f32; 128];
    let mut r = vec![0.0f32; 128];
    let mut bus = 0;
    for _ in 0..1_000 {
        assert_no_alloc(|| engine.process(&mut l, &mut r));
        handle.drain_events(|e| {
            if let nomus_engine::EngineEvent::TrackMeters(m) = e
                && m[3][0] > 0.0
            {
                bus += 1;
            }
        });
    }
    assert!(bus > 0, "the send reached insert 3");
}

/// Routed kick through a strong EQ cut in the last slot.
fn cut_kick(f: impl FnOnce(&mut nomus_core::MixerTrack)) -> RenderPlan {
    let mut p = routed_kick();
    set_insert(&mut p, |t| {
        t.set_effect(
            nomus_core::FX_SLOTS - 1,
            Some(nomus_core::Effect::Eq3 {
                low_db: -18.0,
                mid_db: -18.0,
                high_db: 0.0,
            }),
        );
        f(t);
    });
    RenderPlan::compile(&p, p.patterns[0].id)
}

#[test]
fn switched_off_effects_pass_the_signal_unchanged() {
    const SLOT: usize = nomus_core::FX_SLOTS - 1;
    let play = |plan| render_offline(plan, SR, 24_000, 128).0;
    let p = routed_kick();
    let dry = play(RenderPlan::compile(&p, p.patterns[0].id));
    let wet = play(cut_kick(|_| {}));
    assert!(peak(&wet) < peak(&dry) * 0.7, "the last slot is heard");
    assert_eq!(play(cut_kick(|t| t.slots[SLOT].off = true)), dry);
    assert_eq!(play(cut_kick(|t| t.fx_off = true)), dry);
    assert_eq!(play(cut_kick(|t| t.slots[SLOT].mix = 0.0)), dry);
    let half = play(cut_kick(|t| t.slots[SLOT].mix = 0.5));
    for ((h, d), w) in half.iter().zip(&dry).zip(&wet) {
        assert!(
            (h - (d + w) * 0.5).abs() < 1e-4,
            "{h} is not halfway {d}..{w}"
        );
    }
}

#[test]
fn switching_an_effect_glides_and_never_allocates() {
    const SLOT: usize = nomus_core::FX_SLOTS - 1;
    let on = cut_kick(|_| {});
    let off = cut_kick(|t| t.slots[SLOT].off = true);
    let (mut engine, mut handle) = Engine::new(SR);
    let mut sync = nomus_engine::FxSync::default();
    for c in sync.commands(&on, SR) {
        handle.send(c).unwrap();
    }
    assert!(
        sync.commands(&off, SR).is_empty(),
        "switching off keeps the unit and its settings"
    );
    handle
        .send(EngineCommand::SetPlan(Box::new(on.clone())))
        .unwrap();
    handle.send(EngineCommand::Play).unwrap();
    let (mut l, mut r) = (vec![0.0f32; 128], vec![0.0f32; 128]);
    let mut last = 0.0f32;
    let mut jump = 0.0f32;
    for block in 0..60 {
        if block == 10 || block == 40 {
            let plan = if block == 10 { &off } else { &on };
            handle
                .send(EngineCommand::SetPlan(Box::new(plan.clone())))
                .unwrap();
        }
        assert_no_alloc(|| engine.process(&mut l, &mut r));
        for s in &l {
            if block >= 10 {
                jump = jump.max((s - last).abs());
            }
            last = *s;
        }
    }
    assert!(jump < 0.05, "no click: largest step {jump}");
}
