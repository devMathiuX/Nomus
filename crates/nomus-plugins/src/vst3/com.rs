//! COM objects the host hands to VST3 plugins: the host context, messages, memory
//! streams, the component handler, and the real-time event and parameter lists.

use std::cell::{Cell, UnsafeCell};
use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char, c_void};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use ::vst3::Steinberg::Vst::{
    Event, IAttributeList, IAttributeListTrait, IComponentHandler, IComponentHandlerTrait,
    IEventList, IEventListTrait, IHostApplication, IHostApplicationTrait, IMessage, IMessageTrait,
    IParamValueQueue, IParamValueQueueTrait, IParameterChanges, IParameterChangesTrait, ParamID,
    ParamValue, RestartFlags_, String128, TChar,
};
use ::vst3::Steinberg::{
    IBStream, IBStream_, IBStreamTrait, TUID, int32, int64, kInvalidArgument, kNoInterface,
    kResultFalse, kResultOk, tresult, uint32,
};
use ::vst3::{Class, ComPtr, ComWrapper, Interface};

/// Whether a TUID out of a plugin is the IID of interface `I`.
fn is_iid<I: Interface>(tuid: *const TUID) -> bool {
    // SAFETY: the plugin passes a pointer to 16 bytes, or null.
    !tuid.is_null() && unsafe { *tuid }.map(|c| c as u8) == I::IID
}

/// Copies `s` into a UTF-16 string buffer, NUL-terminated and truncated to fit.
pub(crate) fn copy_wide(s: &str, out: &mut [TChar]) {
    let Some(last) = out.len().checked_sub(1) else {
        return;
    };
    let mut n = 0;
    for (dst, src) in out[..last].iter_mut().zip(s.encode_utf16()) {
        *dst = src;
        n += 1;
    }
    out[n] = 0;
}

// --- host context ---

/// The `IHostApplication` passed to `initialize`. It names the host and creates the
/// messages plugins use to talk between their processor and controller halves.
pub(crate) struct HostApplication;

impl Class for HostApplication {
    type Interfaces = (IHostApplication,);
}

impl IHostApplicationTrait for HostApplication {
    unsafe fn getName(&self, name: *mut String128) -> tresult {
        if name.is_null() {
            return kInvalidArgument;
        }
        // SAFETY: the plugin passes a String128 to fill.
        copy_wide("Nomus", unsafe { &mut *name });
        kResultOk
    }

    unsafe fn createInstance(
        &self,
        cid: *mut TUID,
        iid: *mut TUID,
        obj: *mut *mut c_void,
    ) -> tresult {
        if obj.is_null() {
            return kInvalidArgument;
        }
        let ptr = if is_iid::<IMessage>(cid) && is_iid::<IMessage>(iid) {
            ComWrapper::new(Message::default())
                .to_com_ptr::<IMessage>()
                .map(|p| p.into_raw().cast::<c_void>())
        } else if is_iid::<IAttributeList>(cid) && is_iid::<IAttributeList>(iid) {
            ComWrapper::new(AttributeList::default())
                .to_com_ptr::<IAttributeList>()
                .map(|p| p.into_raw().cast::<c_void>())
        } else {
            None
        };
        // SAFETY: `obj` is the plugin's out-pointer.
        unsafe {
            *obj = ptr.unwrap_or(std::ptr::null_mut());
        }
        if ptr.is_some() {
            kResultOk
        } else {
            kNoInterface
        }
    }
}

// --- messages ---

enum Attr {
    Int(i64),
    Float(f64),
    String(Vec<u16>),
    Binary(Vec<u8>),
}

/// An `IAttributeList`: named values of a message.
#[derive(Default)]
pub(crate) struct AttributeList {
    attrs: Mutex<HashMap<CString, Attr>>,
}

impl Class for AttributeList {
    type Interfaces = (IAttributeList,);
}

impl AttributeList {
    fn set(&self, id: *const c_char, attr: Attr) -> tresult {
        if id.is_null() {
            return kInvalidArgument;
        }
        // SAFETY: attribute ids are NUL-terminated strings.
        let key = unsafe { CStr::from_ptr(id) }.to_owned();
        self.attrs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(key, attr);
        kResultOk
    }

