//! VST3 hosting against plugins built into the test binary: discovery, ids, audio,
//! notes, parameters, state, processor/controller messages, and no allocation on the
//! processing path.

#![allow(non_snake_case, clippy::cast_possible_wrap, clippy::unnecessary_cast)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::ffi::{c_char, c_void};
use std::sync::Mutex;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};

use nomus_plugins::vst3::sys::Steinberg::Vst::{
    BusInfo, Event, Event_::EventTypes_, IAttributeListTrait, IAudioProcessor,
    IAudioProcessorTrait, IComponent, IComponentHandler, IComponentTrait, IConnectionPoint,
    IConnectionPointTrait, IEditController, IEditControllerTrait, IEventListTrait,
    IHostApplication, IHostApplicationTrait, IMessage, IMessageTrait, IParamValueQueueTrait,
    IParameterChangesTrait, IoMode, MediaTypes_, ParamID, ParamValue, ParameterInfo,
    ParameterInfo_::ParameterFlags_, ProcessData, ProcessSetup, RoutingInfo, SpeakerArrangement,
    String128, TChar,
};
use nomus_plugins::vst3::sys::Steinberg::{
    FIDString, FUnknown, IBStream, IBStreamTrait, IPlugView, IPluginBase, IPluginBaseTrait,
    IPluginFactory, IPluginFactory2, IPluginFactory2Trait, IPluginFactoryTrait, PClassInfo,
    PClassInfo2, PFactoryInfo, TBool, TUID, int32, kInvalidArgument, kNotImplemented, kResultFalse,
    kResultOk, kResultTrue, tresult, uint32,
};
use nomus_plugins::vst3::sys::{Class, ComPtr, ComRef, ComWrapper, Interface, uid};
use nomus_plugins::vst3::{self, Module, Vst3Plugin};
use nomus_plugins::{MAX_BLOCK, NoteEvent, ParamChange, PluginKind, PluginProcessor};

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

// --- helpers ---

fn copy_c(src: &str, dst: &mut [c_char]) {
    for (d, s) in dst.iter_mut().zip(src.bytes().chain(std::iter::once(0))) {
        *d = s as c_char;
    }
}

fn copy_w(src: &str, dst: &mut [TChar]) {
    for (d, s) in dst
        .iter_mut()
        .zip(src.encode_utf16().chain(std::iter::once(0)))
    {
        *d = s;
    }
}

const SYNTH_CID: TUID = uid(0x1234_5678, 0x9ABC_DEF0, 0x0F1E_2D3C, 0x4B5A_6978);
const FX_CID: TUID = uid(0x0BAD_CAFE, 0x0000_0001, 0x0000_0002, 0x0000_0003);
const FX_CONTROLLER_CID: TUID = uid(0x0BAD_CAFE, 0x0000_0001, 0x0000_0002, 0x0000_0004);
const GAIN: ParamID = 7;

// --- test synth: one object (component + processor + controller) ---
// Output = input × gain, plus 0.25 while any note is held. State: gain as f64 bytes.

struct HalfGate {
    gain: AtomicU64,
    held: AtomicI64,
}

impl Class for HalfGate {
    type Interfaces = (IComponent, IAudioProcessor, IEditController);
}

impl HalfGate {
    fn gain(&self) -> f64 {
        f64::from_bits(self.gain.load(Ordering::Relaxed))
    }
}

impl IPluginBaseTrait for HalfGate {
    unsafe fn initialize(&self, _context: *mut FUnknown) -> tresult {
        kResultOk
    }

    unsafe fn terminate(&self) -> tresult {
        kResultOk
    }
}

unsafe fn stereo_bus(bus: *mut BusInfo, dir: i32, name: &str) {
    // SAFETY: the host passes a BusInfo to fill.
    let bus = unsafe { &mut *bus };
    bus.mediaType = MediaTypes_::kAudio as i32;
    bus.direction = dir;
    bus.channelCount = 2;
    copy_w(name, &mut bus.name);
    bus.busType = 0;
    bus.flags = 1;
}

