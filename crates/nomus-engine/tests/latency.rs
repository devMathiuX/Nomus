//! Plugin delay compensation: a plugin with latency must not move anything in time, live
//! or in an export, and plugins are told where the song is.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use assert_no_alloc::{AllocDisabler, assert_no_alloc};
use clack_extensions::latency::{PluginLatency, PluginLatencyImpl};
use clack_host::entry::PluginEntry;
use clack_plugin::plugin::features::{AUDIO_EFFECT, STEREO};
use clack_plugin::prelude::*;
use nomus_core::{Channel, ChannelId, Command, Effect, Instrument, Project, TrackSend};
use nomus_engine::{
    Engine, EngineCommand, EngineEvent, FxSync, MidiEvent, OfflinePlugins, PluginVoice, RenderPlan,
    SampleData,
};
use nomus_plugins::{HostedPlugin, bundle_c_path};

#[global_allocator]
static ALLOC: AllocDisabler = AllocDisabler;

const SR: f32 = 48_000.0;
const LATE: usize = 1_500;

/// Test effect: gives its input back `LATE` frames later, and says so.
struct Late;

struct LateMain;

struct LateProcessor {
    held: [Vec<f32>; 2],
    pos: usize,
}

/// Tempo and song position (as bits) the plugin last saw.
static TEMPO: AtomicU64 = AtomicU64::new(0);
static BEATS: AtomicU64 = AtomicU64::new(0);

impl Plugin for Late {
    type AudioProcessor<'a> = LateProcessor;
    type Shared<'a> = ();
    type MainThread<'a> = LateMain;

    fn declare_extensions(builder: &mut PluginExtensions<Self>, _shared: Option<&()>) {
        builder.register::<PluginLatency>();
    }
}

impl DefaultPluginFactory for Late {
    fn get_descriptor() -> PluginDescriptor {
        PluginDescriptor::new("org.nomus.test.late", "Late").with_features([AUDIO_EFFECT, STEREO])
    }

    fn new_shared(_host: HostSharedHandle<'_>) -> Result<(), PluginError> {
        Ok(())
    }

    fn new_main_thread<'a>(
        _host: HostMainThreadHandle<'a>,
        _shared: &'a (),
    ) -> Result<LateMain, PluginError> {
        Ok(LateMain)
    }
}

impl PluginMainThread<'_, ()> for LateMain {}

impl PluginLatencyImpl for LateMain {
    fn get(&self) -> u32 {
        LATE as u32
    }
}

impl<'a> PluginAudioProcessor<'a, (), LateMain> for LateProcessor {
    fn activate(
        _host: HostAudioProcessorHandle<'a>,
        _main_thread: &LateMain,
        _shared: &'a (),
        _config: PluginAudioConfiguration,
    ) -> Result<Self, PluginError> {
        Ok(Self {
            held: [vec![0.0; LATE], vec![0.0; LATE]],
            pos: 0,
        })
    }

    fn process(
        &mut self,
        process: Process,
        mut audio: Audio,
        _events: Events,
    ) -> Result<ProcessStatus, PluginError> {
        if let Some(t) = process.transport {
            TEMPO.store(t.tempo.to_bits(), Ordering::Relaxed);
            BEATS.store(t.song_pos_beats.to_float().to_bits(), Ordering::Relaxed);
        }
        let start = self.pos;
        for mut port in audio.port_pairs() {
            let Some(channels) = port.channels()?.into_f32() else {
                continue;
            };
            for (pair, held) in channels.into_iter().zip(&mut self.held) {
                if let ChannelPair::InputOutput(i, o) = pair {
                    self.pos = start;
                    for (o, i) in o.iter_mut().zip(i) {
                        *o = std::mem::replace(&mut held[self.pos], *i);
                        self.pos = (self.pos + 1) % LATE;
                    }
                }
            }
        }
        Ok(ProcessStatus::Continue)
    }
}

/// Plugins of an offline render: a [`Late`] in every plugin slot.
#[derive(Default)]
struct Lates(Vec<HostedPlugin>);