    fn with<R>(&self, id: *const c_char, f: impl FnOnce(&Attr) -> Option<R>) -> Option<R> {
        if id.is_null() {
            return None;
        }
        // SAFETY: as in `set`.
        let key = unsafe { CStr::from_ptr(id) };
        let attrs = self
            .attrs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        attrs.get(key).and_then(f)
    }
}

impl IAttributeListTrait for AttributeList {
    unsafe fn setInt(&self, id: *const c_char, value: int64) -> tresult {
        self.set(id, Attr::Int(value))
    }

    unsafe fn getInt(&self, id: *const c_char, value: *mut int64) -> tresult {
        match self.with(id, |a| match a {
            Attr::Int(v) => Some(*v),
            _ => None,
        }) {
            Some(v) if !value.is_null() => {
                // SAFETY: the plugin's out-pointer.
                unsafe { *value = v };
                kResultOk
            }
            _ => kResultFalse,
        }
    }

    unsafe fn setFloat(&self, id: *const c_char, value: f64) -> tresult {
        self.set(id, Attr::Float(value))
    }

    unsafe fn getFloat(&self, id: *const c_char, value: *mut f64) -> tresult {
        match self.with(id, |a| match a {
            Attr::Float(v) => Some(*v),
            _ => None,
        }) {
            Some(v) if !value.is_null() => {
                // SAFETY: the plugin's out-pointer.
                unsafe { *value = v };
                kResultOk
            }
            _ => kResultFalse,
        }
    }

    unsafe fn setString(&self, id: *const c_char, string: *const TChar) -> tresult {
        if string.is_null() {
            return kInvalidArgument;
        }
        let mut s = Vec::new();
        // SAFETY: a NUL-terminated UTF-16 string from the plugin.
        unsafe {
            let mut p = string;
            while *p != 0 {
                s.push(*p);
                p = p.add(1);
            }
        }
        self.set(id, Attr::String(s))
    }

    unsafe fn getString(&self, id: *const c_char, string: *mut TChar, size: uint32) -> tresult {
        let chars = size as usize / std::mem::size_of::<TChar>();
        if string.is_null() || chars == 0 {
            return kInvalidArgument;
        }
        // SAFETY: the plugin's buffer holds `size` bytes.
        let out = unsafe { std::slice::from_raw_parts_mut(string, chars) };
        let found = self.with(id, |a| match a {
            Attr::String(s) => {
                let n = s.len().min(chars - 1);
                out[..n].copy_from_slice(&s[..n]);
                out[n] = 0;
                Some(())
            }
            _ => None,
        });
        if found.is_some() {
            kResultOk
        } else {
            kResultFalse
        }
    }

    unsafe fn setBinary(&self, id: *const c_char, data: *const c_void, size: uint32) -> tresult {
        let bytes = if data.is_null() || size == 0 {
            Vec::new()
        } else {
            // SAFETY: the plugin's buffer holds `size` bytes.
            unsafe { std::slice::from_raw_parts(data.cast::<u8>(), size as usize) }.to_vec()
        };
        self.set(id, Attr::Binary(bytes))
    }

    unsafe fn getBinary(
        &self,
        id: *const c_char,
        data: *mut *const c_void,
        size: *mut uint32,
    ) -> tresult {
        if data.is_null() || size.is_null() {
            return kInvalidArgument;
        }
        // The pointer stays valid while the list lives and the value is not replaced, as
        // the API requires.
        let found = self.with(id, |a| match a {
            Attr::Binary(b) => Some((b.as_ptr().cast::<c_void>(), b.len() as u32)),
            _ => None,
        });
        match found {
            Some((p, n)) => {
                // SAFETY: the plugin's out-pointers.
                unsafe {
                    *data = p;
                    *size = n;
                }
                kResultOk
            }
            None => kResultFalse,
        }
    }
}

/// An `IMessage` created for a plugin.
pub(crate) struct Message {
    id: Mutex<CString>,
    attributes: ComPtr<IAttributeList>,
}