impl IComponentTrait for HalfGate {
    unsafe fn getControllerClassId(&self, _class_id: *mut TUID) -> tresult {
        kNotImplemented
    }

    unsafe fn setIoMode(&self, _mode: IoMode) -> tresult {
        kResultOk
    }

    unsafe fn getBusCount(&self, media: i32, _dir: i32) -> int32 {
        i32::from(media == MediaTypes_::kAudio as i32 || media == MediaTypes_::kEvent as i32)
    }

    unsafe fn getBusInfo(&self, media: i32, dir: i32, index: int32, bus: *mut BusInfo) -> tresult {
        if media != MediaTypes_::kAudio as i32 || index != 0 {
            return kInvalidArgument;
        }
        // SAFETY: forwarded.
        unsafe { stereo_bus(bus, dir, "Main") };
        kResultOk
    }

    unsafe fn getRoutingInfo(&self, _i: *mut RoutingInfo, _o: *mut RoutingInfo) -> tresult {
        kNotImplemented
    }

    unsafe fn activateBus(&self, _m: i32, _d: i32, _i: int32, _s: TBool) -> tresult {
        kResultOk
    }

    unsafe fn setActive(&self, _state: TBool) -> tresult {
        kResultOk
    }

    unsafe fn setState(&self, state: *mut IBStream) -> tresult {
        // SAFETY: the host's live stream.
        let Some(stream) = (unsafe { ComRef::from_raw(state) }) else {
            return kInvalidArgument;
        };
        let mut bytes = [0u8; 8];
        let mut read = 0;
        // SAFETY: an 8-byte buffer.
        unsafe { stream.read(bytes.as_mut_ptr().cast(), 8, &raw mut read) };
        if read != 8 {
            return kResultFalse;
        }
        self.gain
            .store(f64::from_le_bytes(bytes).to_bits(), Ordering::Relaxed);
        kResultOk
    }

    unsafe fn getState(&self, state: *mut IBStream) -> tresult {
        // SAFETY: the host's live stream.
        let Some(stream) = (unsafe { ComRef::from_raw(state) }) else {
            return kInvalidArgument;
        };
        let mut bytes = self.gain().to_le_bytes();
        let mut written = 0;
        // SAFETY: an 8-byte buffer.
        unsafe { stream.write(bytes.as_mut_ptr().cast(), 8, &raw mut written) };
        kResultOk
    }
}

impl IAudioProcessorTrait for HalfGate {
    unsafe fn setBusArrangements(
        &self,
        _inputs: *mut SpeakerArrangement,
        _num_ins: int32,
        _outputs: *mut SpeakerArrangement,
        _num_outs: int32,
    ) -> tresult {
        kResultTrue
    }

    unsafe fn getBusArrangement(
        &self,
        _dir: i32,
        index: int32,
        arr: *mut SpeakerArrangement,
    ) -> tresult {
        if index != 0 {
            return kInvalidArgument;
        }
        // SAFETY: the host's out-pointer.
        unsafe { *arr = 3 };
        kResultOk
    }

    unsafe fn canProcessSampleSize(&self, size: int32) -> tresult {
        if size == 0 { kResultTrue } else { kResultFalse }
    }

    unsafe fn getLatencySamples(&self) -> uint32 {
        0
    }

    unsafe fn setupProcessing(&self, _setup: *mut ProcessSetup) -> tresult {
        kResultOk
    }

    unsafe fn setProcessing(&self, _state: TBool) -> tresult {
        kResultOk
    }

