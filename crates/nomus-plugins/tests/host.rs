//! Running a plugin built into the test binary: activation, audio, note events, and
//! no allocation on the processing path.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use clack_host::entry::PluginEntry;
use clack_plugin::events::spaces::CoreEventSpace;
use clack_plugin::plugin::features::{INSTRUMENT, STEREO};
use clack_plugin::prelude::*;
use nomus_plugins::{HostedPlugin, MAX_BLOCK, NoteEvent, bundle_c_path};

// --- allocation counter (per thread) ---

struct Counting;

thread_local! {
    static ALLOCS: Cell<usize> = const { Cell::new(0) };
}

// SAFETY: forwards to the system allocator; only counts.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let _ = ALLOCS.try_with(|a| a.set(a.get() + 1));
        // SAFETY: same contract as the caller's.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: same contract as the caller's.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

fn allocations(f: impl FnOnce()) -> usize {
    let before = ALLOCS.with(Cell::get);
    f();
    ALLOCS.with(Cell::get) - before
}

// --- test plugin: input × 0.5, plus 0.25 while any note is held ---

struct HalfGate;

struct HalfGateProcessor {
    held: i32,
}

impl Plugin for HalfGate {
    type AudioProcessor<'a> = HalfGateProcessor;
    type Shared<'a> = ();
    type MainThread<'a> = ();
}

impl DefaultPluginFactory for HalfGate {
    fn get_descriptor() -> PluginDescriptor {
        PluginDescriptor::new("org.nomus.test.halfgate", "Half Gate")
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

impl<'a> PluginAudioProcessor<'a, (), ()> for HalfGateProcessor {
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
        // Events apply from the start of the block (good enough for this test).
        for e in events.input {
            match e.as_core_event() {
                Some(CoreEventSpace::NoteOn(_)) => self.held += 1,
                Some(CoreEventSpace::NoteOff(_)) => self.held -= 1,
                _ => {}
            }
        }
        let gate = if self.held > 0 { 0.25 } else { 0.0 };
        for mut port in audio.port_pairs() {
            let Some(channels) = port.channels()?.into_f32() else {
                continue;
            };
            for pair in channels {
                match pair {
                    ChannelPair::InputOutput(i, o) => {
                        for (o, i) in o.iter_mut().zip(i) {
                            *o = i * 0.5 + gate;
                        }
                    }
                    ChannelPair::InPlace(io) => {
                        for s in io {
                            *s = *s * 0.5 + gate;
                        }
                    }
                    _ => {}
                }
            }
        }
        Ok(ProcessStatus::Continue)
    }
}

fn plugin() -> HostedPlugin {
    let c = bundle_c_path(std::path::Path::new("/plugins/halfgate.clap")).unwrap();
    let entry = PluginEntry::load_from_clack::<SinglePluginEntry<HalfGate>>(&c).unwrap();
    HostedPlugin::new(entry, "org.nomus.test.halfgate").unwrap()
}

#[test]
fn processes_audio_and_notes_without_allocating() {
    let mut host = plugin();
    let mut proc = host.activate(48_000.0).unwrap();
    let mut l = vec![1.0f32; 256];
    let mut r = vec![-1.0f32; 256];
    // First call starts processing (may allocate inside the plugin); warm up once.
    proc.process(&mut l, &mut r, &[]);
    assert_eq!((l[0], r[0]), (0.5, -0.5));

    l.fill(1.0);
    r.fill(-1.0);
    let on = [NoteEvent {
        frame: 10,
        key: 60,
        velocity: 0.8,
    }];
    let n = allocations(|| proc.process(&mut l, &mut r, &on));
    assert_eq!(n, 0, "process allocated {n} times");
    assert_eq!((l[0], r[0]), (0.75, -0.25));

    // A long block is split; the note-off lands in the second chunk.
    let frames = MAX_BLOCK + 100;
    let mut l = vec![0.0f32; frames];
    let mut r = vec![0.0f32; frames];
    let off = [NoteEvent {
        frame: (MAX_BLOCK + 10) as u32,
        key: 60,
        velocity: 0.0,
    }];
    let n = allocations(|| proc.process(&mut l, &mut r, &off));
    assert_eq!(n, 0);
    assert_eq!(l[0], 0.25, "still held in the first chunk");
    assert_eq!(l[frames - 1], 0.0, "released in the second chunk");

    host.deactivate(proc);
}

#[test]
fn unknown_plugin_ids_are_reported() {
    let c = bundle_c_path(std::path::Path::new("/plugins/halfgate.clap")).unwrap();
    let entry = PluginEntry::load_from_clack::<SinglePluginEntry<HalfGate>>(&c).unwrap();
    assert!(HostedPlugin::new(entry, "org.nomus.missing").is_err());
}

// --- state: a plugin that remembers one byte ---

struct Memo;

struct MemoMain {
    value: std::cell::Cell<u8>,
}

impl Plugin for Memo {
    type AudioProcessor<'a> = MemoProcessor;
    type Shared<'a> = ();
    type MainThread<'a> = MemoMain;

