//! VST3 plugin instances on the main thread: creation, controller wiring, state and
//! parameters.

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use ::vst3::Steinberg::Vst::{
    BusDirections_, IAudioProcessor, IAudioProcessorTrait, IComponent, IComponentHandler,
    IComponentTrait, IConnectionPoint, IConnectionPointTrait, IEditController,
    IEditControllerTrait, IHostApplication, MediaTypes_, ParameterInfo,
    ParameterInfo_::ParameterFlags_, ProcessModes_, ProcessSetup, SpeakerArr, SpeakerArrangement,
    SymbolicSampleSizes_,
};
use ::vst3::Steinberg::{
    FUnknown, IBStream, IPluginBaseTrait, IPluginFactoryTrait, TUID, kResultOk,
};
use ::vst3::{ComPtr, ComWrapper, Interface};

use super::com::{ComponentHandler, EDIT_RING, HostApplication, MemoryStream};
use super::editor::Editor;
use super::processor::Vst3Processor;
use super::{Module, wide_text};
use crate::{MAX_BLOCK, ParamInfo, ScanError};

/// Header of a saved VST3 state: magic and format version.
const STATE_MAGIC: &[u8; 5] = b"NV3S\x01";

/// A VST3 plugin instance, owned by the main thread.
pub struct Vst3Plugin {
    pub(crate) editor: Option<Editor>,
    pub(crate) controller: Option<ComPtr<IEditController>>,
    // Released before the component it belongs to.
    processor: ComPtr<IAudioProcessor>,
    component: ComPtr<IComponent>,
    /// The controller is a separate object (not the component itself).
    separate: bool,
    connection: Option<(ComPtr<IConnectionPoint>, ComPtr<IConnectionPoint>)>,
    handler: ComWrapper<ComponentHandler>,
    _host: ComWrapper<HostApplication>,
    active: bool,
    feedback: Option<rtrb::Consumer<(u32, f64)>>,
    has_editor: Option<bool>,
    // Keeps the module loaded for as long as the instance exists. Last field.
    _module: Module,
}

impl std::fmt::Debug for Vst3Plugin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Vst3Plugin").finish_non_exhaustive()
    }
}

/// Creates an instance of class `cid` implementing `I` from `module`'s factory.
fn create<I: Interface>(module: &Module, cid: &TUID) -> Option<ComPtr<I>> {
    let iid: TUID = I::IID.map(|b| b as std::ffi::c_char);
    let mut obj: *mut c_void = std::ptr::null_mut();
    // SAFETY: createInstance fills `obj` with an owned reference on success.
    unsafe {
        let r = module
            .factory()
            .createInstance(cid.as_ptr(), iid.as_ptr(), &raw mut obj);
        if r != kResultOk {
            return None;
        }
        ComPtr::from_raw(obj.cast::<I>())
    }
}