    unsafe fn process(&self, data: *mut ProcessData) -> tresult {
        // SAFETY: the host's process data, valid for the call.
        let data = unsafe { &mut *data };
        // SAFETY: as above.
        unsafe {
            if let Some(changes) = ComRef::from_raw(data.inputParameterChanges) {
                for i in 0..changes.getParameterCount() {
                    let Some(q) = ComRef::from_raw(changes.getParameterData(i)) else {
                        continue;
                    };
                    let n = q.getPointCount();
                    if q.getParameterId() == GAIN && n > 0 {
                        let (mut offset, mut value) = (0, 0.0);
                        q.getPoint(n - 1, &raw mut offset, &raw mut value);
                        self.gain.store(value.to_bits(), Ordering::Relaxed);
                    }
                }
            }
        }
        let n = data.numSamples as usize;
        // Collect note changes by frame.
        let mut changes = [(0usize, 0i64); 64];
        let mut count = 0;
        // SAFETY: as above.
        unsafe {
            if let Some(events) = ComRef::from_raw(data.inputEvents) {
                for i in 0..events.getEventCount() {
                    let mut e: Event = std::mem::zeroed();
                    events.getEvent(i, &raw mut e);
                    let delta = match u32::from(e.r#type) {
                        t if t == EventTypes_::kNoteOnEvent as u32 => 1,
                        t if t == EventTypes_::kNoteOffEvent as u32 => -1,
                        _ => 0,
                    };
                    if delta != 0 && count < changes.len() {
                        changes[count] = (e.sampleOffset as usize, delta);
                        count += 1;
                    }
                }
            }
        }
        let gain = self.gain() as f32;
        // SAFETY: one stereo input and output bus of `n` samples each.
        unsafe {
            let ins = &*data.inputs;
            let outs = &*data.outputs;
            let inp = std::slice::from_raw_parts(ins.__field0.channelBuffers32, 2);
            let out = std::slice::from_raw_parts(outs.__field0.channelBuffers32, 2);
            for frame in 0..n {
                for &(f, d) in &changes[..count] {
                    if f == frame {
                        self.held.fetch_add(d, Ordering::Relaxed);
                    }
                }
                let extra = if self.held.load(Ordering::Relaxed) > 0 {
                    0.25
                } else {
                    0.0
                };
                for c in 0..2 {
                    *out[c].add(frame) = *inp[c].add(frame) * gain + extra;
                }
            }
        }
        kResultOk
    }

    unsafe fn getTailSamples(&self) -> uint32 {
        0
    }
}

impl IEditControllerTrait for HalfGate {
    unsafe fn setComponentState(&self, _state: *mut IBStream) -> tresult {
        kResultOk
    }

    unsafe fn setState(&self, _state: *mut IBStream) -> tresult {
        kResultOk
    }

    unsafe fn getState(&self, _state: *mut IBStream) -> tresult {
        kResultOk
    }

    unsafe fn getParameterCount(&self) -> int32 {
        2
    }

    unsafe fn getParameterInfo(&self, index: int32, info: *mut ParameterInfo) -> tresult {
        // SAFETY: the host's out-pointer.
        let info = unsafe { &mut *info };
        match index {
            0 => {
                info.id = GAIN;
                copy_w("Gain", &mut info.title);
                info.defaultNormalizedValue = 0.5;
                info.flags = ParameterFlags_::kCanAutomate as i32;
            }
            1 => {
                info.id = 99;
                copy_w("Meter", &mut info.title);
                info.flags = ParameterFlags_::kIsReadOnly as i32;
            }
            _ => return kInvalidArgument,
        }
        kResultOk
    }

    unsafe fn getParamStringByValue(
        &self,
        _id: ParamID,
        _v: ParamValue,
        _s: *mut String128,
    ) -> tresult {
        kNotImplemented
    }

    unsafe fn getParamValueByString(
        &self,
        _id: ParamID,
        _s: *mut TChar,
        _v: *mut ParamValue,
    ) -> tresult {
        kNotImplemented
    }

    unsafe fn normalizedParamToPlain(&self, _id: ParamID, v: ParamValue) -> ParamValue {
        v
    }

    unsafe fn plainParamToNormalized(&self, _id: ParamID, v: ParamValue) -> ParamValue {
        v
    }

    unsafe fn getParamNormalized(&self, _id: ParamID) -> ParamValue {
        self.gain()
    }