impl Default for Message {
    fn default() -> Self {
        Self {
            id: Mutex::new(CString::default()),
            attributes: ComWrapper::new(AttributeList::default())
                .to_com_ptr::<IAttributeList>()
                .expect("attribute list implements IAttributeList"),
        }
    }
}

impl Class for Message {
    type Interfaces = (IMessage,);
}

impl IMessageTrait for Message {
    unsafe fn getMessageID(&self) -> *const c_char {
        // The string lives as long as the message and is only replaced by setMessageID.
        self.id
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ptr()
    }

    unsafe fn setMessageID(&self, id: *const c_char) {
        let new = if id.is_null() {
            CString::default()
        } else {
            // SAFETY: a NUL-terminated string from the plugin.
            unsafe { CStr::from_ptr(id) }.to_owned()
        };
        *self
            .id
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = new;
    }

    unsafe fn getAttributes(&self) -> *mut IAttributeList {
        self.attributes.as_ptr()
    }
}

// --- memory stream ---

/// An in-memory `IBStream` for saving and restoring plugin state.
pub(crate) struct MemoryStream {
    data: Mutex<(Vec<u8>, usize)>,
}

impl Class for MemoryStream {
    type Interfaces = (IBStream,);
}

impl MemoryStream {
    pub(crate) fn new(data: Vec<u8>) -> ComWrapper<Self> {
        ComWrapper::new(Self {
            data: Mutex::new((data, 0)),
        })
    }

    pub(crate) fn bytes(&self) -> Vec<u8> {
        self.data
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .0
            .clone()
    }
}

impl IBStreamTrait for MemoryStream {
    unsafe fn read(&self, buffer: *mut c_void, count: int32, read: *mut int32) -> tresult {
        let mut d = self
            .data
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (data, pos) = &mut *d;
        let n = (count.max(0) as usize).min(data.len().saturating_sub(*pos));
        if n > 0 && !buffer.is_null() {
            // SAFETY: the plugin's buffer holds `count` bytes.
            unsafe {
                std::ptr::copy_nonoverlapping(data[*pos..].as_ptr(), buffer.cast::<u8>(), n);
            }
        }
        *pos += n;
        if !read.is_null() {
            // SAFETY: the plugin's out-pointer.
            unsafe { *read = n as i32 };
        }
        kResultOk
    }

    unsafe fn write(&self, buffer: *mut c_void, count: int32, written: *mut int32) -> tresult {
        if buffer.is_null() || count < 0 {
            return kInvalidArgument;
        }
        let mut d = self
            .data
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (data, pos) = &mut *d;
        let n = count as usize;
        // SAFETY: the plugin's buffer holds `count` bytes.
        let src = unsafe { std::slice::from_raw_parts(buffer.cast::<u8>(), n) };
        let end = *pos + n;
        if data.len() < end {
            data.resize(end, 0);
        }
        data[*pos..end].copy_from_slice(src);
        *pos = end;
        if !written.is_null() {
            // SAFETY: the plugin's out-pointer.
            unsafe { *written = count };
        }
        kResultOk
    }

    unsafe fn seek(&self, offset: int64, mode: int32, result: *mut int64) -> tresult {
        let mut d = self
            .data
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (data, pos) = &mut *d;
        let base = match mode as u32 {
            m if m == IBStream_::IStreamSeekMode_::kIBSeekSet as u32 => 0,
            m if m == IBStream_::IStreamSeekMode_::kIBSeekCur as u32 => *pos as i64,
            m if m == IBStream_::IStreamSeekMode_::kIBSeekEnd as u32 => data.len() as i64,
            _ => return kInvalidArgument,
        };
        let Some(new) = base.checked_add(offset).filter(|p| *p >= 0) else {
            return kInvalidArgument;
        };
        *pos = new as usize;
        if !result.is_null() {
            // SAFETY: the plugin's out-pointer.
            unsafe { *result = new };
        }
        kResultOk
    }

    unsafe fn tell(&self, pos: *mut int64) -> tresult {
        if pos.is_null() {
            return kInvalidArgument;
        }
        let d = self
            .data
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // SAFETY: the plugin's out-pointer.
        unsafe { *pos = d.1 as i64 };
        kResultOk
    }
}

// --- component handler ---

