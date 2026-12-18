//! Plugin instruments in the engine: sample-accurate notes, mixing, no allocation, and
//! voices returned for deallocation.

use assert_no_alloc::{AllocDisabler, assert_no_alloc};
use clack_host::entry::PluginEntry;
use clack_plugin::events::spaces::CoreEventSpace;
use clack_plugin::plugin::features::{INSTRUMENT, STEREO};
use clack_plugin::prelude::*;
use nomus_core::{Channel, ChannelId, Command, Instrument, Project};
use nomus_engine::{Engine, EngineCommand, PluginVoice, RenderPlan};
use nomus_plugins::{HostedPlugin, bundle_c_path};

#[global_allocator]
static ALLOC: AllocDisabler = AllocDisabler;

const SR: f32 = 48_000.0;
const LEVEL: f32 = 0.5;

/// Test instrument: outputs `LEVEL` on both channels while any note is held, with
/// sample-accurate event timing.
struct DcGate;

struct DcGateProcessor {
    held: i32,
}

impl Plugin for DcGate {
    type AudioProcessor<'a> = DcGateProcessor;
    type Shared<'a> = ();
    type MainThread<'a> = ();
}

impl DefaultPluginFactory for DcGate {
    fn get_descriptor() -> PluginDescriptor {
        PluginDescriptor::new("org.nomus.test.dcgate", "DC Gate")
            .with_features([INSTRUMENT, STEREO])
    }

    fn new_shared(_host: HostSharedHandle<'_>) -> Result<(), PluginError> {
        Ok(())
    }

    fn new_main_thread<'a>(
        _host: HostMainThreadHandle<'a>,
        _shared: &'a (),
    ) -> Result<(), PluginError> {
        Ok(())
    }
}

impl<'a> PluginAudioProcessor<'a, (), ()> for DcGateProcessor {
    fn activate(
        _host: HostAudioProcessorHandle<'a>,
        _main_thread: &(),
        _shared: &'a (),
        _config: PluginAudioConfiguration,
    ) -> Result<Self, PluginError> {
        Ok(Self { held: 0 })
    }

    fn process(
        &mut self,
        _process: Process,
        mut audio: Audio,
        events: Events,
    ) -> Result<ProcessStatus, PluginError> {
        let frames = audio.frames_count() as usize;
        let mut out = [0.0f32; 2048];
        for (i, o) in out.iter_mut().enumerate().take(frames) {
            for e in events.input {
                if e.header().time() as usize != i {
                    continue;
                }
                match e.as_core_event() {
                    Some(CoreEventSpace::NoteOn(_)) => self.held += 1,
                    Some(CoreEventSpace::NoteOff(_)) => self.held -= 1,
                    _ => {}
                }
            }
            *o = if self.held > 0 { LEVEL } else { 0.0 };
        }
        for mut port in audio.port_pairs() {
            let Some(channels) = port.channels()?.into_f32() else {
                continue;
            };
            for pair in channels {
                match pair {
                    ChannelPair::InputOutput(_, o) | ChannelPair::OutputOnly(o) => {
                        o.copy_from_slice(&out[..o.len()]);
                    }
                    ChannelPair::InPlace(io) => io.copy_from_slice(&out[..io.len()]),
                    ChannelPair::InputOnly(_) => {}
                }
            }
        }
        Ok(ProcessStatus::Continue)
    }
}

fn hosted() -> HostedPlugin {
    let c = bundle_c_path(std::path::Path::new("/plugins/dcgate.clap")).unwrap();
    let entry = PluginEntry::load_from_clack::<SinglePluginEntry<DcGate>>(&c).unwrap();
    HostedPlugin::new(entry, "org.nomus.test.dcgate").unwrap()
}

/// A project whose only channel is the plugin, playing steps 0 and 4.
fn plugin_project() -> (ChannelId, RenderPlan) {
    let mut p = Project::new();
    let id = ChannelId(p.next_id);
    Command::AddChannel {
        index: 0,
        channel: Channel::new(
            id,
            "DC Gate",
            Instrument::Plugin {
                id: "org.nomus.test.dcgate".into(),
                name: "DC Gate".into(),
                state: None,
            },
        ),
        rows: vec![],
        notes: Vec::new(),
    }
    .apply(&mut p)
    .unwrap();
    let pat = p.patterns[0].id;
    for step in [0, 4] {
        Command::toggle_step(&p, pat, id, step)
            .unwrap()
            .apply(&mut p)
            .unwrap();
    }
    (id, RenderPlan::compile(&p, pat))
}