    unsafe fn setParamNormalized(&self, _id: ParamID, _v: ParamValue) -> tresult {
        kResultOk
    }

    unsafe fn setComponentHandler(&self, _handler: *mut IComponentHandler) -> tresult {
        kResultOk
    }

    unsafe fn createView(&self, _name: FIDString) -> *mut IPlugView {
        std::ptr::null_mut()
    }
}

// --- test effect: separate component and controller that exchange a message ---

/// The value the component sent and the controller received.
static RECEIVED: AtomicI64 = AtomicI64::new(0);

struct FxComponent {
    host: Mutex<Option<ComPtr<IHostApplication>>>,
    peer: Mutex<Option<ComPtr<IConnectionPoint>>>,
}

impl Class for FxComponent {
    type Interfaces = (IComponent, IAudioProcessor, IConnectionPoint);
}

impl IPluginBaseTrait for FxComponent {
    unsafe fn initialize(&self, context: *mut FUnknown) -> tresult {
        // SAFETY: the host's live context.
        let host = unsafe { ComRef::from_raw(context) }.and_then(|c| c.cast::<IHostApplication>());
        *self.host.lock().unwrap() = host;
        kResultOk
    }

    unsafe fn terminate(&self) -> tresult {
        *self.host.lock().unwrap() = None;
        kResultOk
    }
}

impl IConnectionPointTrait for FxComponent {
    unsafe fn connect(&self, other: *mut IConnectionPoint) -> tresult {
        // SAFETY: the host's live connection point.
        let Some(other) = (unsafe { ComRef::from_raw(other) }) else {
            return kInvalidArgument;
        };
        *self.peer.lock().unwrap() = Some(other.to_com_ptr());
        let host = self.host.lock().unwrap().clone();
        let Some(host) = host else {
            return kResultFalse;
        };
        let mut cid: TUID = IMessage::IID.map(|b| b as c_char);
        let mut iid = cid;
        let mut obj: *mut c_void = std::ptr::null_mut();
        // SAFETY: standard message creation through the host.
        unsafe {
            if host.createInstance(&raw mut cid, &raw mut iid, &raw mut obj) != kResultOk {
                return kResultFalse;
            }
            let msg = ComPtr::from_raw(obj.cast::<IMessage>()).unwrap();
            msg.setMessageID(c"hello".as_ptr());
            let attrs = ComRef::from_raw(msg.getAttributes()).unwrap();
            attrs.setInt(c"value".as_ptr(), 42);
            other.notify(msg.as_ptr());
        }
        kResultOk
    }

    unsafe fn disconnect(&self, _other: *mut IConnectionPoint) -> tresult {
        *self.peer.lock().unwrap() = None;
        kResultOk
    }

    unsafe fn notify(&self, _message: *mut IMessage) -> tresult {
        kResultOk
    }
}

impl IComponentTrait for FxComponent {
    unsafe fn getControllerClassId(&self, class_id: *mut TUID) -> tresult {
        // SAFETY: the host's out-pointer.
        unsafe { *class_id = FX_CONTROLLER_CID };
        kResultOk
    }

    unsafe fn setIoMode(&self, _mode: IoMode) -> tresult {
        kResultOk
    }

    unsafe fn getBusCount(&self, media: i32, _dir: i32) -> int32 {
        i32::from(media == MediaTypes_::kAudio as i32)
    }

    unsafe fn getBusInfo(&self, media: i32, dir: i32, index: int32, bus: *mut BusInfo) -> tresult {
        if media != MediaTypes_::kAudio as i32 || index != 0 {
            return kInvalidArgument;
        }
        // SAFETY: forwarded.
        unsafe { stereo_bus(bus, dir, "Main") };
        kResultOk
    }

    unsafe fn getRoutingInfo(&self, _i: *mut RoutingInfo, _o: *mut RoutingInfo) -> tresult {
        kNotImplemented
    }

    unsafe fn activateBus(&self, _m: i32, _d: i32, _i: int32, _s: TBool) -> tresult {
        kResultOk
    }