/// Capacity of the ring carrying parameter edits from the editor to the processor.
pub(crate) const EDIT_RING: usize = 1024;

/// The `IComponentHandler` given to the controller: parameter edits made in the
/// plugin's editor go to the processor through a lock-free ring.
pub(crate) struct ComponentHandler {
    pub(crate) edits: Mutex<Option<rtrb::Producer<(u32, f64)>>>,
    pub(crate) restart: AtomicBool,
}

impl Class for ComponentHandler {
    type Interfaces = (IComponentHandler,);
}

impl IComponentHandlerTrait for ComponentHandler {
    unsafe fn beginEdit(&self, _id: ParamID) -> tresult {
        kResultOk
    }

    unsafe fn performEdit(&self, id: ParamID, value: ParamValue) -> tresult {
        if let Some(p) = self
            .edits
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_mut()
        {
            let _ = p.push((id, value));
        }
        kResultOk
    }

    unsafe fn endEdit(&self, _id: ParamID) -> tresult {
        kResultOk
    }

    unsafe fn restartComponent(&self, flags: int32) -> tresult {
        let reload = (RestartFlags_::kReloadComponent
            | RestartFlags_::kIoChanged
            | RestartFlags_::kLatencyChanged) as i32;
        if flags & reload != 0 {
            self.restart.store(true, Ordering::Release);
        }
        kResultOk
    }
}

// --- real-time lists (audio thread only) ---

/// An `IEventList` with a fixed capacity. Only the audio thread touches it.
pub(crate) struct EventList {
    events: UnsafeCell<Vec<Event>>,
}

impl Class for EventList {
    type Interfaces = (IEventList,);
}

impl EventList {
    pub(crate) fn new(capacity: usize) -> ComWrapper<Self> {
        ComWrapper::new(Self {
            events: UnsafeCell::new(Vec::with_capacity(capacity)),
        })
    }

    /// Mutable access to the events (audio thread, outside `process`).
    #[allow(clippy::mut_from_ref)]
    pub(crate) fn events(&self) -> &mut Vec<Event> {
        // SAFETY: used by one thread, never across a plugin call that reads the list.
        unsafe { &mut *self.events.get() }
    }
}

impl IEventListTrait for EventList {
    unsafe fn getEventCount(&self) -> int32 {
        self.events().len() as i32
    }

    unsafe fn getEvent(&self, index: int32, e: *mut Event) -> tresult {
        match usize::try_from(index)
            .ok()
            .and_then(|i| self.events().get(i))
        {
            Some(ev) if !e.is_null() => {
                // SAFETY: the plugin's out-pointer.
                unsafe { *e = *ev };
                kResultOk
            }
            _ => kInvalidArgument,
        }
    }

    unsafe fn addEvent(&self, e: *mut Event) -> tresult {
        let events = self.events();
        if e.is_null() || events.len() == events.capacity() {
            return kResultFalse;
        }
        // SAFETY: the plugin's event.
        events.push(unsafe { *e });
        kResultOk
    }
}

/// Points one parameter queue holds per block.
const QUEUE_POINTS: usize = 16;

/// An `IParamValueQueue` with a fixed capacity.
pub(crate) struct ParamQueue {
    id: Cell<u32>,
    points: UnsafeCell<Vec<(i32, f64)>>,
}

impl Class for ParamQueue {
    type Interfaces = (IParamValueQueue,);
}

impl ParamQueue {
    #[allow(clippy::mut_from_ref)]
    fn points(&self) -> &mut Vec<(i32, f64)> {
        // SAFETY: see `EventList::events`.
        unsafe { &mut *self.points.get() }
    }
}

impl IParamValueQueueTrait for ParamQueue {
    unsafe fn getParameterId(&self) -> ParamID {
        self.id.get()
    }

    unsafe fn getPointCount(&self) -> int32 {
        self.points().len() as i32
    }

    unsafe fn getPoint(&self, index: int32, offset: *mut int32, value: *mut ParamValue) -> tresult {
        match usize::try_from(index)
            .ok()
            .and_then(|i| self.points().get(i))
        {
            Some(&(o, v)) if !offset.is_null() && !value.is_null() => {
                // SAFETY: the plugin's out-pointers.
                unsafe {
                    *offset = o;
                    *value = v;
                }
                kResultOk
            }
            _ => kInvalidArgument,
        }
    }

