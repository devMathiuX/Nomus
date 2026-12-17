//! Benchmarks the audio process loop: 32 channels, all steps on, 128-frame blocks.

use criterion::{Criterion, criterion_group, criterion_main};
use nomus_core::{Channel, ChannelId, Command, DrumVoice, Instrument, Project, Step};
use nomus_engine::{Engine, EngineCommand, RenderPlan};

fn busy_project(channels: usize) -> Project {
    let mut p = Project::new();
    let pat = p.patterns[0].id;
    let kinds = [DrumVoice::Kick, DrumVoice::Snare, DrumVoice::Hat];
    for i in 0..channels {
        let instrument = if i % 4 == 3 {
            Instrument::Synth(nomus_core::SynthParams::default())
        } else {
            Instrument::Drum(kinds[i % 3])
        };
        let channel = Channel::new(ChannelId(p.next_id), format!("ch{i}"), instrument);
        let id = channel.id;
        Command::AddChannel {
            index: i,
            channel,
            rows: vec![],
            notes: Vec::new(),
        }
        .apply(&mut p)
        .unwrap();
        let steps = Some(vec![
            Step {
                on: true,
                velocity: 100
            };
            16
        ]);
        Command::SetRow {
            pattern: pat,
            channel: id,
            steps,
        }
        .apply(&mut p)
        .unwrap();
    }
    p
}

fn bench_process(c: &mut Criterion) {
    let p = busy_project(32);
    let plan = RenderPlan::compile(&p, p.patterns[0].id);
    let (mut engine, mut handle) = Engine::new(48_000.0);
    handle.send(EngineCommand::SetPlan(Box::new(plan))).unwrap();
    handle.send(EngineCommand::Play).unwrap();
    let mut l = vec![0.0f32; 128];
    let mut r = vec![0.0f32; 128];
    let _ftz = nomus_engine::DenormalGuard::new();
    c.bench_function("engine_process_32ch_128f", |b| {
        b.iter(|| {
            engine.process(&mut l, &mut r);
            handle.drain_events(|_| {});
        });
    });
}

criterion_group!(benches, bench_process);
criterion_main!(benches);