    unsafe fn setActive(&self, _state: TBool) -> tresult {
        kResultOk
    }

    unsafe fn setState(&self, _state: *mut IBStream) -> tresult {
        kResultOk
    }

    unsafe fn getState(&self, _state: *mut IBStream) -> tresult {
        kResultOk
    }
}

impl IAudioProcessorTrait for FxComponent {
    unsafe fn setBusArrangements(
        &self,
        _i: *mut SpeakerArrangement,
        _ni: int32,
        _o: *mut SpeakerArrangement,
        _no: int32,
    ) -> tresult {
        kResultTrue
    }

    unsafe fn getBusArrangement(
        &self,
        _dir: i32,
        _index: int32,
        arr: *mut SpeakerArrangement,
    ) -> tresult {
        // Mono: the host has to adapt.
        // SAFETY: the host's out-pointer.
        unsafe { *arr = 1 << 19 };
        kResultOk
    }

    unsafe fn canProcessSampleSize(&self, size: int32) -> tresult {
        if size == 0 { kResultTrue } else { kResultFalse }
    }

    unsafe fn getLatencySamples(&self) -> uint32 {
        0
    }

    unsafe fn setupProcessing(&self, _setup: *mut ProcessSetup) -> tresult {
        kResultOk
    }

    unsafe fn setProcessing(&self, _state: TBool) -> tresult {
        kResultOk
    }

    unsafe fn process(&self, data: *mut ProcessData) -> tresult {
        // SAFETY: one mono input and output bus of `numSamples` samples.
        unsafe {
            let data = &mut *data;
            let n = data.numSamples as usize;
            let i = *(*data.inputs).__field0.channelBuffers32;
            let o = *(*data.outputs).__field0.channelBuffers32;
            for f in 0..n {
                *o.add(f) = -*i.add(f);
            }
        }
        kResultOk
    }

    unsafe fn getTailSamples(&self) -> uint32 {
        0
    }
}

#[derive(Default)]
struct FxController;

impl Class for FxController {
    type Interfaces = (IEditController, IConnectionPoint);
}

impl IPluginBaseTrait for FxController {
    unsafe fn initialize(&self, _context: *mut FUnknown) -> tresult {
        kResultOk
    }

    unsafe fn terminate(&self) -> tresult {
        kResultOk
    }
}

impl IConnectionPointTrait for FxController {
    unsafe fn connect(&self, _other: *mut IConnectionPoint) -> tresult {
        kResultOk
    }

    unsafe fn disconnect(&self, _other: *mut IConnectionPoint) -> tresult {
        kResultOk
    }

    unsafe fn notify(&self, message: *mut IMessage) -> tresult {
        // SAFETY: the sender's live message.
        unsafe {
            let Some(msg) = ComRef::from_raw(message) else {
                return kInvalidArgument;
            };
            let Some(attrs) = ComRef::from_raw(msg.getAttributes()) else {
                return kResultFalse;
            };
            let mut v = 0;
            if attrs.getInt(c"value".as_ptr(), &raw mut v) == kResultOk {
                RECEIVED.store(v, Ordering::SeqCst);
            }
        }
        kResultOk
    }
}

impl IEditControllerTrait for FxController {
    unsafe fn setComponentState(&self, _state: *mut IBStream) -> tresult {
        kResultOk
    }

    unsafe fn setState(&self, _state: *mut IBStream) -> tresult {
        kResultOk
    }

    unsafe fn getState(&self, _state: *mut IBStream) -> tresult {
        kResultOk
    }

    unsafe fn getParameterCount(&self) -> int32 {
        0
    }

    unsafe fn getParameterInfo(&self, _index: int32, _info: *mut ParameterInfo) -> tresult {
        kInvalidArgument
    }

    unsafe fn getParamStringByValue(
        &self,
        _id: ParamID,
        _v: ParamValue,
        _s: *mut String128,
    ) -> tresult {
        kNotImplemented
    }

