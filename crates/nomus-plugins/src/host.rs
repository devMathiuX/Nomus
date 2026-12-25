//! Instantiating CLAP plugins and running them on the audio thread.
//!
//! [`HostedPlugin`] lives on the main (UI) thread and owns the plugin instance.
//! [`ClapProcessor`] is created from it, moves to the audio thread, and processes stereo
//! blocks with note events. All buffers are preallocated when the plugin is activated,
//! so [`ClapProcessor::process`] does not allocate. When the processor is no longer
//! needed it goes back to the main thread and is handed to [`HostedPlugin::deactivate`].

use std::ffi::CString;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use clack_extensions::gui::{HostGui, PluginGui};
use clack_extensions::latency::{HostLatency, HostLatencyImpl, PluginLatency};
use clack_extensions::params::{ParamInfoBuffer, ParamInfoFlags, PluginParams};
use clack_extensions::state::PluginState;
use clack_extensions::timer::{HostTimer, PluginTimer};
use clack_host::events::event_types::{
    NoteOffEvent, NoteOnEvent, ParamValueEvent, TransportEvent, TransportFlags,
};
use clack_host::events::{EventFlags, EventHeader, Match};
use clack_host::prelude::*;
use clack_host::utils::{BeatTime, SecondsTime};

use crate::ScanError;
use crate::editor::MainThread;

/// Largest block the processor accepts; longer blocks are split.
pub const MAX_BLOCK: usize = 1024;
/// Note events buffered per block.
const MAX_EVENTS: usize = 256;

/// Flags a plugin raises from any thread (restart, process, main-thread callback).
#[derive(Debug, Default)]
pub struct HostRequests {
    /// The plugin asked to be deactivated and reactivated.
    pub restart: AtomicBool,
    /// The plugin asked to be woken up for processing.
    pub process: AtomicBool,
    /// The plugin asked for `on_main_thread` to be called.
    pub callback: AtomicBool,
}

impl HostRequests {
    /// Reads and clears the main-thread callback request.
    pub fn take_callback(&self) -> bool {
        self.callback.swap(false, Ordering::AcqRel)
    }
}

/// Host side shared between threads.
pub struct Shared {
    requests: Arc<HostRequests>,
    /// The plugin's state extension, if it has one (set while initializing).
    pub(crate) state: OnceLock<Option<PluginState>>,
    /// The plugin's gui extension, if it has one.
    pub(crate) gui: OnceLock<Option<PluginGui>>,
    /// The plugin's timer extension, if it has one.
    pub(crate) timer: OnceLock<Option<PluginTimer>>,
    /// The plugin's params extension, if it has one.
    pub(crate) params: OnceLock<Option<PluginParams>>,
    /// The plugin's latency extension, if it has one.
    pub(crate) latency: OnceLock<Option<PluginLatency>>,
    /// The plugin reported that the user closed its editor window.
    pub(crate) editor_closed: AtomicBool,
}

impl<'a> SharedHandler<'a> for Shared {
    fn initializing(&self, instance: InitializingPluginHandle<'a>) {
        let _ = self.state.set(instance.get_extension());
        let _ = self.gui.set(instance.get_extension());
        let _ = self.timer.set(instance.get_extension());
        let _ = self.params.set(instance.get_extension());
        let _ = self.latency.set(instance.get_extension());
    }

    fn request_restart(&self) {
        self.requests.restart.store(true, Ordering::Release);
    }

    fn request_process(&self) {
        self.requests.process.store(true, Ordering::Release);
    }

    fn request_callback(&self) {
        self.requests.callback.store(true, Ordering::Release);
    }
}

/// Nomus' host type for clack.
pub struct NomusHost;

impl HostHandlers for NomusHost {
    type Shared<'a> = Shared;
    type MainThread<'a> = MainThread;
    type AudioProcessor<'a> = ();

    fn declare_extensions(builder: &mut HostExtensions<Self>, _shared: &Shared) {
        builder
            .register::<HostGui>()
            .register::<HostTimer>()
            .register::<HostLatency>();
    }
}

impl HostLatencyImpl for MainThread {
    /// Plugins only change their latency while they are activated, and it is read right
    /// after that ([`HostedPlugin::latency`]).
    fn changed(&self) {}
}

/// Where the song is, as plugins see it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transport {
    /// Whether the song is playing.
    pub playing: bool,
    /// Tempo in beats per minute.
    pub tempo: f64,
    /// Beats in a bar (time-signature numerator).
    pub beats_per_bar: u8,
    /// Note value of one beat of the bar (time-signature denominator).
    pub beat_unit: u8,
    /// Song position in quarter notes.
    pub beats: f64,
}

impl Default for Transport {
    fn default() -> Self {
        Self {
            playing: false,
            tempo: 120.0,
            beats_per_bar: 4,
            beat_unit: 4,
            beats: 0.0,
        }
    }
}