    unsafe fn addPoint(&self, offset: int32, value: ParamValue, index: *mut int32) -> tresult {
        let points = self.points();
        if let Some(i) = points.iter().position(|p| p.0 == offset) {
            points[i].1 = value;
            if !index.is_null() {
                // SAFETY: the plugin's out-pointer.
                unsafe { *index = i as i32 };
            }
            return kResultOk;
        }
        if points.len() == points.capacity() {
            return kResultFalse;
        }
        let i = points.partition_point(|p| p.0 < offset);
        points.insert(i, (offset, value));
        if !index.is_null() {
            // SAFETY: the plugin's out-pointer.
            unsafe { *index = i as i32 };
        }
        kResultOk
    }
}

/// An `IParameterChanges` with a fixed number of queues.
pub(crate) struct ParamChanges {
    queues: Vec<(ComWrapper<ParamQueue>, ComPtr<IParamValueQueue>)>,
    used: Cell<usize>,
}

impl Class for ParamChanges {
    type Interfaces = (IParameterChanges,);
}

impl ParamChanges {
    pub(crate) fn new(queues: usize) -> ComWrapper<Self> {
        let queues = (0..queues)
            .map(|_| {
                let q = ComWrapper::new(ParamQueue {
                    id: Cell::new(0),
                    points: UnsafeCell::new(Vec::with_capacity(QUEUE_POINTS)),
                });
                let ptr = q
                    .to_com_ptr::<IParamValueQueue>()
                    .expect("queue implements IParamValueQueue");
                (q, ptr)
            })
            .collect();
        ComWrapper::new(Self {
            queues,
            used: Cell::new(0),
        })
    }

    /// Empties every queue.
    pub(crate) fn clear(&self) {
        for (q, _) in &self.queues[..self.used.get()] {
            q.points().clear();
        }
        self.used.set(0);
    }

    /// Adds a point for parameter `id` (real-time safe; drops it when full).
    pub(crate) fn push(&self, id: u32, offset: i32, value: f64) {
        let mut index = 0;
        // SAFETY: plain call on our own object.
        let q = unsafe { self.addParameterData(&raw const id, &raw mut index) };
        if !q.is_null() {
            let (queue, _) = &self.queues[index as usize];
            // SAFETY: as above.
            unsafe { queue.addPoint(offset, value, std::ptr::null_mut()) };
        }
    }

    /// Calls `f` with the last value of every changed parameter.
    pub(crate) fn for_each_last(&self, mut f: impl FnMut(u32, f64)) {
        for (q, _) in &self.queues[..self.used.get()] {
            if let Some(&(_, v)) = q.points().last() {
                f(q.id.get(), v);
            }
        }
    }
}

impl IParameterChangesTrait for ParamChanges {
    unsafe fn getParameterCount(&self) -> int32 {
        self.used.get() as i32
    }

    unsafe fn getParameterData(&self, index: int32) -> *mut IParamValueQueue {
        match usize::try_from(index) {
            Ok(i) if i < self.used.get() => self.queues[i].1.as_ptr(),
            _ => std::ptr::null_mut(),
        }
    }

    unsafe fn addParameterData(
        &self,
        id: *const ParamID,
        index: *mut int32,
    ) -> *mut IParamValueQueue {
        if id.is_null() {
            return std::ptr::null_mut();
        }
        // SAFETY: the caller's id.
        let id = unsafe { *id };
        let used = self.used.get();
        let i = if let Some(i) = self.queues[..used]
            .iter()
            .position(|(q, _)| q.id.get() == id)
        {
            i
        } else if used < self.queues.len() {
            self.queues[used].0.id.set(id);
            self.queues[used].0.points().clear();
            self.used.set(used + 1);
            used
        } else {
            return std::ptr::null_mut();
        };
        if !index.is_null() {
            // SAFETY: the caller's out-pointer.
            unsafe { *index = i as i32 };
        }
        self.queues[i].1.as_ptr()
    }
}
