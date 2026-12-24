//! Plugin instruments in the engine: sample-accurate notes, mixing, no allocation, and
//! voices returned for deallocation.

use assert_no_alloc::{AllocDisabler, assert_no_alloc};
use clack_host::entry::PluginEntry;
use clack_plugin::events::spaces::CoreEventSpace;
use clack_plugin::plugin::features::{AUDIO_EFFECT, INSTRUMENT, STEREO};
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

/// Test effect: flips the polarity of its input and halves it.
struct Flip;

struct FlipProcessor;

impl Plugin for Flip {
    type AudioProcessor<'a> = FlipProcessor;
    type Shared<'a> = ();
    type MainThread<'a> = ();
}

impl DefaultPluginFactory for Flip {
    fn get_descriptor() -> PluginDescriptor {
        PluginDescriptor::new("org.nomus.test.flip", "Flip").with_features([AUDIO_EFFECT, STEREO])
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

impl<'a> PluginAudioProcessor<'a, (), ()> for FlipProcessor {
    fn activate(
        _host: HostAudioProcessorHandle<'a>,
        _main_thread: &(),
        _shared: &'a (),
        _config: PluginAudioConfiguration,
    ) -> Result<Self, PluginError> {
        Ok(Self)
    }

    fn process(
        &mut self,
        _process: Process,
        mut audio: Audio,
        _events: Events,
    ) -> Result<ProcessStatus, PluginError> {
        for mut port in audio.port_pairs() {
            let Some(channels) = port.channels()?.into_f32() else {
                continue;
            };
            for pair in channels {
                match pair {
                    ChannelPair::InputOutput(i, o) => {
                        for (o, i) in o.iter_mut().zip(i) {
                            *o = -0.5 * i;
                        }
                    }
                    ChannelPair::InPlace(io) => io.iter_mut().for_each(|s| *s *= -0.5),
                    ChannelPair::OutputOnly(o) => o.fill(0.0),
                    ChannelPair::InputOnly(_) => {}
                }
            }
        }
        Ok(ProcessStatus::Continue)
    }
}

fn hosted_flip() -> HostedPlugin {
    let c = bundle_c_path(std::path::Path::new("/plugins/flip.clap")).unwrap();
    let entry = PluginEntry::load_from_clack::<SinglePluginEntry<Flip>>(&c).unwrap();
    HostedPlugin::new(entry, "org.nomus.test.flip").unwrap()
}

/// The plugin project with its channel on insert 1, which has the Flip effect in slot 1.
fn effect_project() -> (ChannelId, RenderPlan) {
    let mut p = Project::new();
    let id = ChannelId(p.next_id);
    let mut channel = Channel::new(
        id,
        "DC Gate",
        Instrument::Plugin {
            id: "org.nomus.test.dcgate".into(),
            name: "DC Gate".into(),
            state: None,
        },
    );
    channel.insert = 1;
    Command::AddChannel {
        index: 0,
        channel,
        rows: vec![],
        notes: Vec::new(),
    }
    .apply(&mut p)
    .unwrap();
    let pat = p.patterns[0].id;
    Command::toggle_step(&p, pat, id, 0)
        .unwrap()
        .apply(&mut p)
        .unwrap();
    p.mixer.inserts[0].effects[1] = Some(nomus_core::Effect::Plugin {
        id: "org.nomus.test.flip".into(),
        name: "Flip".into(),
        state: None,
    });
    let plan = RenderPlan::compile(&p, pat);
    assert!(plan.mixer.tracks[1].plugins[1] && plan.mixer.tracks[1].effects[1].is_none());
    (id, plan)
}

#[test]
fn effect_plugins_process_their_mixer_track_without_allocating() {
    let (id, plan) = effect_project();
    let mut synth = hosted();
    let mut flip = hosted_flip();
    let (mut engine, mut handle) = Engine::new(SR);
    let voice = PluginVoice::new(synth.activate(f64::from(SR)).unwrap(), 1);
    handle
        .send(EngineCommand::SetPlugin {
            channel: id,
            voice: Some(Box::new(voice)),
        })
        .unwrap();
    handle.send(EngineCommand::SetPlan(Box::new(plan))).unwrap();
    handle.send(EngineCommand::Play).unwrap();
    let (mut l, mut r) = (vec![0.0f32; 256], vec![0.0f32; 256]);
    assert_no_alloc(|| engine.process(&mut l, &mut r));
    let dry = l[10];
    assert!(dry > 0.0, "plays dry until the effect is installed");

    let fx = PluginVoice::new(flip.activate(f64::from(SR)).unwrap(), 2);
    handle
        .send(EngineCommand::SetFxPlugin {
            track: 1,
            slot: 1,
            voice: Some(Box::new(fx)),
        })
        .unwrap();
    assert_no_alloc(|| engine.process(&mut l, &mut r));
    assert!(
        l[10] < 0.0 && r[10] < 0.0,
        "flipped by the effect: {}",
        l[10]
    );
    assert!((l[10] + dry * 0.5).abs() < 0.05, "and halved");

    handle
        .send(EngineCommand::SetFxPlugin {
            track: 1,
            slot: 1,
            voice: None,
        })
        .unwrap();
    assert_no_alloc(|| engine.process(&mut l, &mut r));
    assert!(l[10] > 0.0, "dry again once removed");
    let mut back = handle.take_retired_plugins();
    assert_eq!(back.len(), 1);
    assert_eq!(back[0].tag(), 2);
    flip.deactivate(back.pop().unwrap().into_processor());
}

#[test]
fn a_reordered_effect_plugin_keeps_running_in_its_new_slot() {
    let (id, plan) = effect_project();
    let mut moved = plan.clone();
    moved.mixer.tracks[1].plugins.swap(1, 4);
    let mut synth = hosted();
    let mut flip = hosted_flip();
    let (mut engine, mut handle) = Engine::new(SR);
    let voice = |p: &mut HostedPlugin, tag| {
        Some(Box::new(PluginVoice::new(
            p.activate(f64::from(SR)).unwrap(),
            tag,
        )))
    };
    let setup = [
        EngineCommand::SetPlugin {
            channel: id,
            voice: voice(&mut synth, 1),
        },
        EngineCommand::SetFxPlugin {
            track: 1,
            slot: 1,
            voice: voice(&mut flip, 2),
        },
        EngineCommand::SetPlan(Box::new(plan)),
        EngineCommand::Play,
    ];
    for c in setup {
        handle.send(c).unwrap();
    }
    let (mut l, mut r) = (vec![0.0f32; 256], vec![0.0f32; 256]);
    assert_no_alloc(|| engine.process(&mut l, &mut r));
    assert!(l[10] < 0.0, "flipped in slot 1");
    handle
        .send(EngineCommand::SwapFxPlugins {
            track: 1,
            a: 1,
            b: 4,
        })
        .unwrap();
    handle
        .send(EngineCommand::SetPlan(Box::new(moved)))
        .unwrap();
    assert_no_alloc(|| engine.process(&mut l, &mut r));
    assert!(l[10] < 0.0, "still flipped in slot 4");
    assert!(handle.take_retired_plugins().is_empty(), "never restarted");
}

/// Offline source with the effect too.
#[derive(Default)]
struct OfflineFx {
    inner: Offline,
    flips: Vec<HostedPlugin>,
}

impl nomus_engine::OfflinePlugins for OfflineFx {
    fn voices(&mut self, plan: &RenderPlan, sample_rate: f32) -> Vec<(ChannelId, PluginVoice)> {
        self.inner.voices(plan, sample_rate)
    }

    fn retire(&mut self, voice: PluginVoice) {
        if voice.tag() >= 1000 {
            let i = (voice.tag() - 1000) as usize;
            self.flips[i].deactivate(voice.into_processor());
            self.inner.retired += 1;
        } else {
            self.inner.retire(voice);
        }
    }

    fn effects(&mut self, plan: &RenderPlan, sample_rate: f32) -> Vec<(usize, usize, PluginVoice)> {
        let mut out = Vec::new();
        for (t, track) in plan.mixer.tracks.iter().enumerate() {
            for (slot, _) in track.plugins.iter().enumerate().filter(|(_, p)| **p) {
                let mut host = hosted_flip();
                let p = host.activate(f64::from(sample_rate)).unwrap();
                self.flips.push(host);
                out.push((t, slot, PluginVoice::new(p, 999 + self.flips.len() as u64)));
            }
        }
        out
    }
}

#[test]
fn offline_renders_include_effect_plugins() {
    let (_, plan) = effect_project();
    let mut offline = OfflineFx::default();
    let (l, _) = nomus_engine::render_offline_with(plan, SR, 2_000, 512, None, &mut offline);
    assert!(l[100] < 0.0, "effect applied in the export");
    assert_eq!(offline.inner.retired, 2, "instrument and effect came back");
}

/// Test effect with one automatable parameter, `Gain` (id 1, `0.0..=2.0`), applied to its
/// input sample-accurately from parameter events.
struct Gain;

struct GainMain;

struct GainProcessor {
    gain: f64,
}

impl Plugin for Gain {
    type AudioProcessor<'a> = GainProcessor;
    type Shared<'a> = ();
    type MainThread<'a> = GainMain;

    fn declare_extensions(builder: &mut PluginExtensions<Self>, _shared: Option<&()>) {
        builder.register::<clack_extensions::params::PluginParams>();
    }
}

impl DefaultPluginFactory for Gain {
    fn get_descriptor() -> PluginDescriptor {
        PluginDescriptor::new("org.nomus.test.gain", "Gain").with_features([AUDIO_EFFECT, STEREO])
    }

    fn new_shared(_host: HostSharedHandle<'_>) -> Result<(), PluginError> {
        Ok(())
    }

    fn new_main_thread<'a>(
        _host: HostMainThreadHandle<'a>,
        _shared: &'a (),
    ) -> Result<GainMain, PluginError> {
        Ok(GainMain)
    }
}

impl PluginMainThread<'_, ()> for GainMain {}

impl clack_extensions::params::PluginMainThreadParams for GainMain {
    fn count(&self) -> u32 {
        1
    }