impl Transport {
    /// Song position in seconds.
    pub fn seconds(&self) -> f64 {
        self.beats * 60.0 / self.tempo.max(1.0)
    }

    /// Number of the current bar, from `0`, and the quarter note it starts on.
    pub fn bar(&self) -> (f64, f64) {
        let len = f64::from(self.beats_per_bar.max(1)) * 4.0 / f64::from(self.beat_unit.max(1));
        let bar = (self.beats / len).floor();
        (bar, bar * len)
    }

    fn clap(&self) -> TransportEvent {
        let (bar, bar_start) = self.bar();
        let mut flags = TransportFlags::HAS_TEMPO
            | TransportFlags::HAS_BEATS_TIMELINE
            | TransportFlags::HAS_SECONDS_TIMELINE
            | TransportFlags::HAS_TIME_SIGNATURE;
        flags.set(TransportFlags::IS_PLAYING, self.playing);
        TransportEvent {
            header: EventHeader::new_core(0, EventFlags::empty()),
            flags,
            song_pos_beats: BeatTime::from_float(self.beats),
            song_pos_seconds: SecondsTime::from_float(self.seconds()),
            tempo: self.tempo,
            tempo_inc: 0.0,
            loop_start_beats: BeatTime::default(),
            loop_end_beats: BeatTime::default(),
            loop_start_seconds: SecondsTime::default(),
            loop_end_seconds: SecondsTime::default(),
            bar_start: BeatTime::from_float(bar_start),
            bar_number: bar as i32,
            time_signature_numerator: u16::from(self.beats_per_bar.max(1)),
            time_signature_denominator: u16::from(self.beat_unit.max(1)),
        }
    }
}

/// A note event for [`ClapProcessor::process`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NoteEvent {
    /// Frame offset inside the block.
    pub frame: u32,
    /// MIDI key.
    pub key: u8,
    /// Velocity `0.0..=1.0`; `0.0` is a note-off.
    pub velocity: f32,
}

/// A parameter value change for [`ClapProcessor::process_with`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ParamChange {
    /// Frame offset inside the block.
    pub frame: u32,
    /// CLAP parameter id.
    pub id: u32,
    /// New plain value (within the parameter's range).
    pub value: f64,
}

/// An automatable parameter of a plugin.
#[derive(Debug, Clone, PartialEq)]
pub struct ParamInfo {
    /// CLAP parameter id.
    pub id: u32,
    /// Display name (with its module path, if any, e.g. `Filter/Cutoff`).
    pub name: String,
    /// Lowest plain value.
    pub min: f64,
    /// Highest plain value.
    pub max: f64,
    /// Default plain value.
    pub default: f64,
}

/// A plugin instance, owned by the main thread.
pub struct HostedPlugin {
    pub(crate) instance: PluginInstance<NomusHost>,
    requests: Arc<HostRequests>,
    pub(crate) editor_open: bool,
    // Keeps the bundle loaded for as long as the instance exists.
    _entry: PluginEntry,
}

impl std::fmt::Debug for HostedPlugin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostedPlugin").finish_non_exhaustive()
    }
}

impl HostedPlugin {
    /// Creates the plugin `id` from a loaded `entry`.
    pub fn new(entry: PluginEntry, id: &str) -> Result<Self, ScanError> {
        let err = |message: String| ScanError::Instantiate {
            id: id.to_owned(),
            message,
        };
        let c_id = CString::new(id).map_err(|e| err(e.to_string()))?;
        let info = HostInfo::new(
            "Nomus",
            "Nomus contributors",
            "https://github.com/devMathiuX/Nomus",
            env!("CARGO_PKG_VERSION"),
        )
        .map_err(|e| err(e.to_string()))?;
        let requests = Arc::new(HostRequests::default());
        let shared_requests = Arc::clone(&requests);
        let instance = PluginInstance::<NomusHost>::new(
            move |()| Shared {
                requests: shared_requests,
                state: OnceLock::new(),
                gui: OnceLock::new(),
                timer: OnceLock::new(),
                params: OnceLock::new(),
                latency: OnceLock::new(),
                editor_closed: AtomicBool::new(false),
            },
            |_| MainThread::default(),
            &entry,
            &c_id,
            &info,
        )
        .map_err(|e| err(e.to_string()))?;
        Ok(Self {
            instance,
            requests,
            editor_open: false,
            _entry: entry,
        })
    }

    /// Reads the shared host data (`None` before the plugin finished initializing).
    pub(crate) fn shared<R>(&self, f: impl FnOnce(&Shared) -> Option<R>) -> Option<R> {
        self.instance.access_shared_handler(f)
    }