impl Vst3Plugin {
    /// Creates and initializes the plugin `id` (a `vst3:` id) from `module`.
    pub fn new(module: Module, id: &str) -> Result<Self, ScanError> {
        let err = |message: &str| ScanError::Instantiate {
            id: id.to_owned(),
            message: message.to_owned(),
        };
        let cid = module
            .find_class(id)
            .ok_or_else(|| err("the module has no such plugin"))?;
        let host = ComWrapper::new(HostApplication);
        let context = host
            .to_com_ptr::<IHostApplication>()
            .ok_or_else(|| err("host context"))?
            .upcast::<FUnknown>();
        let component =
            create::<IComponent>(&module, &cid).ok_or_else(|| err("cannot create component"))?;
        // SAFETY: documented VST3 initialization sequence on the main thread.
        if unsafe { component.initialize(context.as_ptr()) } != kResultOk {
            return Err(err("component failed to initialize"));
        }
        let processor = component.cast::<IAudioProcessor>().ok_or_else(|| {
            // SAFETY: undo the initialization above.
            unsafe { component.terminate() };
            err("not an audio processor")
        })?;
        let (controller, separate) = if let Some(c) = component.cast::<IEditController>() {
            (Some(c), false)
        } else {
            let mut ccid: TUID = [0; 16];
            // SAFETY: documented out-parameter.
            let controller = (unsafe { component.getControllerClassId(&raw mut ccid) }
                == kResultOk)
                .then(|| create::<IEditController>(&module, &ccid))
                .flatten()
                // SAFETY: as above.
                .filter(|c| unsafe { c.initialize(context.as_ptr()) } == kResultOk);
            (controller, true)
        };
        let handler = ComWrapper::new(ComponentHandler {
            edits: Mutex::new(None),
            restart: AtomicBool::new(false),
        });
        if let Some(c) = &controller
            && let Some(h) = handler.to_com_ptr::<IComponentHandler>()
        {
            // SAFETY: the handler outlives the controller (both owned by this struct, and
            // the handler is unset in `drop`).
            unsafe { c.setComponentHandler(h.as_ptr()) };
        }
        let connection = if separate {
            controller.as_ref().and_then(|c| {
                let a = component.cast::<IConnectionPoint>()?;
                let b = c.cast::<IConnectionPoint>()?;
                // SAFETY: both objects live until `drop` disconnects them.
                unsafe {
                    a.connect(b.as_ptr());
                    b.connect(a.as_ptr());
                }
                Some((a, b))
            })
        } else {
            None
        };
        let plugin = Self {
            editor: None,
            controller,
            component,
            processor,
            separate,
            connection,
            handler,
            _host: host,
            active: false,
            feedback: None,
            has_editor: None,
            _module: module,
        };
        // Let the controller know the component's initial state.
        if let Ok(Some(state)) = plugin.component_state() {
            plugin.set_controller_component_state(&state);
        }
        Ok(plugin)
    }

    fn component_state(&self) -> Result<Option<Vec<u8>>, ScanError> {
        let stream = MemoryStream::new(Vec::new());
        let ptr = stream
            .to_com_ptr::<IBStream>()
            .ok_or_else(|| ScanError::State("stream".into()))?;
        // SAFETY: the stream lives for the call.
        let r = unsafe { self.component.getState(ptr.as_ptr()) };
        if r != kResultOk {
            return Ok(None);
        }
        Ok(Some(stream.bytes()))
    }

    fn set_controller_component_state(&self, state: &[u8]) {
        let Some(c) = &self.controller else {
            return;
        };
        let stream = MemoryStream::new(state.to_vec());
        if let Some(ptr) = stream.to_com_ptr::<IBStream>() {
            // SAFETY: the stream lives for the call.
            unsafe { c.setComponentState(ptr.as_ptr()) };
        }
    }

    /// Saves the plugin's state (component and controller). `Ok(None)` if the plugin
    /// has no state to save.
    pub fn save_state(&mut self) -> Result<Option<Vec<u8>>, ScanError> {
        let Some(component) = self.component_state()? else {
            return Ok(None);
        };
        let mut controller = Vec::new();
        if self.separate
            && let Some(c) = &self.controller
        {
            let stream = MemoryStream::new(Vec::new());
            if let Some(ptr) = stream.to_com_ptr::<IBStream>() {
                // SAFETY: the stream lives for the call.
                if unsafe { c.getState(ptr.as_ptr()) } == kResultOk {
                    controller = stream.bytes();
                }
            }
        }
        let mut out =
            Vec::with_capacity(STATE_MAGIC.len() + 8 + component.len() + controller.len());
        out.extend_from_slice(STATE_MAGIC);
        for part in [&component, &controller] {
            out.extend_from_slice(&(part.len() as u32).to_le_bytes());
            out.extend_from_slice(part);
        }
        Ok(Some(out))
    }

    /// Restores a state from [`Vst3Plugin::save_state`]. Returns `false` if the plugin
    /// rejected it.
    pub fn load_state(&mut self, data: &[u8]) -> Result<bool, ScanError> {
        let bad = || ScanError::State("not a Nomus VST3 state".into());
        let rest = data.strip_prefix(STATE_MAGIC.as_slice()).ok_or_else(bad)?;
        let take = |b: &[u8]| -> Option<(Vec<u8>, usize)> {
            let len = u32::from_le_bytes(b.get(..4)?.try_into().ok()?) as usize;
            Some((b.get(4..4 + len)?.to_vec(), 4 + len))
        };
        let (component, used) = take(rest).ok_or_else(bad)?;
        let (controller, _) = take(&rest[used..]).ok_or_else(bad)?;
        let stream = MemoryStream::new(component.clone());
        let ptr = stream.to_com_ptr::<IBStream>().ok_or_else(bad)?;
        // SAFETY: the stream lives for the call.
        if unsafe { self.component.setState(ptr.as_ptr()) } != kResultOk {
            return Ok(false);
        }
        self.set_controller_component_state(&component);
        if self.separate
            && !controller.is_empty()
            && let Some(c) = &self.controller
        {
            let stream = MemoryStream::new(controller);
            if let Some(ptr) = stream.to_com_ptr::<IBStream>() {
                // SAFETY: the stream lives for the call.
                unsafe { c.setState(ptr.as_ptr()) };
            }
        }
        Ok(true)
    }