impl Lates {
    fn voice(&mut self) -> PluginVoice {
        let c = bundle_c_path(std::path::Path::new("/plugins/late.clap")).unwrap();
        let entry = PluginEntry::load_from_clack::<SinglePluginEntry<Late>>(&c).unwrap();
        let mut host = HostedPlugin::new(entry, "org.nomus.test.late").unwrap();
        let processor = host.activate(f64::from(SR)).unwrap();
        assert_eq!(host.latency() as usize, LATE);
        let tag = self.0.len() as u64;
        let voice = PluginVoice::new(processor, tag).with_latency(host.latency());
        self.0.push(host);
        voice
    }
}

impl OfflinePlugins for Lates {
    fn voices(&mut self, _: &RenderPlan, _: f32) -> Vec<(ChannelId, PluginVoice)> {
        Vec::new()
    }

    fn effects(&mut self, plan: &RenderPlan, _: f32) -> Vec<(usize, usize, PluginVoice)> {
        let mut out = Vec::new();
        for (t, track) in plan.mixer.tracks.iter().enumerate() {
            for slot in (0..track.plugins.len()).filter(|s| track.plugins[*s]) {
                out.push((t, slot, self.voice()));
            }
        }
        out
    }

    fn retire(&mut self, voice: PluginVoice) {
        self.0[voice.tag() as usize].deactivate(voice.into_processor());
    }
}

fn late() -> Effect {
    Effect::Plugin {
        id: "org.nomus.test.late".into(),
        name: "Late".into(),
        state: None,
    }
}

/// Three samplers on inserts 1, 2 and 3 playing noise-like files on different steps.
/// Insert 1 also sends to insert 4, and insert 2 has a compressor keyed by insert 1.
fn project() -> Project {
    let mut p = Project::new();
    let pat = p.patterns[0].id;
    for i in 0..3u8 {
        let id = ChannelId(p.next_id);
        let mut channel = Channel::new(
            id,
            "S",
            Instrument::Sampler {
                path: format!("{i}.wav"),
            },
        );
        channel.insert = i + 1;
        channel.volume = 0.2;
        Command::AddChannel {
            index: usize::from(i),
            channel,
            rows: vec![],
            notes: Vec::new(),
        }
        .apply(&mut p)
        .unwrap();
        for step in [0, 3 + u16::from(i)] {
            Command::toggle_step(&p, pat, id, step)
                .unwrap()
                .apply(&mut p)
                .unwrap();
        }
    }
    p.mixer.inserts[0]
        .sends
        .push(TrackSend { to: 4, level: 0.5 });
    p.mixer.inserts[1].effects[0] = Some(Effect::Compressor {
        threshold_db: -30.0,
        ratio: 8.0,
        attack: 0.001,
        release: 0.05,
        makeup_db: 0.0,
        sidechain: Some(1),
    });
    p
}

fn plan(p: &Project) -> RenderPlan {
    RenderPlan::compile_with(p, p.patterns[0].id, &|path| {
        let seed = path.as_bytes()[0] as usize;
        let left: Vec<f32> = (0..9_000)
            .map(|i| ((i * i * seed) % 997) as f32 / 997.0 - 0.5)
            .collect();
        Some(Arc::new(SampleData {
            right: left.iter().map(|s| -s).collect(),
            left,
            sample_rate: SR as u32,
        }))
    })
}

fn render(p: &Project) -> (Vec<f32>, Vec<f32>) {
    let mut plugins = Lates::default();
    nomus_engine::render_offline_with(plan(p), SR, 40_000, 512, None, &mut plugins)
}

/// Largest difference between two renders.
fn difference(a: &(Vec<f32>, Vec<f32>), b: &(Vec<f32>, Vec<f32>)) -> f32 {
    assert_eq!(a.0.len(), b.0.len());
    let l = a.0.iter().zip(&b.0);
    let r = a.1.iter().zip(&b.1);
    l.chain(r).map(|(x, y)| (x - y).abs()).fold(0.0, f32::max)
}