    fn get_info(&self, index: u32, info: &mut clack_extensions::params::ParamInfoWriter) {
        use clack_extensions::params::{ParamInfo, ParamInfoFlags};
        if index == 0 {
            info.set(&ParamInfo {
                id: ClapId::new(1),
                flags: ParamInfoFlags::IS_AUTOMATABLE,
                cookie: clack_plugin::utils::Cookie::default(),
                name: b"Gain",
                module: b"",
                min_value: 0.0,
                max_value: 2.0,
                default_value: 1.0,
            });
        }
    }

    fn get_value(&self, id: ClapId) -> Option<f64> {
        (id == ClapId::new(1)).then_some(1.0)
    }

    fn value_to_text(
        &self,
        _id: ClapId,
        value: f64,
        writer: &mut clack_extensions::params::ParamDisplayWriter,
    ) -> std::fmt::Result {
        use std::fmt::Write;
        write!(writer, "{value:.2}")
    }

    fn text_to_value(&self, _id: ClapId, text: &std::ffi::CStr) -> Option<f64> {
        text.to_str().ok()?.parse().ok()
    }

    fn flush(&self, _input: &InputEvents, _output: &mut OutputEvents) {}
}

impl clack_extensions::params::PluginAudioProcessorParams for GainProcessor {
    fn flush(&mut self, input: &InputEvents, _output: &mut OutputEvents) {
        for e in input {
            if let Some(CoreEventSpace::ParamValue(p)) = e.as_core_event() {
                self.gain = p.value();
            }
        }
    }
}

impl<'a> PluginAudioProcessor<'a, (), GainMain> for GainProcessor {
    fn activate(
        _host: HostAudioProcessorHandle<'a>,
        _main_thread: &GainMain,
        _shared: &'a (),
        _config: PluginAudioConfiguration,
    ) -> Result<Self, PluginError> {
        Ok(Self { gain: 1.0 })
    }