    /// The plugin's automatable, visible, writable parameters. VST3 parameters are
    /// normalized, so every range is `0.0..=1.0`.
    pub fn params(&mut self) -> Vec<ParamInfo> {
        let Some(c) = &self.controller else {
            return Vec::new();
        };
        // SAFETY: documented queries with plain out-parameters.
        let count = unsafe { c.getParameterCount() }.max(0);
        let mut out = Vec::new();
        for i in 0..count {
            // SAFETY: as above.
            let Some(info) = (unsafe {
                let mut info: ParameterInfo = std::mem::zeroed();
                (c.getParameterInfo(i, &raw mut info) == kResultOk).then_some(info)
            }) else {
                continue;
            };
            let flags = info.flags as u32;
            let hidden = (ParameterFlags_::kIsReadOnly
                | ParameterFlags_::kIsHidden
                | ParameterFlags_::kIsProgramChange) as u32;
            if flags & ParameterFlags_::kCanAutomate as u32 == 0 || flags & hidden != 0 {
                continue;
            }
            let name = wide_text(&info.title);
            out.push(ParamInfo {
                id: info.id,
                name: if name.is_empty() {
                    wide_text(&info.shortTitle)
                } else {
                    name
                },
                min: 0.0,
                max: 1.0,
                default: info.defaultNormalizedValue.clamp(0.0, 1.0),
            });
        }
        out
    }

    /// How many frames late the plugin's output is. Ask once it is active.
    pub fn latency(&self) -> u32 {
        // SAFETY: documented query.
        unsafe { self.processor.getLatencySamples() }
    }

    /// Whether the plugin asked to be deactivated and activated again since the last call
    /// (its latency, buses or layout changed).
    pub fn restart_requested(&self) -> bool {
        self.handler.restart.swap(false, Ordering::AcqRel)
    }

    /// Bus channel counts after asking for stereo main buses.
    fn configure_buses(&self) -> (Vec<usize>, Vec<usize>) {
        let count = |dir| {
            // SAFETY: documented query.
            unsafe {
                self.component
                    .getBusCount(MediaTypes_::kAudio as i32, dir as i32)
            }
            .max(0)
        };
        let ins = count(BusDirections_::kInput);
        let outs = count(BusDirections_::kOutput);
        let current = |dir, n: i32| -> Vec<SpeakerArrangement> {
            (0..n)
                .map(|i| {
                    let mut arr: SpeakerArrangement = 0;
                    // SAFETY: documented out-parameter.
                    unsafe {
                        self.processor
                            .getBusArrangement(dir as i32, i, &raw mut arr)
                    };
                    arr
                })
                .collect()
        };
        let mut in_arr = current(BusDirections_::kInput, ins);
        let mut out_arr = current(BusDirections_::kOutput, outs);
        if let Some(a) = in_arr.first_mut() {
            *a = SpeakerArr::kStereo;
        }
        if let Some(a) = out_arr.first_mut() {
            *a = SpeakerArr::kStereo;
        }
        // SAFETY: arrays of the sizes passed. A refusal keeps the plugin's own layout.
        unsafe {
            self.processor
                .setBusArrangements(in_arr.as_mut_ptr(), ins, out_arr.as_mut_ptr(), outs);
        }
        let channels = |dir, n| -> Vec<usize> {
            current(dir, n)
                .into_iter()
                .map(|a| a.count_ones() as usize)
                .collect()
        };
        for (dir, n) in [
            (BusDirections_::kInput, ins),
            (BusDirections_::kOutput, outs),
        ] {
            for i in 0..n {
                // SAFETY: documented call; only main buses are switched on.
                unsafe {
                    self.component.activateBus(
                        MediaTypes_::kAudio as i32,
                        dir as i32,
                        i,
                        u8::from(i == 0),
                    );
                }
            }
        }
        // SAFETY: as above.
        let events = unsafe {
            self.component
                .getBusCount(MediaTypes_::kEvent as i32, BusDirections_::kInput as i32)
        };
        for i in 0..events.max(0) {
            // SAFETY: as above.
            unsafe {
                self.component.activateBus(
                    MediaTypes_::kEvent as i32,
                    BusDirections_::kInput as i32,
                    i,
                    u8::from(i == 0),
                );
            }
        }
        (
            channels(BusDirections_::kInput, ins),
            channels(BusDirections_::kOutput, outs),
        )
    }