#[test]
fn latency_anywhere_in_the_mixer_moves_nothing_in_an_export() {
    let dry = render(&project());
    assert!(dry.0.iter().any(|s| s.abs() > 0.05));
    // (insert, slot): on the track that sends and is a key, on the keyed track before and
    // after its compressor, on the track fed by the send, and on the master.
    let master = u8::MAX;
    for places in [
        vec![(1, 0)],
        vec![(2, 1)],
        vec![(3, 0), (3, 4)],
        vec![(4, 2)],
        vec![(master, 0)],
        vec![(1, 0), (2, 1), (4, 0), (master, 3)],
    ] {
        let mut p = project();
        for &(insert, slot) in &places {
            if insert == master {
                p.mixer.master.effects[slot] = Some(late());
            } else {
                p.mixer.inserts[usize::from(insert) - 1].effects[slot] = Some(late());
            }
        }
        let d = difference(&dry, &render(&p));
        assert!(d < 1e-5, "{places:?}: {d}");
    }
}

#[test]
fn a_bypassed_or_half_mixed_plugin_stays_in_time() {
    let dry = render(&project());
    for (bypass, mix) in [(true, 1.0), (false, 0.5)] {
        let mut p = project();
        p.mixer.inserts[0].effects[0] = Some(late());
        p.mixer.inserts[0].slots[0].off = bypass;
        p.mixer.inserts[0].slots[0].mix = mix;
        let d = difference(&dry, &render(&p));
        assert!(d < 1e-5, "bypass {bypass}, mix {mix}: {d}");
    }
}

#[test]
fn live_playback_is_late_as_a_whole_and_never_allocates() {
    let dry = render(&project());
    let mut p = project();
    p.bpm = 120.0;
    p.mixer.inserts[1].effects[1] = Some(late());
    let mut plugins = Lates::default();
    let (mut engine, mut handle) = Engine::new(SR);
    let plan = plan(&p);
    for cmd in FxSync::default().commands(&plan, SR) {
        handle.send(cmd).unwrap();
    }
    handle
        .send(EngineCommand::SetFxPlugin {
            track: 2,
            slot: 1,
            voice: Some(Box::new(plugins.voice())),
        })
        .unwrap();
    handle.send(EngineCommand::SetPlan(Box::new(plan))).unwrap();
    handle.send(EngineCommand::SetMidiTarget(Some(0))).unwrap();
    handle.send(EngineCommand::Play).unwrap();
    engine.set_output_latency(500);
    let mut midi = handle.take_midi_input().unwrap();
    let mut out = (vec![0.0; 40_000 + LATE], vec![0.0; 40_000 + LATE]);
    let mut note = None;
    for (i, (l, r)) in out.0.chunks_mut(400).zip(out.1.chunks_mut(400)).enumerate() {
        assert_no_alloc(|| engine.process(l, r));
        if i == 0 {
            assert!(engine.take_started() && !engine.take_started());
            assert_eq!(engine.latency(), LATE);
        }
        if i == 99 {
            // Released right away, so it is not heard.
            midi.push(MidiEvent::NoteOff { key: 60 }).unwrap();
        }
        handle.drain_events(|e| {
            if let EngineEvent::MidiNote { steps, .. } = e {
                note = Some(steps);
            }
        });
    }
    let late_dry = (out.0[LATE..].to_vec(), out.1[LATE..].to_vec());
    assert!(out.0[..LATE].iter().all(|s| s.abs() < 1e-6));
    assert!(difference(&dry, &late_dry) < 1e-5);
    // The note came in after 100 blocks, but the player heard an earlier moment.
    let heard = (100.0 * 400.0 - LATE as f64 - 500.0) / 6_000.0;
    assert!((note.unwrap() - heard).abs() < 1e-6, "{note:?} {heard}");
}

#[test]
fn plugins_know_the_tempo_and_the_place_in_the_song() {
    let mut p = project();
    p.bpm = 90.0;
    p.mixer.inserts[0].effects[0] = Some(late());
    let mut plan = plan(&p);
    plan.origin = 32;
    let mut plugins = Lates::default();
    // Other tests write these too: look until ours is the last one seen.
    let seen = (0..50).any(|_| {
        nomus_engine::render_offline_with(
            plan.clone(),
            SR,
            8_000 - LATE,
            8_000,
            None,
            &mut plugins,
        );
        let tempo = f64::from_bits(TEMPO.load(Ordering::Relaxed));
        let beats = f64::from_bits(BEATS.load(Ordering::Relaxed));
        // 32 steps are 8 beats; the last block (of 1024) starts 7168 frames in.
        tempo == 90.0 && (beats - (8.0 + 7_168.0 / 32_000.0)).abs() < 1e-4
    });
    assert!(seen);
}