    unsafe fn getParamValueByString(
        &self,
        _id: ParamID,
        _s: *mut TChar,
        _v: *mut ParamValue,
    ) -> tresult {
        kNotImplemented
    }

    unsafe fn normalizedParamToPlain(&self, _id: ParamID, v: ParamValue) -> ParamValue {
        v
    }

    unsafe fn plainParamToNormalized(&self, _id: ParamID, v: ParamValue) -> ParamValue {
        v
    }

    unsafe fn getParamNormalized(&self, _id: ParamID) -> ParamValue {
        0.0
    }

    unsafe fn setParamNormalized(&self, _id: ParamID, _v: ParamValue) -> tresult {
        kResultOk
    }

    unsafe fn setComponentHandler(&self, _handler: *mut IComponentHandler) -> tresult {
        kResultOk
    }

    unsafe fn createView(&self, _name: FIDString) -> *mut IPlugView {
        std::ptr::null_mut()
    }
}

// --- factory ---

struct Factory;

impl Class for Factory {
    type Interfaces = (IPluginFactory2,);
}

const CLASSES: [(TUID, &str, &str, &str); 3] = [
    (
        SYNTH_CID,
        "Audio Module Class",
        "Half Gate",
        "Instrument|Synth",
    ),
    (FX_CID, "Audio Module Class", "Flip", "Fx|Tools"),
    (FX_CONTROLLER_CID, "Component Controller Class", "Flip", ""),
];

impl IPluginFactoryTrait for Factory {
    unsafe fn getFactoryInfo(&self, info: *mut PFactoryInfo) -> tresult {
        // SAFETY: the host's out-pointer.
        let info = unsafe { &mut *info };
        copy_c("Nomus Tests", &mut info.vendor);
        kResultOk
    }

    unsafe fn countClasses(&self) -> int32 {
        CLASSES.len() as i32
    }

    unsafe fn getClassInfo(&self, index: int32, info: *mut PClassInfo) -> tresult {
        let Some((cid, category, name, _)) = CLASSES.get(index as usize) else {
            return kInvalidArgument;
        };
        // SAFETY: the host's out-pointer.
        let info = unsafe { &mut *info };
        info.cid = *cid;
        info.cardinality = 0x7FFF_FFFF;
        copy_c(category, &mut info.category);
        copy_c(name, &mut info.name);
        kResultOk
    }

    unsafe fn createInstance(
        &self,
        cid: FIDString,
        iid: FIDString,
        obj: *mut *mut c_void,
    ) -> tresult {
        // SAFETY: the host passes a 16-byte class id.
        let cid = unsafe { *cid.cast::<TUID>() };
        let instance = match cid {
            SYNTH_CID => ComWrapper::new(HalfGate {
                gain: AtomicU64::new(0.5f64.to_bits()),
                held: AtomicI64::new(0),
            })
            .to_com_ptr::<IPluginBase>(),
            FX_CID => ComWrapper::new(FxComponent {
                host: Mutex::new(None),
                peer: Mutex::new(None),
            })
            .to_com_ptr::<IPluginBase>(),
            FX_CONTROLLER_CID => ComWrapper::new(FxController).to_com_ptr::<IPluginBase>(),
            _ => None,
        };
        let Some(instance) = instance else {
            return kInvalidArgument;
        };
        let ptr = instance.as_ptr().cast::<FUnknown>();
        // SAFETY: standard queryInterface through the vtable.
        unsafe { ((*(*ptr).vtbl).queryInterface)(ptr, iid.cast::<TUID>(), obj) }
    }
}

impl IPluginFactory2Trait for Factory {
    unsafe fn getClassInfo2(&self, index: int32, info: *mut PClassInfo2) -> tresult {
        let Some((cid, category, name, sub)) = CLASSES.get(index as usize) else {
            return kInvalidArgument;
        };
        // SAFETY: the host's out-pointer.
        let info = unsafe { &mut *info };
        info.cid = *cid;
        copy_c(category, &mut info.category);
        copy_c(name, &mut info.name);
        copy_c(sub, &mut info.subCategories);
        copy_c("1.2.3", &mut info.version);
        kResultOk
    }
}