    /// Activates the plugin at `sample_rate` and returns its audio-thread half.
    pub fn activate(&mut self, sample_rate: f64) -> Result<Vst3Processor, ScanError> {
        let err = |message: &str| ScanError::Instantiate {
            id: String::new(),
            message: message.to_owned(),
        };
        if self.active {
            return Err(err("already active"));
        }
        let (ins, outs) = self.configure_buses();
        let mut setup = ProcessSetup {
            processMode: ProcessModes_::kRealtime as i32,
            symbolicSampleSize: SymbolicSampleSizes_::kSample32 as i32,
            maxSamplesPerBlock: MAX_BLOCK as i32,
            sampleRate: sample_rate,
        };
        // SAFETY: documented activation sequence on the main thread.
        unsafe {
            if self.processor.setupProcessing(&raw mut setup) != kResultOk {
                return Err(err("the plugin refused the audio settings"));
            }
            if self.component.setActive(1) != kResultOk {
                return Err(err("the plugin failed to activate"));
            }
        }
        self.active = true;
        // Whatever it asked for until now, it has.
        self.restart_requested();
        let (edit_tx, edit_rx) = rtrb::RingBuffer::new(EDIT_RING);
        let (feedback_tx, feedback_rx) = rtrb::RingBuffer::new(EDIT_RING);
        *self
            .handler
            .edits
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(edit_tx);
        self.feedback = Some(feedback_rx);
        Ok(Vst3Processor::new(
            self.processor.clone(),
            &ins,
            &outs,
            sample_rate,
            edit_rx,
            feedback_tx,
        ))
    }

    /// Deactivates the plugin, taking back its processor (call on the main thread
    /// once the audio thread is done with it).
    pub fn deactivate(&mut self, processor: Vst3Processor) {
        if processor.processing {
            // SAFETY: no process call can run any more.
            unsafe { processor.processor.setProcessing(0) };
        }
        drop(processor);
        if self.active {
            // SAFETY: documented deactivation on the main thread.
            unsafe { self.component.setActive(0) };
            self.active = false;
        }
        *self
            .handler
            .edits
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
        self.feedback = None;
    }

    /// Main-thread housekeeping: shows automated values in the editor, runs the
    /// editor's timers, and notices an editor window the user closed. Returns when it
    /// next wants to run (only while the editor is open).
    pub fn tick(&mut self) -> Option<Duration> {
        if let (Some(rx), Some(c)) = (self.feedback.as_mut(), &self.controller) {
            while let Ok((id, value)) = rx.pop() {
                // SAFETY: documented main-thread call.
                unsafe { c.setParamNormalized(id, value) };
            }
        }
        self.tick_editor()
    }

    pub(crate) fn has_editor_cached(&mut self) -> Option<bool> {
        self.has_editor
    }

    pub(crate) fn set_has_editor(&mut self, value: bool) {
        self.has_editor = Some(value);
    }
}

impl Drop for Vst3Plugin {
    fn drop(&mut self) {
        self.close_editor();
        // SAFETY: documented teardown order: deactivate, disconnect, unset the handler,
        // terminate controller then component. Objects are released afterwards.
        unsafe {
            if self.active {
                self.component.setActive(0);
            }
            if let Some((a, b)) = self.connection.take() {
                a.disconnect(b.as_ptr());
                b.disconnect(a.as_ptr());
            }
            if let Some(c) = &self.controller {
                c.setComponentHandler(std::ptr::null_mut());
                if self.separate {
                    c.terminate();
                }
            }
            self.controller = None;
            self.component.terminate();
        }
    }
}