    fn process(
        &mut self,
        _process: Process,
        mut audio: Audio,
        events: Events,
    ) -> Result<ProcessStatus, PluginError> {
        for e in events.input {
            if let Some(CoreEventSpace::ParamValue(p)) = e.as_core_event() {
                self.gain = p.value();
            }
        }
        let g = self.gain as f32;
        for mut port in audio.port_pairs() {
            let Some(channels) = port.channels()?.into_f32() else {
                continue;
            };
            for pair in channels {
                match pair {
                    ChannelPair::InputOutput(i, o) => {
                        for (o, i) in o.iter_mut().zip(i) {
                            *o = g * i;
                        }
                    }
                    ChannelPair::InPlace(io) => io.iter_mut().for_each(|s| *s *= g),
                    ChannelPair::OutputOnly(o) => o.fill(0.0),
                    ChannelPair::InputOnly(_) => {}
                }
            }
        }
        Ok(ProcessStatus::Continue)
    }
}

/// A held DC Gate note (8 steps, gate on every step) into insert 1, whose slot 1 is the
/// Gain effect, with a clip moving Gain from 2.0 (first half) to 0.0 (second half).
fn gain_automation_project() -> (ChannelId, RenderPlan) {
    use nomus_core::{
        AutomationPoint, AutomationTarget, Clip, ClipSource, PluginOwner, TICKS_PER_STEP,
    };
    let mut p = Project::new();
    let id = ChannelId(p.next_id);
    let mut channel = Channel::new(
        id,
        "DC Gate",
        Instrument::Plugin {
            id: "org.nomus.test.dcgate".into(),
            name: "DC Gate".into(),
            state: None,
        },
    );
    channel.insert = 1;
    Command::AddChannel {
        index: 0,
        channel,
        rows: vec![],
        notes: Vec::new(),
    }
    .apply(&mut p)
    .unwrap();
    let pat = p.patterns[0].id;
    for step in 0..8 {
        Command::toggle_step(&p, pat, id, step)
            .unwrap()
            .apply(&mut p)
            .unwrap();
    }
    p.mixer.inserts[0].effects[0] = Some(nomus_core::Effect::Plugin {
        id: "org.nomus.test.gain".into(),
        name: "Gain".into(),
        state: None,
    });
    let point = |tick, value| AutomationPoint { tick, value };
    p.playlist.clips = vec![
        Clip {
            track: 0,
            start: 0,
            length: 8,
            source: ClipSource::Pattern(pat),
            ..Default::default()
        },
        Clip {
            track: 1,
            start: 0,
            length: 8,
            source: ClipSource::Automation {
                target: AutomationTarget::PluginParam {
                    owner: PluginOwner::Slot { track: 1, slot: 0 },
                    param: 1,
                },
                points: vec![
                    point(0, 1000),
                    point(4 * TICKS_PER_STEP - 1, 1000),
                    point(4 * TICKS_PER_STEP, 0),
                ],
            },
            ..Default::default()
        },
    ];
    (id, RenderPlan::compile_song(&p, &|_| None))
}

#[test]
fn plugin_parameters_follow_automation_clips() {
    let c = bundle_c_path(std::path::Path::new("/plugins/gain.clap")).unwrap();
    let entry = PluginEntry::load_from_clack::<SinglePluginEntry<Gain>>(&c).unwrap();
    let mut gain = HostedPlugin::new(entry, "org.nomus.test.gain").unwrap();
    let params = gain.params();
    assert_eq!(params.len(), 1);
    assert_eq!((params[0].id, params[0].name.as_str()), (1, "Gain"));
    assert_eq!(
        (params[0].min, params[0].max, params[0].default),
        (0.0, 2.0, 1.0)
    );

    let (id, plan) = gain_automation_project();
    assert_eq!(plan.params.len(), 1);

    let mut synth = hosted();
    let (mut engine, mut handle) = Engine::new(SR);
    let voice = PluginVoice::new(synth.activate(f64::from(SR)).unwrap(), 1);
    let fx = PluginVoice::new(gain.activate(f64::from(SR)).unwrap(), 2)
        .with_params(params.iter().map(|p| (p.id, p.min, p.max)));
    handle
        .send(EngineCommand::SetPlugin {
            channel: id,
            voice: Some(Box::new(voice)),
        })
        .unwrap();
    handle
        .send(EngineCommand::SetFxPlugin {
            track: 1,
            slot: 0,
            voice: Some(Box::new(fx)),
        })
        .unwrap();
    handle.send(EngineCommand::SetPlan(Box::new(plan))).unwrap();
    handle.send(EngineCommand::Play).unwrap();
    // 120 BPM: a step is 6000 frames.
    let (mut l, mut r) = (vec![0.0f32; 36_000], vec![0.0f32; 36_000]);
    for (l, r) in l.chunks_mut(128).zip(r.chunks_mut(128)) {
        assert_no_alloc(|| engine.process(l, r));
    }
    let loud = l[1_000];
    assert!(loud > 0.0, "gain 2.0 at the start");
    assert!(
        l[30_000] == 0.0,
        "gain 0.0 in the second half: {}",
        l[30_000]
    );
    assert!(
        (l[3_000] - loud).abs() < 1e-6,
        "steady through the first half"
    );
}