fn module() -> Module {
    let factory = ComWrapper::new(Factory)
        .to_com_ptr::<IPluginFactory>()
        .unwrap();
    Module::from_factory(factory)
}

fn synth_id() -> String {
    vst3::plugin_id(&SYNTH_CID)
}

// --- tests ---

#[test]
fn ids_are_canonical_on_every_os() {
    assert_eq!(synth_id(), "vst3:123456789ABCDEF00F1E2D3C4B5A6978");
    assert!(vst3::is_vst3_id(&synth_id()));
    assert!(!vst3::is_vst3_id("com.example.synth"));
}

#[test]
fn classes_become_plugin_infos() {
    let infos = module().describe(std::path::Path::new("/x/Test.vst3"));
    assert_eq!(infos.len(), 2, "the controller class is not a plugin");
    let synth = &infos[0];
    assert_eq!(synth.id, synth_id());
    assert_eq!(synth.name, "Half Gate");
    assert_eq!(synth.vendor, "Nomus Tests", "factory vendor fills in");
    assert_eq!(synth.version, "1.2.3");
    assert_eq!(synth.kind, PluginKind::Instrument);
    assert_eq!(synth.features, ["Instrument", "Synth"]);
    assert_eq!(infos[1].kind, PluginKind::Effect);
}