    /// The plugin's main-thread handle.
    pub(crate) fn main_handle(&mut self) -> PluginMainThreadHandle<'_> {
        self.instance.plugin_handle()
    }

    fn state_ext(&mut self) -> Option<PluginState> {
        self.shared(|h| h.state.get().copied().flatten())
    }

    /// Saves the plugin's state. `Ok(None)` if the plugin has no state to save.
    pub fn save_state(&mut self) -> Result<Option<Vec<u8>>, ScanError> {
        let Some(ext) = self.state_ext() else {
            return Ok(None);
        };
        let mut out = Vec::new();
        ext.save(&self.instance.plugin_handle(), &mut out)
            .map_err(|e| ScanError::State(e.to_string()))?;
        Ok(Some(out))
    }

    /// Restores a state from [`HostedPlugin::save_state`]. Returns `false` if the plugin
    /// cannot load state at all.
    pub fn load_state(&mut self, data: &[u8]) -> Result<bool, ScanError> {
        let Some(ext) = self.state_ext() else {
            return Ok(false);
        };
        ext.load(
            &self.instance.plugin_handle(),
            &mut std::io::Cursor::new(data),
        )
        .map_err(|e| ScanError::State(e.to_string()))?;
        Ok(true)
    }

    /// The plugin's automatable, visible, writable parameters.
    pub fn params(&mut self) -> Vec<ParamInfo> {
        let Some(ext) = self.shared(|h| h.params.get().copied().flatten()) else {
            return Vec::new();
        };
        let handle = self.instance.plugin_handle();
        let mut out = Vec::new();
        let mut buffer = ParamInfoBuffer::new();
        for i in 0..ext.count(&handle) {
            let Some(info) = ext.get_info(&handle, i, &mut buffer) else {
                continue;
            };
            if !info.flags.contains(ParamInfoFlags::IS_AUTOMATABLE)
                || info
                    .flags
                    .intersects(ParamInfoFlags::IS_HIDDEN | ParamInfoFlags::IS_READONLY)
                || !(info.min_value.is_finite() && info.max_value.is_finite())
                || info.max_value <= info.min_value
            {
                continue;
            }
            let text = |b: &[u8]| {
                let end = b.iter().position(|c| *c == 0).unwrap_or(b.len());
                String::from_utf8_lossy(&b[..end]).trim().to_owned()
            };
            let (module, name) = (text(info.module), text(info.name));
            out.push(ParamInfo {
                id: info.id.get(),
                name: if module.is_empty() {
                    name
                } else {
                    format!("{module}/{name}")
                },
                min: info.min_value,
                max: info.max_value,
                default: info.default_value.clamp(info.min_value, info.max_value),
            });
        }
        out
    }

    /// How many frames late the plugin's output is. Ask once it is active.
    pub fn latency(&mut self) -> u32 {
        self.shared(|h| h.latency.get().copied().flatten())
            .map_or(0, |ext| ext.get(&self.instance.plugin_handle()))
    }

    /// Whether the plugin asked to be deactivated and activated again since the last
    /// call.
    pub fn restart_requested(&self) -> bool {
        self.requests.restart.swap(false, Ordering::AcqRel)
    }

    /// Requests the plugin has raised.
    pub fn requests(&self) -> &HostRequests {
        &self.requests
    }

    /// Activates the plugin at `sample_rate` and returns its audio-thread half.
    pub fn activate(&mut self, sample_rate: f64) -> Result<ClapProcessor, ScanError> {
        let config = PluginAudioConfiguration {
            sample_rate,
            min_frames_count: 1,
            max_frames_count: MAX_BLOCK as u32,
        };
        let stopped = self
            .instance
            .activate(|_, _: &MainThread| (), config)
            .map_err(|e| ScanError::Instantiate {
                id: String::new(),
                message: e.to_string(),
            })?;
        // Whatever it asked for until now, it has.
        self.restart_requested();
        Ok(ClapProcessor {
            processor: Some(stopped.into()),
            input: [vec![0.0; MAX_BLOCK], vec![0.0; MAX_BLOCK]],
            output: [vec![0.0; MAX_BLOCK], vec![0.0; MAX_BLOCK]],
            in_ports: AudioPorts::with_capacity(2, 1),
            out_ports: AudioPorts::with_capacity(2, 1),
            events: EventBuffer::with_capacity(MAX_EVENTS),
            out_events: EventBuffer::with_capacity(MAX_EVENTS),
            steady_time: 0,
            transport: Transport::default(),
        })
    }

    /// Deactivates the plugin, taking back its processor (call on the main thread). A
    /// processor of another plugin format is just dropped.
    pub fn deactivate(&mut self, processor: impl Into<crate::PluginProcessor>) {
        let crate::PluginProcessor::Clap(mut processor) = processor.into() else {
            return;
        };
        if let Some(p) = processor.processor.take() {
            self.instance.deactivate(p.into_stopped());
        }
    }
}