    fn declare_extensions(builder: &mut PluginExtensions<Self>, _shared: Option<&()>) {
        builder.register::<clack_extensions::state::PluginState>();
    }
}

impl DefaultPluginFactory for Memo {
    fn get_descriptor() -> PluginDescriptor {
        PluginDescriptor::new("org.nomus.test.memo", "Memo").with_features([INSTRUMENT, STEREO])
    }

    fn new_shared(_host: HostSharedHandle<'_>) -> Result<(), PluginError> {
        Ok(())
    }

    fn new_main_thread<'a>(
        _host: HostMainThreadHandle<'a>,
        _shared: &'a (),
    ) -> Result<MemoMain, PluginError> {
        Ok(MemoMain {
            value: std::cell::Cell::new(1),
        })
    }
}

impl PluginMainThread<'_, ()> for MemoMain {}

impl clack_extensions::state::PluginStateImpl for MemoMain {
    fn save(&self, output: &mut clack_plugin::stream::OutputStream) -> Result<(), PluginError> {
        use std::io::Write;
        output.write_all(&[self.value.get()])?;
        Ok(())
    }

    fn load(&self, input: &mut clack_plugin::stream::InputStream) -> Result<(), PluginError> {
        use std::io::Read;
        let mut b = [0u8; 1];
        input.read_exact(&mut b)?;
        self.value.set(b[0]);
        Ok(())
    }
}

struct MemoProcessor;

impl<'a> PluginAudioProcessor<'a, (), MemoMain> for MemoProcessor {
    fn activate(
        _host: HostAudioProcessorHandle<'a>,
        _main_thread: &MemoMain,
        _shared: &'a (),
        _config: PluginAudioConfiguration,
    ) -> Result<Self, PluginError> {
        Ok(Self)
    }

    fn process(&mut self, _: Process, _: Audio, _: Events) -> Result<ProcessStatus, PluginError> {
        Ok(ProcessStatus::Continue)
    }
}

#[test]
fn plugin_state_round_trips() {
    let c = bundle_c_path(std::path::Path::new("/plugins/memo.clap")).unwrap();
    let entry = PluginEntry::load_from_clack::<SinglePluginEntry<Memo>>(&c).unwrap();
    let mut a = HostedPlugin::new(entry.clone(), "org.nomus.test.memo").unwrap();
    assert_eq!(a.save_state().unwrap(), Some(vec![1]));
    assert!(a.load_state(&[42]).unwrap());
    let saved = a.save_state().unwrap().unwrap();
    assert_eq!(saved, vec![42]);
    let mut b = HostedPlugin::new(entry, "org.nomus.test.memo").unwrap();
    b.load_state(&saved).unwrap();
    assert_eq!(b.save_state().unwrap(), Some(vec![42]));
    assert!(b.load_state(&[]).is_err(), "truncated state is an error");

    // Plugins without the extension report no state.
    let mut plain = plugin();
    assert_eq!(plain.save_state().unwrap(), None);
    assert!(!plain.load_state(&[1]).unwrap());
}

// --- editor: a plugin with a floating window and a timer ---

struct Face;

struct FaceMain<'a> {
    host: HostMainThreadHandle<'a>,
    created: std::cell::Cell<u8>,
    shown: std::cell::Cell<u8>,
    ticks: std::cell::Cell<u8>,
}

impl Plugin for Face {
    type AudioProcessor<'a> = FaceProcessor;
    type Shared<'a> = ();
    type MainThread<'a> = FaceMain<'a>;

    fn declare_extensions(builder: &mut PluginExtensions<Self>, _shared: Option<&()>) {
        builder
            .register::<clack_extensions::gui::PluginGui>()
            .register::<clack_extensions::timer::PluginTimer>()
            .register::<clack_extensions::state::PluginState>();
    }
}

impl DefaultPluginFactory for Face {
    fn get_descriptor() -> PluginDescriptor {
        PluginDescriptor::new("org.nomus.test.face", "Face").with_features([INSTRUMENT, STEREO])
    }

    fn new_shared(_host: HostSharedHandle<'_>) -> Result<(), PluginError> {
        Ok(())
    }

    fn new_main_thread<'a>(
        host: HostMainThreadHandle<'a>,
        _shared: &'a (),
    ) -> Result<FaceMain<'a>, PluginError> {
        Ok(FaceMain {
            host,
            created: std::cell::Cell::new(0),
            shown: std::cell::Cell::new(0),
            ticks: std::cell::Cell::new(0),
        })
    }
}