#[test]
fn plugin_channels_play_steps_sample_accurately_without_allocating() {
    let (id, plan) = plugin_project();
    let mut host = hosted();
    let voice = Box::new(PluginVoice::new(host.activate(f64::from(SR)).unwrap(), 7));
    let (mut engine, mut handle) = Engine::new(SR);
    handle
        .send(EngineCommand::SetPlugin {
            channel: id,
            voice: Some(voice),
        })
        .unwrap();
    handle.send(EngineCommand::SetPlan(Box::new(plan))).unwrap();
    handle.send(EngineCommand::Play).unwrap();

    let frames = 30_000;
    let mut out = vec![0.0f32; frames];
    let mut r = vec![0.0f32; frames];
    // 120 BPM: a step is 6000 frames, the step gate 5250; step 4 starts at 24000, in the
    // middle of a 128-frame block.
    for (l, r) in out.chunks_mut(128).zip(r.chunks_mut(128)) {
        assert_no_alloc(|| engine.process(l, r));
    }
    assert!(out[0] > 0.0, "note on at frame 0");
    assert!(out[5_249] > 0.0, "still held at the end of the gate");
    assert!(out[5_250..24_000].iter().all(|s| *s == 0.0), "released");
    assert_eq!(out[23_999], 0.0);
    assert!(out[24_000] > 0.0, "step 4 starts exactly on frame 24000");

    // Removing the voice sends it back for deactivation on this thread.
    handle
        .send(EngineCommand::SetPlugin {
            channel: id,
            voice: None,
        })
        .unwrap();
    assert_no_alloc(|| engine.process(&mut out[..128], &mut r[..128]));
    assert!(out[..128].iter().all(|s| *s == 0.0), "silent once removed");
    let mut returned = handle.take_retired_plugins();
    assert_eq!(returned.len(), 1, "voice returned");
    assert_eq!(returned[0].tag(), 7);
    host.deactivate(returned.pop().unwrap().into_processor());
}

#[test]
fn long_host_buffers_are_split_into_plugin_blocks() {
    let (id, plan) = plugin_project();
    let mut host = hosted();
    let voice = Box::new(PluginVoice::new(host.activate(f64::from(SR)).unwrap(), 7));
    let (mut engine, mut handle) = Engine::new(SR);
    handle
        .send(EngineCommand::SetPlugin {
            channel: id,
            voice: Some(voice),
        })
        .unwrap();
    handle.send(EngineCommand::SetPlan(Box::new(plan))).unwrap();
    handle.send(EngineCommand::Play).unwrap();
    let mut l = vec![0.0f32; 30_000];
    let mut r = vec![0.0f32; 30_000];
    assert_no_alloc(|| engine.process(&mut l, &mut r));
    assert!(l[5_249] > 0.0 && l[5_250] == 0.0);
    assert!(l[23_999] == 0.0 && l[24_000] > 0.0);
}

/// Offline plugin source for the export test: one hosted instance per voice.
#[derive(Default)]
struct Offline {
    hosts: Vec<HostedPlugin>,
    retired: usize,
}

impl nomus_engine::OfflinePlugins for Offline {
    fn voices(&mut self, plan: &RenderPlan, sample_rate: f32) -> Vec<(ChannelId, PluginVoice)> {
        plan.channels
            .iter()
            .filter_map(|c| match c.voice {
                nomus_engine::PlanVoice::Plugin(id) => Some(id),
                _ => None,
            })
            .map(|id| {
                let mut host = hosted();
                let p = host.activate(f64::from(sample_rate)).unwrap();
                self.hosts.push(host);
                (id, PluginVoice::new(p, self.hosts.len() as u64 - 1))
            })
            .collect()
    }

    fn retire(&mut self, voice: PluginVoice) {
        let tag = voice.tag() as usize;
        self.hosts[tag].deactivate(voice.into_processor());
        self.retired += 1;
    }
}

#[test]
fn offline_renders_include_plugins_and_return_them() {
    let (_, plan) = plugin_project();
    let mut offline = Offline::default();
    let (l, _) =
        nomus_engine::render_offline_with(plan.clone(), SR, 30_000, 512, None, &mut offline);
    assert!(l[0] > 0.0 && l[5_250] == 0.0 && l[24_000] > 0.0);
    assert_eq!(offline.retired, 1, "the voice came back");
    // Without plugins the channel is silent.
    let (l, _) = nomus_engine::render_offline(plan, SR, 30_000, 512);
    assert!(l.iter().all(|s| *s == 0.0));
}