/// The audio-thread half of a [`HostedPlugin`].
pub struct ClapProcessor {
    processor: Option<PluginAudioProcessor<NomusHost>>,
    input: [Vec<f32>; 2],
    output: [Vec<f32>; 2],
    in_ports: AudioPorts,
    out_ports: AudioPorts,
    events: EventBuffer,
    out_events: EventBuffer,
    steady_time: u64,
    transport: Transport,
}

impl std::fmt::Debug for ClapProcessor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClapProcessor").finish_non_exhaustive()
    }
}

impl ClapProcessor {
    /// Tells the plugin where the song is at the start of the next block.
    pub fn set_transport(&mut self, transport: &Transport) {
        self.transport = *transport;
    }

    /// Processes one stereo block in place: `left`/`right` hold the input and receive
    /// the output. `notes` must be sorted by frame. Blocks longer than [`MAX_BLOCK`]
    /// are split. Real-time safe (no allocation) as long as at most 256 notes arrive per
    /// [`MAX_BLOCK`] frames. A plugin that fails leaves the block silent.
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32], notes: &[NoteEvent]) {
        self.process_with(left, right, notes, &[]);
    }

    /// Like [`ClapProcessor::process`], with parameter changes (sorted by frame) sent
    /// before the notes of the same frame.
    pub fn process_with(
        &mut self,
        left: &mut [f32],
        right: &mut [f32],
        notes: &[NoteEvent],
        params: &[ParamChange],
    ) {
        let frames = left.len().min(right.len());
        let mut start = 0;
        let mut next_note = 0;
        let mut next_param = 0;
        while start < frames {
            let n = (frames - start).min(MAX_BLOCK);
            let end = start + n;
            self.events.clear();
            // Merge both lists in frame order (CLAP wants sorted events); parameter
            // changes go first on equal frames.
            loop {
                let param = params.get(next_param).filter(|p| (p.frame as usize) < end);
                let note = notes.get(next_note).filter(|e| (e.frame as usize) < end);
                match (param, note) {
                    (Some(p), n) if n.is_none_or(|e| p.frame <= e.frame) => {
                        let offset = (p.frame as usize).saturating_sub(start) as u32;
                        self.events.push(&ParamValueEvent::new(
                            offset,
                            ClapId::new(p.id),
                            Pckn::match_all(),
                            p.value,
                        ));
                        next_param += 1;
                    }
                    (_, Some(e)) => {
                        let offset = (e.frame as usize).saturating_sub(start) as u32;
                        let pckn = Pckn::new(0u16, 0u16, u16::from(e.key.min(127)), Match::All);
                        if e.velocity > 0.0 {
                            self.events.push(&NoteOnEvent::new(
                                offset,
                                pckn,
                                f64::from(e.velocity),
                            ));
                        } else {
                            self.events.push(&NoteOffEvent::new(offset, pckn, 0.0));
                        }
                        next_note += 1;
                    }
                    _ => break,
                }
            }
            let ok = self.run(&mut left[start..end], &mut right[start..end]);
            if !ok {
                left[start..end].fill(0.0);
                right[start..end].fill(0.0);
            }
            start = end;
        }
    }

    fn run(&mut self, left: &mut [f32], right: &mut [f32]) -> bool {
        let n = left.len();
        let Some(processor) = self.processor.as_mut() else {
            return false;
        };
        if !processor.is_started() && processor.start_processing().is_err() {
            return false;
        }
        let Ok(started) = processor.as_started_mut() else {
            return false;
        };
        self.input[0][..n].copy_from_slice(left);
        self.input[1][..n].copy_from_slice(right);
        let [in_l, in_r] = &mut self.input;
        let [out_l, out_r] = &mut self.output;
        let inputs = self.in_ports.with_input_buffers([AudioPortBuffer {
            latency: 0,
            channels: AudioPortBufferType::f32_input_only(
                [&mut in_l[..n], &mut in_r[..n]]
                    .into_iter()
                    .map(InputChannel::variable),
            ),
        }]);
        let mut outputs = self.out_ports.with_output_buffers([AudioPortBuffer {
            latency: 0,
            channels: AudioPortBufferType::f32_output_only(
                [&mut out_l[..n], &mut out_r[..n]].into_iter(),
            ),
        }]);
        self.out_events.clear();
        let input_events = InputEvents::from_buffer(&self.events);
        let mut output_events = OutputEvents::from_buffer(&mut self.out_events);
        let result = started.process(
            &inputs,
            &mut outputs,
            &input_events,
            &mut output_events,
            Some(self.steady_time),
            Some(&self.transport.clap()),
        );
        self.steady_time += n as u64;
        if result.is_err() {
            return false;
        }
        left.copy_from_slice(&out_l[..n]);
        right.copy_from_slice(&out_r[..n]);
        true
    }
}