impl<'a> PluginMainThread<'a, ()> for FaceMain<'a> {}

impl clack_extensions::gui::PluginGuiImpl for FaceMain<'_> {
    fn is_api_supported(&self, configuration: clack_extensions::gui::GuiConfiguration) -> bool {
        configuration.is_floating
    }

    fn get_preferred_api(&self) -> Option<clack_extensions::gui::GuiConfiguration<'_>> {
        None
    }

    fn create(&self, _: clack_extensions::gui::GuiConfiguration) -> Result<(), PluginError> {
        self.created.set(self.created.get() + 1);
        let timer = self
            .host
            .get_extension::<clack_extensions::timer::HostTimer>()
            .ok_or(PluginError::Message("no timer support"))?;
        timer
            .register_timer(&self.host, 0)
            .map_err(|_| PluginError::Message("timer refused"))?;
        Ok(())
    }

    fn destroy(&self) {
        self.created.set(self.created.get() - 1);
    }

    fn set_scale(&self, _: f64) -> Result<(), PluginError> {
        Ok(())
    }

    fn get_size(&self) -> Option<clack_extensions::gui::GuiSize> {
        None
    }

    fn set_size(&self, _: clack_extensions::gui::GuiSize) -> Result<(), PluginError> {
        Ok(())
    }

    fn set_parent(&self, _: clack_extensions::gui::Window) -> Result<(), PluginError> {
        Err(PluginError::Message("floating only"))
    }

    fn set_transient(&self, _: clack_extensions::gui::Window) -> Result<(), PluginError> {
        Ok(())
    }

    fn show(&self) -> Result<(), PluginError> {
        self.shown.set(1);
        Ok(())
    }

    fn hide(&self) -> Result<(), PluginError> {
        self.shown.set(0);
        Ok(())
    }
}

impl clack_extensions::timer::PluginTimerImpl for FaceMain<'_> {
    fn on_timer(&self, _: clack_extensions::timer::TimerId) {
        self.ticks.set(self.ticks.get().saturating_add(1));
    }
}

/// The "state" reports what the editor did: [created, shown, timer ticks > 0].
impl clack_extensions::state::PluginStateImpl for FaceMain<'_> {
    fn save(&self, output: &mut clack_plugin::stream::OutputStream) -> Result<(), PluginError> {
        use std::io::Write;
        output.write_all(&[
            self.created.get(),
            self.shown.get(),
            u8::from(self.ticks.get() > 0),
        ])?;
        Ok(())
    }

    fn load(&self, _: &mut clack_plugin::stream::InputStream) -> Result<(), PluginError> {
        Ok(())
    }
}

struct FaceProcessor;

impl<'a> PluginAudioProcessor<'a, (), FaceMain<'a>> for FaceProcessor {
    fn activate(
        _host: HostAudioProcessorHandle<'a>,
        _main_thread: &FaceMain<'a>,
        _shared: &'a (),
        _config: PluginAudioConfiguration,
    ) -> Result<Self, PluginError> {
        Ok(Self)
    }

    fn process(&mut self, _: Process, _: Audio, _: Events) -> Result<ProcessStatus, PluginError> {
        Ok(ProcessStatus::Continue)
    }
}

#[test]
fn editors_open_tick_timers_and_close() {
    let c = bundle_c_path(std::path::Path::new("/plugins/face.clap")).unwrap();
    let entry = PluginEntry::load_from_clack::<SinglePluginEntry<Face>>(&c).unwrap();
    let mut p = HostedPlugin::new(entry, "org.nomus.test.face").unwrap();
    assert!(p.has_editor());
    assert_eq!(p.tick(), None, "nothing to do while closed");
    p.open_editor("Face — Nomus").unwrap();
    assert!(p.editor_open());
    assert_eq!(p.save_state().unwrap(), Some(vec![1, 1, 0]));
    let wait = p
        .tick()
        .expect("an open editor with a timer asks to be ticked");
    std::thread::sleep(wait + std::time::Duration::from_millis(2));
    p.tick();
    assert_eq!(p.save_state().unwrap(), Some(vec![1, 1, 1]), "timer fired");
    p.open_editor("again").unwrap();
    assert_eq!(
        p.save_state().unwrap().unwrap()[0],
        1,
        "opening twice is a no-op"
    );
    p.close_editor();
    assert!(!p.editor_open());
    assert_eq!(p.save_state().unwrap().unwrap()[..2], [0, 0]);

    // Plugins without a gui have no editor.
    let mut plain = plugin();
    assert!(!plain.has_editor());
    assert!(plain.open_editor("x").is_err());
}