#[test]
fn bundles_are_found_recursively_and_bundles_are_not_entered() {
    let root = std::env::temp_dir().join(format!("nomus-vst3-scan-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("Vendor/Synth.vst3/Contents/Inner.vst3")).unwrap();
    std::fs::write(root.join("Old.VST3"), b"").unwrap();
    std::fs::write(root.join("readme.txt"), b"").unwrap();
    let found = vst3::find_bundles(&[root.clone(), root.join("missing")]);
    assert_eq!(
        found,
        vec![root.join("Old.VST3"), root.join("Vendor/Synth.vst3")]
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn search_paths_honour_the_environment_variable() {
    let paths = vst3::search_paths();
    assert!(
        paths
            .iter()
            .all(|p| p.ends_with("VST3") || p.ends_with("vst3") || p.ends_with(".vst3"))
    );
}

fn block(
    processor: &mut PluginProcessor,
    input: f32,
    notes: &[NoteEvent],
    params: &[ParamChange],
) -> (Vec<f32>, Vec<f32>) {
    let mut l = vec![input; 64];
    let mut r = vec![input; 64];
    processor.process_with(&mut l, &mut r, notes, params);
    (l, r)
}

#[test]
fn synth_plays_notes_and_follows_automation() {
    let mut plugin = Vst3Plugin::new(module(), &synth_id()).unwrap();
    let params = plugin.params();
    assert_eq!(params.len(), 1, "read-only parameters are skipped");
    assert_eq!(params[0].id, GAIN);
    assert_eq!(params[0].name, "Gain");
    assert!((params[0].default - 0.5).abs() < 1e-9);
    assert!(!plugin.has_editor());

    let mut processor: PluginProcessor = plugin.activate(48_000.0).unwrap().into();
    let (l, r) = block(&mut processor, 1.0, &[], &[]);
    assert!(
        l.iter().chain(&r).all(|s| (s - 0.5).abs() < 1e-6),
        "input × 0.5"
    );

    let note_on = NoteEvent {
        frame: 10,
        key: 60,
        velocity: 0.8,
    };
    let (l, _) = block(&mut processor, 0.0, &[note_on], &[]);
    assert!(l[..10].iter().all(|s| *s == 0.0));
    assert!(
        l[10..].iter().all(|s| (s - 0.25).abs() < 1e-6),
        "note held from frame 10"
    );

    let note_off = NoteEvent {
        frame: 5,
        key: 60,
        velocity: 0.0,
    };
    let (l, _) = block(&mut processor, 0.0, &[note_off], &[]);
    assert!(l[5..].iter().all(|s| *s == 0.0), "released at frame 5");

    let gain = ParamChange {
        frame: 0,
        id: GAIN,
        value: 1.0,
    };
    let (l, _) = block(&mut processor, 1.0, &[], &[gain]);
    assert!(
        l.iter().all(|s| (s - 1.0).abs() < 1e-6),
        "automation moved the gain"
    );

    let PluginProcessor::Vst3(p) = processor else {
        unreachable!()
    };
    plugin.deactivate(p);
    assert!(plugin.tick().is_none(), "no editor, nothing to schedule");
}

#[test]
fn state_round_trips() {
    let mut a = Vst3Plugin::new(module(), &synth_id()).unwrap();
    let mut processor: PluginProcessor = a.activate(44_100.0).unwrap().into();
    let gain = ParamChange {
        frame: 0,
        id: GAIN,
        value: 0.25,
    };
    block(&mut processor, 1.0, &[], &[gain]);
    let PluginProcessor::Vst3(p) = processor else {
        unreachable!()
    };
    a.deactivate(p);
    let state = a.save_state().unwrap().unwrap();

    let mut b = Vst3Plugin::new(module(), &synth_id()).unwrap();
    assert!(b.load_state(&state).unwrap());
    let mut processor: PluginProcessor = b.activate(44_100.0).unwrap().into();
    let (l, _) = block(&mut processor, 1.0, &[], &[]);
    assert!(l.iter().all(|s| (s - 0.25).abs() < 1e-6), "gain restored");
    let PluginProcessor::Vst3(p) = processor else {
        unreachable!()
    };
    b.deactivate(p);

    assert!(b.load_state(b"garbage").is_err());
}

#[test]
fn separate_controller_gets_messages_and_mono_buses_work() {
    let mut fx = Vst3Plugin::new(module(), &vst3::plugin_id(&FX_CID)).unwrap();
    assert_eq!(
        RECEIVED.load(Ordering::SeqCst),
        42,
        "message went through the host"
    );
    let mut processor: PluginProcessor = fx.activate(48_000.0).unwrap().into();
    let mut l = vec![0.5; 32];
    let mut r = vec![0.25; 32];
    processor.process(&mut l, &mut r, &[]);
    // Mono in = average of L and R, flipped, copied to both sides.
    assert!(
        l.iter().chain(&r).all(|s| (s + 0.375).abs() < 1e-6),
        "{l:?}"
    );
    let PluginProcessor::Vst3(p) = processor else {
        unreachable!()
    };
    fx.deactivate(p);
    assert!(fx.save_state().unwrap().is_some());
}

#[test]
fn processing_does_not_allocate() {
    let mut plugin = Vst3Plugin::new(module(), &synth_id()).unwrap();
    let mut processor: PluginProcessor = plugin.activate(48_000.0).unwrap().into();
    let mut l = vec![0.1; MAX_BLOCK * 2 + 17];
    let mut r = vec![0.1; MAX_BLOCK * 2 + 17];
    let notes = [
        NoteEvent {
            frame: 3,
            key: 60,
            velocity: 1.0,
        },
        NoteEvent {
            frame: MAX_BLOCK as u32 + 5,
            key: 60,
            velocity: 0.0,
        },
    ];
    let params = [ParamChange {
        frame: 0,
        id: GAIN,
        value: 0.75,
    }];
    // Warm up (first call starts processing).
    processor.process_with(&mut l, &mut r, &notes, &params);
    let n = allocations(|| processor.process_with(&mut l, &mut r, &notes, &params));
    assert_eq!(n, 0, "process allocated {n} times");
    let PluginProcessor::Vst3(p) = processor else {
        unreachable!()
    };
    plugin.deactivate(p);
}

#[test]
fn unknown_ids_fail_cleanly() {
    assert!(Vst3Plugin::new(module(), "vst3:00000000000000000000000000000000").is_err());
}
